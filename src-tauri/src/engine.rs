//! The only process that owns the database registry.
use oxidex_core::{SessionManager, execution::DriverLogFilter};
use oxidex_desktop::{
    ipc,
    protocol::{self, Control, Reply},
};
use std::collections::BTreeMap;
use std::{
    fs::File,
    io::{self, ErrorKind, Read},
    os::windows::io::{AsHandle, AsRawHandle},
    process::ExitCode,
    sync::mpsc::{self, SyncSender},
    time::Duration,
};
use tokio::{sync::mpsc as async_channel, time::Instant};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
use zeroize::Zeroizing;

// Blocking pipe I/O cannot cancel itself. A stalled peer must not pin this
// process indefinitely. A forced exit never sends a cleanup confirmation.
struct Deadline(SyncSender<Option<Duration>>);

impl Deadline {
    fn start() -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(0);
        std::thread::Builder::new().spawn(move || {
            let mut budget = Some(Duration::from_secs(5));
            loop {
                budget = match budget {
                    Some(limit) => match rx.recv_timeout(limit) {
                        Ok(next) => next,
                        Err(mpsc::RecvTimeoutError::Timeout) => std::process::exit(2),
                        Err(_) => return,
                    },
                    None => match rx.recv() {
                        Ok(next) => next,
                        Err(_) => return,
                    },
                }
            }
        })?;
        Ok(Self(tx))
    }

    fn set(&self, seconds: Option<u64>) -> io::Result<()> {
        self.0
            .send(seconds.map(Duration::from_secs))
            .map_err(|_| ErrorKind::BrokenPipe.into())
    }
}

const OPERATIONS: usize = 4;
const SESSIONS: usize = 8;

struct Operation {
    id: u64,
    deadline: Instant,
    terminal: Option<Reply>,
}

#[derive(Default)]
struct Documents {
    epoch: u64,
    sessions: BTreeMap<u64, Option<Operation>>,
}

impl Documents {
    fn advance(&mut self, now: Instant) {
        for operation in self.sessions.values_mut().flatten() {
            if operation.deadline <= now {
                operation.terminal.get_or_insert(Reply::Done);
            }
        }
    }

    fn apply(&mut self, serial: u64, command: Control) -> Reply {
        use Control::*;
        let now = Instant::now();
        self.advance(now);
        let owner = match command {
            Document(epoch) if epoch > self.epoch => {
                self.sessions.clear();
                self.epoch = epoch;
                return Reply::Ok;
            }
            Document(_) => return Reply::Denied,
            Open(owner)
            | Start(owner, ..)
            | Status(owner, ..)
            | Cancel(owner, ..)
            | Close(owner, _) => owner,
        };
        if owner == 0 || owner != self.epoch {
            return Reply::Denied;
        }
        match command {
            Open(_) if self.sessions.len() < SESSIONS => {
                self.sessions.insert(serial, None);
                Reply::Created(serial)
            }
            Open(_) => Reply::Busy,
            Close(_, session) => {
                if self.sessions.remove(&session).is_some() {
                    Reply::Ok
                } else {
                    Reply::Denied
                }
            }
            Start(_, session, millis) => {
                let full = self.sessions.values().flatten().count() >= OPERATIONS;
                let Some(slot) = self.sessions.get_mut(&session) else {
                    return Reply::Denied;
                };
                if full || slot.is_some() {
                    return Reply::Busy;
                }
                if !(1..=30_000).contains(&millis) {
                    return Reply::Invalid;
                }
                *slot = Some(Operation {
                    id: serial,
                    deadline: now + Duration::from_millis(millis),
                    terminal: None,
                });
                Reply::Created(serial)
            }
            Status(_, session, query) | Cancel(_, session, query) => {
                let Some(slot) = self.sessions.get_mut(&session) else {
                    return Reply::Denied;
                };
                let Some(operation) = slot.as_mut().filter(|operation| operation.id == query)
                else {
                    return Reply::Denied;
                };
                if matches!(command, Cancel(..)) {
                    operation.terminal.get_or_insert(Reply::Cancelled);
                    return Reply::Ok;
                }
                if let Some(terminal) = operation.terminal {
                    *slot = None;
                    terminal
                } else {
                    Reply::Pending
                }
            }
            Document(_) => unreachable!(),
        }
    }
}

enum Frame {
    Check(Zeroizing<Vec<u8>>),
    Control(u64, Control),
    Stop,
}

fn read_frames(mut input: impl Read, frames: async_channel::Sender<Frame>) -> io::Result<()> {
    let timer = Deadline::start()?;
    loop {
        timer.set(None)?;
        let mut first = [0];
        input.read_exact(&mut first)?;
        timer.set(Some(5))?;
        let frame = match protocol::header(&mut input, first[0])? {
            (protocol::STOP, 0) => Frame::Stop,
            (protocol::CHECK, n) => {
                let mut data = Zeroizing::new(vec![0; n]);
                input.read_exact(&mut data)?;
                Frame::Check(data)
            }
            (protocol::CONTROL, 33) => {
                let mut data = [0; 33];
                input.read_exact(&mut data)?;
                let (serial, control) = Control::decode(&data)?;
                Frame::Control(serial, control)
            }
            _ => return Err(ErrorKind::InvalidData.into()),
        };
        let stop = matches!(frame, Frame::Stop);
        frames.try_send(frame).map_err(|_| ErrorKind::BrokenPipe)?;
        if stop {
            return Ok(());
        }
    }
}

type Output = (u8, Option<[u8; 17]>);

async fn serve(
    mut frames: async_channel::Receiver<Frame>,
    replies: &async_channel::Sender<Output>,
) -> io::Result<()> {
    let mut documents = Documents::default();
    let mut last_serial = 0;
    loop {
        let next = documents
            .sessions
            .values()
            .flatten()
            .filter(|operation| operation.terminal.is_none())
            .map(|operation| operation.deadline)
            .min();
        let frame = tokio::select! {
            () = replies.closed() => return Err(ErrorKind::BrokenPipe.into()),
            frame = frames.recv() => frame.ok_or(ErrorKind::BrokenPipe)?,
            () = async {
                match next {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => {
                documents.advance(Instant::now());
                continue;
            }
        };
        let reply = match frame {
            Frame::Stop => return Ok(()),
            Frame::Check(bytes) => {
                ipc::validate_probe(&bytes).map_err(|_| ErrorKind::PermissionDenied)?;
                (protocol::ACCEPTED, None)
            }
            Frame::Control(serial, command) => {
                if serial <= last_serial {
                    return Err(ErrorKind::InvalidData.into());
                }
                last_serial = serial;
                (
                    protocol::RESPONSE,
                    Some(documents.apply(serial, command).encode(serial)),
                )
            }
        };
        replies.try_send(reply).map_err(|_| ErrorKind::BrokenPipe)?;
    }
}

fn run() -> io::Result<()> {
    let timer = Deadline::start()?;
    // File avoids stdin's buffered read-ahead across frame boundaries.
    let mut input = File::from(io::stdin().as_handle().try_clone_to_owned()?);
    let mut output = File::from(io::stdout().as_handle().try_clone_to_owned()?);
    for endpoint in [&input, &output] {
        // Both handles remain owned by the files throughout the check.
        if unsafe { GetFileType(endpoint.as_raw_handle()) } != FILE_TYPE_PIPE {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    protocol::authenticate(&mut input, &mut output)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let sessions = SessionManager::default();
    let (send, frames) = async_channel::channel(1);
    let (replies, mut receive) = async_channel::channel::<Output>(1);
    protocol::ready(&mut output)?;
    std::thread::Builder::new().spawn(move || read_frames(input, send))?;
    timer.set(None)?;
    let writer = std::thread::Builder::new().spawn(move || -> io::Result<()> {
        while let Some((kind, body)) = receive.blocking_recv() {
            timer.set(Some(5))?;
            protocol::send(
                &mut output,
                kind,
                body.as_ref().map_or(&[], |body| &body[..]),
            )?;
            timer.set(None)?;
        }
        Ok(())
    })?;
    let result = runtime.block_on(async {
        let result = serve(frames, &replies).await;
        sessions.shutdown().await.map_err(|_| ErrorKind::Other)?;
        result?;
        replies
            .try_send((protocol::STOPPED, None))
            .map_err(|_| ErrorKind::BrokenPipe)?;
        Ok::<_, io::Error>(())
    });
    drop(replies);
    writer.join().map_err(|_| ErrorKind::Other)??;
    result
}

fn main() -> ExitCode {
    static FILTER: DriverLogFilter = DriverLogFilter(None);
    if FILTER.install().is_err() || run().is_err() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxidex_core::{ProfileId, SessionError};

    #[test]
    fn pipelined_frames_over_capacity_fail_closed() {
        let (send, mut receive) = async_channel::channel(1);
        let mut wire = Vec::new();
        for serial in 1..=2 {
            protocol::send(
                &mut wire,
                protocol::CONTROL,
                &Control::Open(1).encode(serial),
            )
            .unwrap();
        }
        assert_eq!(
            read_frames(wire.as_slice(), send).unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        assert!(matches!(
            receive.try_recv(),
            Ok(Frame::Control(1, Control::Open(1)))
        ));
        assert!(matches!(
            receive.try_recv(),
            Err(async_channel::error::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn shutdown_closes_idle_registry_without_a_database() {
        let sessions = SessionManager::default();
        let profile = ProfileId::new();
        sessions.create_session(profile).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(sessions.shutdown()).unwrap();
        assert!(matches!(
            sessions.create_session(profile),
            Err(SessionError::ShuttingDown)
        ));
    }
}
