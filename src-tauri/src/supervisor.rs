//! Private, one-child Windows transport. No command registration.
use crate::{
    ipc,
    protocol::{self, Control, MongoOp, Reply, SessionOp, SessionReply},
};
use std::{
    io::{self, ErrorKind},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        JobObjects::*,
        Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, WaitForSingleObject},
    },
};
use zeroize::Zeroizing;

const FORCE_WAIT_MS: u32 = 2_000;
const WORKER_WAIT_MS: u32 = 2_000;

fn signaled(handle: HANDLE, millis: u32) -> bool {
    // The caller retains the process or thread handle throughout the wait.
    unsafe { WaitForSingleObject(handle, millis) == WAIT_OBJECT_0 }
}

fn exit_success(child: &Child) -> bool {
    let mut code = 1;
    // Only called after the process handle has been signaled.
    unsafe { GetExitCodeProcess(child.as_raw_handle(), &mut code) != 0 && code == 0 }
}

fn contain(child: &Child) -> io::Result<OwnedHandle> {
    // Unnamed and non-inheritable. Only this parent holds the kill-on-close job.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = 256 * 1024 * 1024;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

enum Request {
    Check(Vec<u8>),
    Control(Control),
    Session(Zeroizing<Vec<u8>>),
    Stop,
}

enum Response {
    Control(Reply),
    Session(SessionReply),
}

struct Link {
    send: SyncSender<Request>,
    replies: Receiver<Option<Response>>,
}

struct Priority<'a>(&'a AtomicUsize);

impl<'a> Priority<'a> {
    fn acquire(counter: &'a AtomicUsize) -> Result<Self, ipc::PublicError> {
        let mut waiting = counter.load(Ordering::Acquire);
        while waiting < 4 {
            match counter.compare_exchange_weak(
                waiting,
                waiting + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(Self(counter)),
                Err(actual) => waiting = actual,
            }
        }
        Err(ipc::PublicError::Busy)
    }
}

impl Drop for Priority<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Link {
    fn transact(&self, request: Request, limit: Duration) -> io::Result<Option<Response>> {
        self.send
            .try_send(request)
            .map_err(|_| ErrorKind::BrokenPipe)?;
        self.replies
            .recv_timeout(limit)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => ErrorKind::TimedOut.into(),
                mpsc::RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe.into(),
            })
    }
}

pub struct Engine {
    child: Child,
    job: Mutex<Option<OwnedHandle>>,
    link: Mutex<Option<Link>>,
    worker: Mutex<Option<JoinHandle<io::Result<()>>>>,
    closing: AtomicBool,
    priority: AtomicUsize,
    stopped: OnceLock<bool>,
}

impl Engine {
    pub fn launch(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut child = Command::new(path)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let job = match contain(&child) {
            Ok(job) => job,
            Err(error) => {
                // Assignment failed. Close the bootstrap pipes even if kill fails.
                drop(child.stdin.take());
                drop(child.stdout.take());
                let kill = child.kill();
                if !signaled(child.as_raw_handle(), FORCE_WAIT_MS) {
                    return Err(kill.err().unwrap_or_else(|| ErrorKind::TimedOut.into()));
                }
                return Err(error);
            }
        };
        let mut out = child.stdin.take().unwrap();
        let mut input = child.stdout.take().unwrap();
        let (send, requests) = mpsc::sync_channel(1);
        let (notify, replies) = mpsc::sync_channel(1);
        let engine = Self {
            child,
            job: Mutex::new(Some(job)),
            link: Mutex::new(Some(Link { send, replies })),
            worker: Mutex::new(None),
            closing: AtomicBool::new(false),
            priority: AtomicUsize::new(0),
            stopped: OnceLock::new(),
        };
        // Only the worker owns the pipe ends. The supervisor can kill a stalled
        // child even when the worker is blocked in a synchronous read or write.
        let worker = std::thread::Builder::new().spawn(move || -> io::Result<()> {
            protocol::client(&mut input, &mut out)?;
            let mut reply = None;
            let mut serial = 0u64;
            while notify.try_send(reply).is_ok() {
                match requests.recv() {
                    Ok(Request::Check(bytes)) => {
                        protocol::send(&mut out, protocol::CHECK, &bytes)?;
                        protocol::ack(&mut input, protocol::ACCEPTED)?;
                        reply = None;
                    }
                    Ok(Request::Control(command)) => {
                        serial = serial.checked_add(1).ok_or(ErrorKind::InvalidData)?;
                        protocol::send(&mut out, protocol::CONTROL, &command.encode(serial))?;
                        reply = Some(Response::Control(protocol::response(
                            &mut input, serial, command,
                        )?));
                    }
                    Ok(Request::Session(mut bytes)) => {
                        serial = serial.checked_add(1).ok_or(ErrorKind::InvalidData)?;
                        bytes[1..9].copy_from_slice(&serial.to_be_bytes());
                        protocol::send(&mut out, protocol::DATABASE, &bytes)?;
                        reply = Some(Response::Session(protocol::session_response(
                            &mut input, serial, bytes[0],
                        )?));
                    }
                    Ok(Request::Stop) => {
                        protocol::send(&mut out, protocol::STOP, &[])?;
                        protocol::ack(&mut input, protocol::STOPPED)?;
                        let _ = notify.try_send(None);
                        break;
                    }
                    Err(_) => break,
                }
            }
            Ok(())
        })?;
        *engine.worker.lock().unwrap() = Some(worker);
        engine
            .link
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .replies
            .recv_timeout(Duration::from_secs(6))
            .map_err(|_| ErrorKind::ConnectionAborted)?;
        Ok(engine)
    }

    pub fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.child.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn close_admission(&self) {
        self.closing.store(true, Ordering::Release);
    }

    pub fn probe(&self, bytes: &[u8]) -> Result<(), ipc::PublicError> {
        self.exchange(false, || {
            ipc::validate_probe(bytes)?;
            Ok(Request::Check(bytes.to_vec()))
        })
        .map(|_| ())
    }

    /// Native-only synthetic testing API. Renderer input cannot reach this link.
    pub fn control(&self, command: Control) -> Result<Reply, ipc::PublicError> {
        match self.exchange(matches!(command, Control::Document(_)), || {
            Ok(Request::Control(command))
        })? {
            Some(Response::Control(reply)) => Ok(reply),
            _ => Err(ipc::PublicError::Protocol),
        }
    }

    /// Native session operation. The document generation must come from native state.
    pub fn session(
        &self,
        document: u64,
        operation: SessionOp<'_>,
    ) -> Result<SessionReply, ipc::PublicError> {
        let priority = matches!(
            operation,
            SessionOp::Cancel { .. }
                | SessionOp::Abandon { .. }
                | SessionOp::Close { .. }
                | SessionOp::Report { .. }
        );
        match self.exchange(priority, || {
            operation.validate(document)?;
            Ok(Request::Session(operation.encode(0, document)))
        })? {
            Some(Response::Session(reply)) => Ok(reply),
            _ => Err(ipc::PublicError::Protocol),
        }
    }

    /// Native-only document query operations.
    pub fn mongo(
        &self,
        document: u64,
        operation: MongoOp<'_>,
    ) -> Result<SessionReply, ipc::PublicError> {
        match self.exchange(matches!(operation, MongoOp::Cancel { .. }), || {
            operation.validate(document)?;
            Ok(Request::Session(operation.encode(0, document)))
        })? {
            Some(Response::Session(reply)) => Ok(reply),
            _ => Err(ipc::PublicError::Protocol),
        }
    }

    fn exchange(
        &self,
        priority: bool,
        request: impl FnOnce() -> Result<Request, ipc::PublicError>,
    ) -> Result<Option<Response>, ipc::PublicError> {
        if self.closing.load(Ordering::Acquire) {
            return Err(ipc::PublicError::Unavailable);
        }
        let _priority = if priority {
            Some(Priority::acquire(&self.priority)?)
        } else {
            None
        };
        let start = Instant::now();
        let mut slot = loop {
            if !priority && self.priority.load(Ordering::Acquire) != 0 {
                return Err(ipc::PublicError::Busy);
            }
            match self.link.try_lock() {
                Ok(slot) => break slot,
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(ipc::PublicError::Unavailable);
                }
                Err(_) if !priority || start.elapsed() >= Duration::from_secs(6) => {
                    return Err(ipc::PublicError::Busy);
                }
                Err(_) if self.closing.load(Ordering::Acquire) => {
                    return Err(ipc::PublicError::Unavailable);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        };
        // Linearize admission here. A request already admitted may finish.
        if self.closing.load(Ordering::Acquire) || !self.running() {
            return Err(ipc::PublicError::Unavailable);
        }
        if !priority && self.priority.load(Ordering::Acquire) != 0 {
            return Err(ipc::PublicError::Busy);
        }
        let link = slot.as_ref().ok_or(ipc::PublicError::Unavailable)?;
        match link.transact(request()?, Duration::from_secs(6)) {
            Ok(reply) => Ok(reply),
            Err(error) => {
                self.close_admission();
                slot.take();
                drop(slot);
                self.shutdown();
                Err(if error.kind() == ErrorKind::TimedOut {
                    ipc::PublicError::Timeout
                } else {
                    ipc::PublicError::Transport
                })
            }
        }
    }

    fn finish(&self, graceful: bool) -> bool {
        // Last handle close requests termination for the contained child. This
        // also backs up failure of the protocol or an unresponsive pipe worker.
        drop(self.job.lock().unwrap().take());
        let exited = signaled(self.child.as_raw_handle(), FORCE_WAIT_MS);
        let mut worker = self.worker.lock().unwrap();
        let finished = match worker.as_ref() {
            Some(thread) if signaled(thread.as_raw_handle(), WORKER_WAIT_MS) => worker
                .take()
                .unwrap()
                .join()
                .is_ok_and(|result| result.is_ok()),
            Some(_) => false,
            None => true,
        };
        if !exited || worker.is_some() {
            eprintln!("Engine process or transport worker exit is unconfirmed.");
        }
        graceful && exited && finished
    }

    /// Blocking. True requires a cleanup ACK, a clean child exit and a joined worker.
    pub fn shutdown(&self) -> bool {
        self.close_admission();
        *self.stopped.get_or_init(|| {
            let start = Instant::now();
            let link = loop {
                if let Ok(mut slot) = self.link.try_lock() {
                    break slot.take();
                }
                if start.elapsed() >= Duration::from_secs(7) {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let graceful = link.is_some_and(|link| {
                link.transact(Request::Stop, Duration::from_secs(9)).is_ok()
                    && signaled(self.child.as_raw_handle(), 1_000)
                    && exit_success(&self.child)
            });
            self.finish(graceful)
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.stopped.get().is_none() {
            self.link.get_mut().unwrap().take();
            self.finish(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use windows_sys::Win32::System::Threading::TerminateProcess;

    #[test]
    fn control_admission_is_bounded_and_releases_capacity() {
        let waiting = AtomicUsize::new(0);
        let permits: Vec<_> = (0..4)
            .map(|_| Priority::acquire(&waiting).unwrap())
            .collect();
        assert!(matches!(
            Priority::acquire(&waiting),
            Err(ipc::PublicError::Busy)
        ));
        drop(permits);
        assert_eq!(waiting.load(Ordering::Acquire), 0);
        assert!(Priority::acquire(&waiting).is_ok());
    }

    #[test]
    fn pipe_fixture() {
        if std::env::var_os("OXIDEX_SUPERVISOR_FIXTURE").is_some() {
            let _ = io::stdin().read_exact(&mut [0]);
        }
    }

    fn fixture() -> (Engine, Receiver<()>) {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "supervisor::tests::pipe_fixture", "--nocapture"])
            .env("OXIDEX_SUPERVISOR_FIXTURE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let job = contain(&child).unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (send, requests) = mpsc::sync_channel(1);
        let (notify, replies) = mpsc::sync_channel(1);
        let (entered, observed) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let _stdin = stdin; // Hold the fixture in its blocking read.
            match requests.recv() {
                Ok(Request::Check(_) | Request::Session(_)) => {}
                _ => return Err(ErrorKind::BrokenPipe.into()),
            }
            entered.send(()).unwrap();
            io::copy(&mut stdout, &mut io::sink())?;
            drop(notify);
            Ok(())
        });
        (
            Engine {
                child,
                job: Mutex::new(Some(job)),
                link: Mutex::new(Some(Link { send, replies })),
                worker: Mutex::new(Some(worker)),
                closing: AtomicBool::new(false),
                priority: AtomicUsize::new(0),
                stopped: OnceLock::new(),
            },
            observed,
        )
    }

    const SAMPLE: &[u8] = br#"{"close":{"sessionId":"2"}}"#;

    #[test]
    fn cancellation_waits_behind_blocked_read_and_fails_when_transport_expires() {
        let (engine, observed) = fixture();
        std::thread::scope(|scope| {
            let start = Instant::now();
            let poll = scope.spawn(|| {
                engine.session(
                    1,
                    SessionOp::Poll {
                        session: 1,
                        query: 1,
                    },
                )
            });
            observed.recv_timeout(Duration::from_secs(3)).unwrap();
            let cancel = scope.spawn(|| {
                engine.session(
                    1,
                    SessionOp::Cancel {
                        session: 1,
                        query: 1,
                    },
                )
            });
            while engine.priority.load(Ordering::Acquire) == 0 {
                assert!(start.elapsed() < Duration::from_secs(3));
                std::thread::yield_now();
            }
            assert!(!cancel.is_finished());
            assert_eq!(engine.probe(SAMPLE), Err(ipc::PublicError::Busy));
            assert_eq!(poll.join().unwrap(), Err(ipc::PublicError::Timeout));
            assert!(matches!(
                cancel.join().unwrap(),
                Err(ipc::PublicError::Busy | ipc::PublicError::Unavailable)
            ));
            assert!(start.elapsed() < Duration::from_secs(11));
        });
        assert!(!engine.shutdown());
        assert!(!engine.running());
        assert_eq!(engine.priority.load(Ordering::Acquire), 0);
    }

    #[test]
    fn shutdown_closes_admission_during_an_inflight_request_and_joins_after_child_loss() {
        let (engine, observed) = fixture();
        std::thread::scope(|scope| {
            let probe = scope.spawn(|| engine.probe(SAMPLE));
            observed.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(engine.probe(SAMPLE), Err(ipc::PublicError::Busy));
            let stop = scope.spawn(|| engine.shutdown());
            let start = Instant::now();
            while !engine.closing.load(Ordering::Acquire) {
                assert!(start.elapsed() < Duration::from_secs(3));
                std::thread::yield_now();
            }
            assert!(engine.stopped.get().is_none());
            assert_eq!(engine.probe(SAMPLE), Err(ipc::PublicError::Unavailable));
            let other_stop = scope.spawn(|| engine.shutdown());
            assert_ne!(
                unsafe { TerminateProcess(engine.child.as_raw_handle(), 4) },
                0
            );
            assert_eq!(probe.join().unwrap(), Err(ipc::PublicError::Transport));
            assert!(!stop.join().unwrap());
            assert!(!other_stop.join().unwrap());
        });
        assert!(!engine.running());
        assert!(engine.worker.lock().unwrap().is_none());
        assert!(!engine.shutdown());
    }

    #[test]
    fn job_close_unblocks_worker_waiting_on_pipe() {
        let (engine, observed) = fixture();
        {
            let job = engine.job.lock().unwrap();
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            assert_ne!(
                unsafe {
                    QueryInformationJobObject(
                        job.as_ref().unwrap().as_raw_handle(),
                        JobObjectExtendedLimitInformation,
                        (&raw mut limits).cast(),
                        size_of_val(&limits) as u32,
                        std::ptr::null_mut(),
                    )
                },
                0
            );
            let required = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            assert_eq!(limits.BasicLimitInformation.LimitFlags & required, required);
            assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 1);
            assert_eq!(limits.ProcessMemoryLimit, 256 * 1024 * 1024);
        }
        engine
            .link
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send
            .try_send(Request::Check(vec![]))
            .unwrap();
        observed.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(engine.running());
        assert!(!engine.finish(false));
        assert!(!engine.running());
        assert!(engine.worker.lock().unwrap().is_none());
    }
}
