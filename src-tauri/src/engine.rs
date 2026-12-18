//! The only process that owns the database registry.
use oxidex_core::{SessionManager, execution::DriverLogFilter};
use oxidex_desktop::{ipc, protocol};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::windows::io::{AsHandle, AsRawHandle},
    process::ExitCode,
    sync::mpsc::{self, SyncSender},
    time::Duration,
};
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

fn serve(input: &mut impl Read, out: &mut impl Write, timer: &Deadline) -> io::Result<()> {
    protocol::ready(out)?;
    loop {
        timer.set(None)?;
        let mut first = [0];
        input.read_exact(&mut first)?;
        timer.set(Some(5))?;
        match protocol::header(input, first[0])? {
            (protocol::STOP, 0) => return Ok(()),
            (protocol::CHECK, n) => {
                let mut data = Zeroizing::new(vec![0; n]);
                input.read_exact(&mut data)?;
                ipc::validate_probe(&data).map_err(|_| ErrorKind::PermissionDenied)?;
                protocol::send(out, protocol::ACCEPTED, &[])?;
            }
            _ => return Err(ErrorKind::InvalidData.into()),
        }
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
    let result = serve(&mut input, &mut output, &timer);
    timer.set(Some(8))?;
    runtime
        .block_on(sessions.shutdown())
        .map_err(|_| ErrorKind::Other)?;
    result?;
    protocol::send(&mut output, protocol::STOPPED, &[])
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
