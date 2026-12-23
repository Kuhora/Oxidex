//! Native host only. No renderer commands or caller-selected SQL, targets or paths.
mod db;
pub(crate) mod history;
mod path;
mod protocol;
mod records;
#[cfg(feature = "profile-review")]
pub(crate) mod review;
mod vault;
pub use protocol::{Action, Status};
#[cfg(test)]
pub(crate) mod tests;

use records::validate_rows;
pub use records::{Preferences, Profile, Record, Request, Response};
use rusqlite::ErrorCode;
use std::{
    os::windows::io::AsRawHandle,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Invalid,
    Conflict,
    Limit,
    Busy,
    Closed,
    Unavailable,
    Incompatible,
    Corrupt,
    Unconfirmed,
    Vault,
    Mismatch,
}
pub type Result<T> = std::result::Result<T, Error>;

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Self::Corrupt,
            Some(ErrorCode::DiskFull | ErrorCode::TooBig) => Self::Limit,
            Some(ErrorCode::ConstraintViolation) => Self::Conflict,
            _ => Self::Unavailable,
        }
    }
}

const CAPACITY: usize = 32;
type Completion = (Result<Response>, OwnedSemaphorePermit);
struct Job {
    request: Request,
    reply: oneshot::Sender<Completion>,
    slot: OwnedSemaphorePermit,
    scope: Option<Arc<AtomicBool>>,
    history_error: Option<Arc<AtomicBool>>,
}

pub struct Storage {
    sender: Arc<Mutex<Option<mpsc::SyncSender<Job>>>>,
    worker: Mutex<Option<JoinHandle<bool>>>,
    deadline: Arc<OnceLock<Instant>>,
    slots: Arc<Semaphore>,
}

pub(super) fn confirm(worker: JoinHandle<bool>, deadline: Instant) -> bool {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
    let remaining = deadline.saturating_duration_since(Instant::now());
    let timeout = remaining.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // Join only after Windows has signaled termination, including thread-local destructors.
    let status = unsafe { WaitForSingleObject(worker.as_raw_handle(), timeout) };
    status == WAIT_OBJECT_0 && Instant::now() <= deadline && worker.join().unwrap_or(false)
}

impl Storage {
    pub(super) fn start() -> Result<Self> {
        Self::spawn(path::location)
    }

    fn spawn(
        location: impl FnOnce(&mut Vec<std::fs::File>) -> Result<PathBuf> + Send + 'static,
    ) -> Result<Self> {
        let (sender, jobs) = mpsc::sync_channel::<Job>(CAPACITY);
        let sender = Arc::new(Mutex::new(Some(sender)));
        let admission = Arc::downgrade(&sender);
        let deadline = Arc::new(OnceLock::<Instant>::new());
        let shutdown = deadline.clone();
        let worker = thread::Builder::new()
            .name("oxidex-storage".into())
            .spawn(move || {
                // Leave temporary-only runs free of files and known-folder lookups.
                let Ok(first) = jobs.recv() else { return true };
                let mut pins = Vec::new();
                let file = location(&mut pins);
                let expired = || shutdown.get().is_some_and(|end| Instant::now() >= *end);
                let mut failed = false;
                let mut lease = None;
                let mut state = None;
                for job in std::iter::once(first).chain(jobs) {
                    let answer = (|| {
                        if failed
                            || expired()
                            || job
                                .scope
                                .as_ref()
                                .is_some_and(|s| !s.load(Ordering::Acquire))
                        {
                            return Err(Error::Closed);
                        }
                        let path = file.as_ref().map_err(|e| *e)?;
                        if lease.is_none() {
                            lease = Some(path::lease(path)?);
                        }
                        if path::check(path)? && state.is_some() {
                            // A different writer may have left a hot journal since our last job.
                            drop(state.take());
                        }
                        if state.is_none() {
                            state = Some(db::open(path)?);
                            path::check(path)?;
                        }
                        if expired()
                            || job
                                .scope
                                .as_ref()
                                .is_some_and(|s| !s.load(Ordering::Acquire))
                        {
                            return Err(Error::Closed);
                        }
                        let conn = state.as_mut().ok_or(Error::Unavailable)?;
                        if let Some(scope) = job.scope.as_ref() {
                            records::execute_scoped(conn, job.request, || {
                                scope.load(Ordering::Acquire)
                            })
                        } else {
                            records::execute(conn, job.request)
                        }
                    })();
                    let fatal = matches!(
                        answer,
                        Err(Error::Corrupt
                            | Error::Incompatible
                            | Error::Unavailable
                            | Error::Unconfirmed)
                    );
                    if fatal {
                        // Serialize closure with try_send before publishing the fatal result.
                        if let Some(gate) = admission.upgrade() {
                            gate.lock().unwrap().take();
                        }
                        failed = true;
                    }
                    if let Some(flag) = job.history_error
                        && answer
                            .as_ref()
                            .is_err_and(|e| !matches!(e, Error::Conflict | Error::Closed))
                    {
                        flag.store(true, Ordering::Release);
                    }
                    let _ = job.reply.send((answer, job.slot));
                }
                match state {
                    Some(conn) => conn.close().is_ok(),
                    _ => true,
                }
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            sender,
            worker: Mutex::new(Some(worker)),
            deadline,
            slots: Arc::new(Semaphore::new(CAPACITY)),
        })
    }

    fn submit(&self, request: Request) -> Result<oneshot::Receiver<Completion>> {
        self.submit_scoped(request, None, None)
    }

    fn submit_scoped(
        &self,
        request: Request,
        scope: Option<Arc<AtomicBool>>,
        history_error: Option<Arc<AtomicBool>>,
    ) -> Result<oneshot::Receiver<Completion>> {
        request.validate()?;
        if scope
            .as_ref()
            .is_some_and(|scope| !scope.load(Ordering::Acquire))
        {
            return Err(Error::Closed);
        }
        let running = self.sender.lock().map_err(|_| Error::Closed)?;
        let running = running.as_ref().ok_or(Error::Closed)?;
        // Never queue a password behind another request.
        let permits = if matches!(&request, Request::Credential(_, Action::Save(_))) {
            CAPACITY as u32
        } else {
            1
        };
        let slot = self
            .slots
            .clone()
            .try_acquire_many_owned(permits)
            .map_err(|_| Error::Busy)?;
        let (reply, receiver) = oneshot::channel();
        running
            .try_send(Job {
                request,
                reply,
                slot,
                scope,
                history_error,
            })
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => Error::Busy,
                mpsc::TrySendError::Disconnected(_) => Error::Closed,
            })?;
        Ok(receiver)
    }

    pub(crate) fn history_enqueue(
        &self,
        id: uuid::Uuid,
        action: history::Action,
        alive: Arc<AtomicBool>,
        error: Arc<AtomicBool>,
    ) -> Result<()> {
        self.submit_scoped(Request::History(id, action), Some(alive), Some(error))
            .map(|_| ())
    }

    pub(crate) fn history_call(
        &self,
        id: uuid::Uuid,
        action: history::Action,
        alive: Arc<AtomicBool>,
    ) -> Result<Response> {
        let reply = self.submit_scoped(Request::History(id, action), Some(alive.clone()), None)?;
        Self::wait_history(reply, &alive)
    }

    fn wait_history(
        mut reply: oneshot::Receiver<Completion>,
        alive: &AtomicBool,
    ) -> Result<Response> {
        let deadline = Instant::now() + std::time::Duration::from_millis(150);
        loop {
            match reply.try_recv() {
                Ok((answer, _)) => {
                    return if alive.load(Ordering::Acquire) {
                        answer
                    } else {
                        Err(Error::Closed)
                    };
                }
                Err(oneshot::error::TryRecvError::Closed) => return Err(Error::Unconfirmed),
                Err(oneshot::error::TryRecvError::Empty) if Instant::now() >= deadline => {
                    return Err(Error::Unconfirmed);
                }
                Err(oneshot::error::TryRecvError::Empty) => {
                    thread::sleep(std::time::Duration::from_millis(2))
                }
            }
        }
    }

    // Only the native prompt coordinator may wait here, between modal dialogs.
    pub(super) fn native(&self, request: Request) -> Result<Response> {
        self.submit(request)?
            .blocking_recv()
            .map_err(|_| Error::Unconfirmed)?
            .0
    }

    /// Dropping the future after admission does not cancel a write. Never replay it.
    pub async fn request(&self, request: Request) -> Result<Response> {
        self.submit(request)?
            .await
            .map_err(|_| Error::Unconfirmed)?
            .0
    }

    pub(super) fn stop(&self, deadline: Instant) -> Option<JoinHandle<bool>> {
        let mut gate = self.sender.lock().ok()?;
        let _ = self.deadline.set(deadline);
        gate.take();
        self.worker.lock().ok()?.take()
    }
}
