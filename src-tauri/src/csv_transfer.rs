use crate::{
    ipc::PublicError,
    protocol::{CsvCompletion, CsvResult, SessionOp, SessionReply},
    supervisor::Engine,
};
use oxidex_core::execution::CSV_CHUNK_BYTES;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::HWND,
    Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
    UI::Controls::Dialogs::*,
};
use windows_sys::w;

pub(super) const START: u8 = 21;
pub(super) const POLL: u8 = 22;

#[derive(Default)]
pub(super) struct Transfer(Option<Active>);

struct Active {
    session: u64,
    stopped: Arc<AtomicBool>,
    result: mpsc::Receiver<SessionReply>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

impl Transfer {
    pub(super) fn owns(&self, session: u64) -> bool {
        self.0
            .as_ref()
            .is_some_and(|active| active.session == session)
    }

    pub(super) fn cancel(&mut self, session: u64) {
        if self.owns(session) {
            self.0.take();
        }
    }

    pub(super) fn request(
        &mut self,
        app: &AppHandle,
        document: u64,
        catalog: Option<u64>,
        read_only: bool,
        bytes: &[u8],
    ) -> SessionReply {
        let result = (|| {
            if bytes.len() != 33 || bytes[1..17] != [0; 16] {
                return Err(PublicError::InvalidInput);
            }
            let session = u64::from_be_bytes(bytes[17..25].try_into().unwrap());
            let argument = u64::from_be_bytes(bytes[25..33].try_into().unwrap());
            if catalog != Some(session) {
                return Err(PublicError::Unauthorized);
            }
            match bytes {
                [POLL, ..] if argument == 0 => {
                    let active = self.0.as_ref().ok_or(PublicError::Unauthorized)?;
                    if active.session != session {
                        return Err(PublicError::Unauthorized);
                    }
                    match active.result.try_recv() {
                        Ok(result) => {
                            self.0.take();
                            Ok(result)
                        }
                        Err(mpsc::TryRecvError::Empty) => Ok(SessionReply::Pending),
                        Err(mpsc::TryRecvError::Disconnected) => {
                            self.0.take();
                            Ok(SessionReply::CsvFinished(CsvCompletion {
                                result: CsvResult::Unknown,
                                retired: true,
                            }))
                        }
                    }
                }
                [START, ..] if (1..=u64::from(u32::MAX)).contains(&(argument >> 1)) => {
                    let import = argument & 1 != 0;
                    let relation = (argument >> 1) as u32;
                    if import && read_only {
                        return Err(PublicError::Unauthorized);
                    }
                    if self.0.is_some() {
                        return Err(PublicError::Busy);
                    }
                    let (send, result) = mpsc::sync_channel(1);
                    let stopped = Arc::new(AtomicBool::new(false));
                    let child = Arc::clone(&stopped);
                    let app = app.clone();
                    std::thread::Builder::new()
                        .name("oxidex-csv".into())
                        .spawn(move || {
                            let result =
                                transfer(&app, document, session, relation, import, &child);
                            let _ = send.send(match result {
                                Ok(result) => SessionReply::CsvFinished(result),
                                Err(error) => SessionReply::Error(error),
                            });
                        })
                        .map_err(|_| PublicError::Unavailable)?;
                    self.0 = Some(Active {
                        session,
                        result,
                        stopped,
                    });
                    Ok(SessionReply::CsvAccepted)
                }
                _ => Err(PublicError::InvalidInput),
            }
        })();
        result.unwrap_or_else(SessionReply::Error)
    }
}

fn pick(app: &AppHandle, import: bool) -> std::io::Result<Option<PathBuf>> {
    let owner: HWND = app
        .get_webview_window("main")
        .and_then(|window| window.hwnd().ok())
        .ok_or_else(|| std::io::Error::other("desktop window is unavailable"))?
        .0;
    let mut text = vec![0_u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrTitle: if import {
            w!("Oxidex — Import PostgreSQL table from CSV")
        } else {
            w!("Oxidex — Export PostgreSQL table to a new CSV file")
        },
        lpstrFilter: w!("CSV files\0*.csv\0"),
        lpstrFile: text.as_mut_ptr(),
        nMaxFile: text.len() as u32,
        lpstrDefExt: w!("csv"),
        Flags: OFN_EXPLORER
            | OFN_PATHMUSTEXIST
            | OFN_DONTADDTORECENT
            | OFN_NOCHANGEDIR
            | if import {
                OFN_FILEMUSTEXIST
            } else {
                OFN_NOTESTFILECREATE
            },
        ..Default::default()
    };
    let selected = unsafe {
        if import {
            GetOpenFileNameW(&mut dialog)
        } else {
            GetSaveFileNameW(&mut dialog)
        }
    };
    if selected == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(None)
        } else {
            Err(std::io::Error::other("native file dialog failed"))
        };
    }
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .ok_or_else(|| std::io::Error::other("invalid file name"))?;
    let path = PathBuf::from(std::ffi::OsString::from_wide(&text[..end]));
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
    {
        return Err(std::io::Error::other("a CSV file is required"));
    }
    Ok(Some(path))
}

struct ExportFile {
    temporary: PathBuf,
    target: PathBuf,
    file: Option<File>,
}

impl ExportFile {
    fn new(target: PathBuf) -> std::io::Result<Self> {
        if target.try_exists()? {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        let temporary = target.with_file_name(format!(".oxidex-{}.tmp", uuid::Uuid::new_v4()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        Ok(Self {
            temporary,
            target,
            file: Some(file),
        })
    }

    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file
            .as_mut()
            .expect("live export file")
            .write_all(bytes)
    }

    fn publish(&mut self) -> std::io::Result<()> {
        self.file.take().expect("live export file").sync_all()?;
        fn wide(path: &Path) -> Vec<u16> {
            path.as_os_str().encode_wide().chain([0]).collect()
        }
        // Keep the final name absent until the complete file can be moved without replacement.
        let moved = unsafe {
            MoveFileExW(
                wide(&self.temporary).as_ptr(),
                wide(&self.target).as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            self.temporary.clear();
            Ok(())
        }
    }
}

impl Drop for ExportFile {
    fn drop(&mut self) {
        self.file.take();
        if !self.temporary.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.temporary);
        }
    }
}

enum Selected {
    Import(File),
    Export(ExportFile),
}

fn transfer(
    app: &AppHandle,
    document: u64,
    session: u64,
    relation: u32,
    import: bool,
    stopped: &AtomicBool,
) -> Result<CsvCompletion, PublicError> {
    let path = match pick(app, import) {
        Ok(Some(path)) => path,
        Ok(None) => {
            return Ok(CsvCompletion {
                result: CsvResult::Cancelled,
                retired: false,
            });
        }
        Err(_) => {
            return Ok(CsvCompletion {
                result: CsvResult::FileError,
                retired: false,
            });
        }
    };
    let file = if import {
        File::open(path).and_then(|file| {
            if !file.metadata()?.is_file() {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            Ok(Selected::Import(file))
        })
    } else {
        ExportFile::new(path).map(Selected::Export)
    };
    let Ok(mut file) = file else {
        return Ok(CsvCompletion {
            result: CsvResult::FileError,
            retired: false,
        });
    };
    let engine = app.state::<Engine>();
    let begin = SessionOp::CsvStart {
        session,
        relation,
        import,
    };
    let stop = || stopped.load(Ordering::Acquire) || super::is_shutting_down(app);
    let query = loop {
        if stop() {
            return Err(PublicError::Shutdown);
        }
        match engine.session(document, begin) {
            Ok(SessionReply::Started(query)) => break query,
            Err(PublicError::Busy) => std::thread::sleep(Duration::from_millis(15)),
            Ok(SessionReply::Error(error)) | Err(error) => return Err(error),
            _ => return Err(PublicError::Protocol),
        }
    };
    let mut eof = false;
    let mut pending = None;
    let mut commit_possible = false;
    let session_result = (|| {
        loop {
            if stop() {
                return Err(PublicError::Shutdown);
            }
            let mut progress = false;
            match engine.session(document, SessionOp::CsvPoll { session, query }) {
                Ok(SessionReply::Pending) | Err(PublicError::Busy) => {}
                Ok(SessionReply::CsvFinished(result)) => return Ok(result),
                Ok(SessionReply::CsvChunk(bytes)) => {
                    let Selected::Export(output) = &mut file else {
                        return Err(PublicError::Protocol);
                    };
                    output.write(&bytes).map_err(|_| PublicError::Unavailable)?;
                    progress = true;
                }
                Ok(SessionReply::Error(error)) | Err(error) => return Err(error),
                _ => return Err(PublicError::Protocol),
            }
            if let Selected::Import(input) = &mut file
                && !eof
            {
                if pending.is_none() {
                    let mut bytes = vec![0; CSV_CHUNK_BYTES];
                    let read = input
                        .read(&mut bytes)
                        .map_err(|_| PublicError::Unavailable)?;
                    bytes.truncate(read);
                    pending = Some(bytes);
                }
                let bytes = pending.as_deref().expect("pending import data");
                match engine.session(
                    document,
                    SessionOp::CsvInput {
                        session,
                        query,
                        data: bytes,
                    },
                ) {
                    Ok(SessionReply::CsvAccepted) => {
                        eof = bytes.is_empty();
                        commit_possible = eof;
                        pending = None;
                        progress = true;
                    }
                    Ok(SessionReply::Pending) | Err(PublicError::Busy) => {}
                    Ok(SessionReply::Error(error)) => return Err(error),
                    Err(error) => {
                        commit_possible = bytes.is_empty();
                        return Err(error);
                    }
                    _ => {
                        commit_possible = bytes.is_empty();
                        return Err(PublicError::Protocol);
                    }
                }
            }
            if !progress {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    })();
    let mut completion = match session_result {
        Ok(completion) => completion,
        Err(_) => {
            let _ = engine.session(document, SessionOp::Close { session });
            CsvCompletion {
                result: CsvResult::Unknown,
                retired: true,
            }
        }
    };
    completion = classify_completion(completion, import && commit_possible);
    if completion.result == CsvResult::Complete
        && let Selected::Export(output) = &mut file
        && (stop() || output.publish().is_err())
    {
        completion.result = CsvResult::FileError;
    }
    Ok(completion)
}

fn classify_completion(mut completion: CsvCompletion, commit_possible: bool) -> CsvCompletion {
    if completion.result == CsvResult::Unknown && !commit_possible {
        completion.result = CsvResult::Interrupted;
    }
    completion
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_distinguishes_precommit_loss_from_lost_commit_confirmation() {
        let lost = CsvCompletion {
            result: CsvResult::Unknown,
            retired: true,
        };
        assert_eq!(
            classify_completion(lost, false),
            CsvCompletion {
                result: CsvResult::Interrupted,
                retired: true
            }
        );
        assert_eq!(classify_completion(lost, true), lost);
        let committed = CsvCompletion {
            result: CsvResult::Complete,
            retired: true,
        };
        assert_eq!(classify_completion(committed, true), committed);
    }

    #[test]
    fn export_publishes_complete_output_without_replacing_a_file() {
        let folder = std::env::temp_dir().join(format!("oxidex-csv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let target = folder.join("transfer.csv");
        let mut output = ExportFile::new(target.clone()).unwrap();
        output.write(b"\"header\"\n\"row\"\n").unwrap();
        assert!(!target.exists());
        output.publish().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"\"header\"\n\"row\"\n");
        std::fs::remove_file(&target).unwrap();

        let mut interrupted = ExportFile::new(target.clone()).unwrap();
        interrupted.write(b"incomplete").unwrap();
        let path = interrupted.temporary.clone();
        std::fs::write(&target, b"existing").unwrap();
        assert!(interrupted.publish().is_err());
        drop(interrupted);
        assert_eq!(std::fs::read(&target).unwrap(), b"existing");
        assert!(!path.exists());
        std::fs::remove_file(&target).unwrap();
        std::fs::remove_dir(&folder).unwrap();
    }
}
