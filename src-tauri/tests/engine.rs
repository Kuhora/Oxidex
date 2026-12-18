//! Real child processes and disposable pipe pairs. No database or WebView2 required.
#![cfg(windows)]

use oxidex_desktop::{
    ipc::{MAX_REQUEST, PublicError},
    protocol::{self, ACCEPTED, CHECK, Control, Reply, STOP, STOPPED},
    supervisor::Engine,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Barrier,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::{JobObjects::*, ProcessStatus::*, Threading::*},
};

const EXE: &str = env!("CARGO_BIN_EXE_oxidex-engine");
const SAMPLE: &[u8] = br#"{"close":{"sessionId":"2"}}"#;

struct Raw(Child);

impl Raw {
    fn spawn() -> Self {
        Self(
            Command::new(EXE)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }
    fn connect() -> Self {
        let mut raw = Self::spawn();
        protocol::client(
            raw.0.stdout.as_mut().unwrap(),
            raw.0.stdin.as_mut().unwrap(),
        )
        .unwrap();
        raw
    }
    fn write(&mut self, bytes: &[u8]) {
        self.0.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }
    fn exit(&mut self, timeout: u32) -> i32 {
        // Child::wait closes stdin. Wait on the process first to prove the peer
        // rejected a header without waiting for more input or EOF.
        assert_eq!(
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), timeout) },
            WAIT_OBJECT_0
        );
        self.0.wait().unwrap().code().unwrap()
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn header(size: u32) -> [u8; 8] {
    let mut h = [b'O', b'X', protocol::VERSION, CHECK, 0, 0, 0, 0];
    h[4..].copy_from_slice(&size.to_be_bytes());
    h
}

#[test]
fn supervised_validation_capacity_and_shutdown() {
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    assert!(engine.running());
    engine.probe(SAMPLE).unwrap();
    let mut body = SAMPLE.to_vec();
    body.resize(MAX_REQUEST, b' ');
    engine.probe(&body).unwrap();
    body.push(b' ');
    assert_eq!(engine.probe(&body), Err(PublicError::LimitExceeded));
    body.pop();
    assert_eq!(
        engine.probe(br#"{"close":{"sessionId":"3"}}"#),
        Err(PublicError::Unauthorized)
    );
    let start = Barrier::new(4);
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    engine.probe(&body)
                })
            })
            .collect();
        let mut completed = 0;
        for call in calls {
            match call.join().unwrap() {
                Ok(()) => completed += 1,
                Err(PublicError::Busy) => (),
                other => panic!("unexpected result {other:?}"),
            }
        }
        assert!(completed >= 1);
        println!(
            "concurrent callers accepted={completed} busy={}",
            4 - completed
        );
    });
    engine.probe(SAMPLE).unwrap();
    assert!(engine.shutdown());
    assert!(engine.shutdown());
    assert!(!engine.running());
    assert_eq!(engine.probe(SAMPLE), Err(PublicError::Unavailable));
}

#[test]
fn fragmented_header_and_clean_stop() {
    let mut raw = Raw::connect();
    for b in header(SAMPLE.len() as u32) {
        raw.write(&[b]);
    }
    raw.write(&SAMPLE[..2]);
    raw.write(&SAMPLE[2..]);
    protocol::ack(raw.0.stdout.as_mut().unwrap(), ACCEPTED).unwrap();
    protocol::send(raw.0.stdin.as_mut().unwrap(), STOP, &[]).unwrap();
    protocol::ack(raw.0.stdout.as_mut().unwrap(), STOPPED).unwrap();
    assert_eq!(raw.exit(3000), 0);
}

#[test]
fn reject_unauthenticated_and_reflected_proof() {
    let mut standalone = Raw(Command::new(EXE)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap());
    assert_eq!(standalone.exit(3000), 1);
    let mut raw = Raw::spawn();
    raw.write(&header(1));
    assert_eq!(raw.exit(3000), 1);
    let mut raw = Raw::spawn();
    protocol::send(raw.0.stdin.as_mut().unwrap(), 1, &[7; 32]).unwrap();
    let mut challenge = [0; 72];
    raw.0
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut challenge)
        .unwrap();
    protocol::send(raw.0.stdin.as_mut().unwrap(), 3, &challenge[40..]).unwrap();
    assert_eq!(raw.exit(3000), 1);
    let mut fake = Vec::new();
    protocol::send(&mut fake, 2, &[0; 64]).unwrap();
    assert!(protocol::client(&mut fake.as_slice(), &mut Vec::new()).is_err());
}

#[test]
fn authenticated_peer_cannot_grant_itself_database_requests() {
    for payload in [
        br#"{"close":{"sessionId":"3"}}"#.as_slice(),
        br#"{"execute":{}}"#,
        b"{",
        b"[]",
    ] {
        let mut raw = Raw::connect();
        protocol::send(raw.0.stdin.as_mut().unwrap(), CHECK, payload).unwrap();
        assert_eq!(raw.exit(3000), 1);
    }
}

#[test]
fn malformed_version_opcode_lengths_and_premature_eof() {
    for bytes in [
        *b"OX\x01\x05\0\0\0\x01",
        *b"XX\x02\x05\0\0\0\x01",
        *b"OX\x02\x0b\0\0\0\x01",
        *b"OX\x02\x07\0\0\0\x01",
        header(0),
        header(MAX_REQUEST as u32 + 1),
        header(u32::MAX),
    ] {
        let mut raw = Raw::connect();
        raw.write(&bytes);
        assert_eq!(raw.exit(3000), 1);
    }
    for prefix in [b"".as_slice(), b"OX", b"OX\x02\x05\0\0\0\x09abc"] {
        let mut raw = Raw::connect();
        raw.write(prefix);
        drop(raw.0.stdin.take());
        assert_eq!(raw.exit(3000), 1);
    }
}

#[test]
fn deadline_covers_partial_frame() {
    let mut raw = Raw::connect();
    raw.write(&header(7));
    raw.write(b"a");
    assert_eq!(raw.exit(8500), 2);
}

#[test]
fn silent_client_cannot_keep_startup_open() {
    let mut raw = Raw::spawn();
    assert_eq!(raw.exit(8500), 2);
}

fn peak(job: &OwnedHandle) -> usize {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    assert_ne!(
        unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        },
        0
    );
    info.PeakProcessMemoryUsed
}

#[test]
fn sixteen_mib_header_has_no_body_allocation() {
    let mut raw = Raw::connect();
    let process = raw.0.as_raw_handle();
    let job = unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        assert!(!h.is_null());
        let job = OwnedHandle::from_raw_handle(h);
        assert_ne!(AssignProcessToJobObject(h, process), 0);
        job
    };
    let mut info = PROCESS_MEMORY_COUNTERS::default();
    assert_ne!(
        unsafe { K32GetProcessMemoryInfo(process, &mut info, size_of_val(&info) as u32) },
        0
    );
    let before = peak(&job);
    raw.write(&header(16 * 1024 * 1024));
    assert_eq!(raw.exit(3000), 1);
    let after = peak(&job);
    println!(
        "engine bytes ws={} commit={} job_peak_before={before} job_peak_after={after}",
        info.WorkingSetSize, info.PagefileUsage
    );
    assert!(after > 0 && after < info.PagefileUsage + 16 * 1024 * 1024);
}

fn watch(id: u32, rights: u32) -> OwnedHandle {
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE | rights, 0, id);
        assert!(!handle.is_null());
        OwnedHandle::from_raw_handle(handle)
    }
}

fn created(reply: Reply) -> u64 {
    if let Reply::Created(id) = reply {
        id
    } else {
        panic!("Expected id, got {reply:?}")
    }
}

fn start_activity(engine: &Engine) -> (u64, u64) {
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Ok));
    let session = created(engine.control(Control::Open(1)).unwrap());
    let query = created(engine.control(Control::Start(1, session, 30_000)).unwrap());
    (session, query)
}

#[test]
fn simultaneous_operations_cancel_saturate_and_recover() {
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    let (first, first_query) = start_activity(&engine);
    let sessions: Vec<_> = (0..4)
        .map(|_| created(engine.control(Control::Open(1)).unwrap()))
        .collect();
    let queries: Vec<_> = sessions[..3]
        .iter()
        .map(|&session| created(engine.control(Control::Start(1, session, 30_000)).unwrap()))
        .collect();
    assert_eq!(
        engine.control(Control::Start(1, sessions[3], 1)),
        Ok(Reply::Busy)
    );
    assert_eq!(
        engine.control(Control::Status(1, first, first_query)),
        Ok(Reply::Pending)
    );
    assert_eq!(
        engine.control(Control::Cancel(1, first, queries[0])),
        Ok(Reply::Denied)
    );
    assert_eq!(
        engine.control(Control::Cancel(1, first, first_query)),
        Ok(Reply::Ok)
    );
    assert_eq!(
        engine.control(Control::Start(1, sessions[3], 1)),
        Ok(Reply::Busy)
    );
    assert_eq!(
        engine.control(Control::Status(1, first, first_query)),
        Ok(Reply::Cancelled)
    );
    let last = created(engine.control(Control::Start(1, sessions[3], 1)).unwrap());
    let expires = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        match engine
            .control(Control::Status(1, sessions[3], last))
            .unwrap()
        {
            Reply::Done => break,
            Reply::Pending => {
                assert!(std::time::Instant::now() < expires);
                std::thread::sleep(Duration::from_millis(5));
            }
            unexpected => panic!("Unexpected status {unexpected:?}"),
        }
    }
    assert_eq!(
        engine.control(Control::Status(1, sessions[0], queries[0])),
        Ok(Reply::Pending)
    );
    assert!(engine.shutdown());
}

#[test]
fn document_rotation_and_close_revoke_sessions_and_queries() {
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    assert_eq!(engine.control(Control::Open(0)), Ok(Reply::Denied));
    let (session, query) = start_activity(&engine);
    assert_eq!(
        engine.control(Control::Status(2, session, query)),
        Ok(Reply::Denied)
    );
    assert_eq!(engine.control(Control::Document(2)), Ok(Reply::Ok));
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Denied));
    assert_eq!(
        engine.control(Control::Cancel(1, session, query)),
        Ok(Reply::Denied)
    );
    assert_eq!(
        engine.control(Control::Status(2, session, query)),
        Ok(Reply::Denied)
    );
    let new_session = created(engine.control(Control::Open(2)).unwrap());
    assert_ne!(session, new_session);
    let new_query = created(
        engine
            .control(Control::Start(2, new_session, 30_000))
            .unwrap(),
    );
    assert_eq!(
        engine.control(Control::Close(2, new_session)),
        Ok(Reply::Ok)
    );
    assert_eq!(
        engine.control(Control::Status(2, new_session, new_query)),
        Ok(Reply::Denied)
    );
    assert!(engine.shutdown());
}

#[test]
fn rejects_duplicate_requests_and_late_or_incompatible_replies() {
    let mut raw = Raw::connect();
    let command = Control::Document(1);
    protocol::send(
        raw.0.stdin.as_mut().unwrap(),
        protocol::CONTROL,
        &command.encode(1),
    )
    .unwrap();
    assert_eq!(
        protocol::response(raw.0.stdout.as_mut().unwrap(), 1, command).unwrap(),
        Reply::Ok
    );
    protocol::send(
        raw.0.stdin.as_mut().unwrap(),
        protocol::CONTROL,
        &Control::Open(1).encode(1),
    )
    .unwrap();
    assert_eq!(raw.exit(3000), 1);
    let mut wire = Vec::new();
    for (reply, serial) in [(Reply::Ok, 1), (Reply::Ok, 1), (Reply::Pending, 2)] {
        protocol::send(&mut wire, protocol::RESPONSE, &reply.encode(serial)).unwrap();
    }
    let mut input = wire.as_slice();
    assert_eq!(
        protocol::response(&mut input, 1, command).unwrap(),
        Reply::Ok
    );
    assert!(protocol::response(&mut input, 2, command).is_err());
    assert!(protocol::response(&mut input, 2, command).is_err());
}

#[test]
fn startup_failure_and_engine_loss_are_terminal() {
    assert!(Engine::launch(&Path::new(EXE).with_file_name("missing-engine-test.exe")).is_err());
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    start_activity(&engine);
    let handle = watch(engine.id(), PROCESS_TERMINATE);
    unsafe {
        assert_ne!(TerminateProcess(handle.as_raw_handle(), 4), 0);
        assert_eq!(
            WaitForSingleObject(handle.as_raw_handle(), 3000),
            WAIT_OBJECT_0
        );
    }
    assert!(!engine.running());
    assert_eq!(engine.probe(SAMPLE), Err(PublicError::Unavailable));
    assert!(!engine.shutdown());
}

#[test]
fn parent_loss_leaves_no_engine() {
    if std::env::var_os("OXIDEX_TEST_HOST").is_some() {
        let engine = Engine::launch(Path::new(EXE)).unwrap();
        start_activity(&engine);
        println!("OXIDEX_PID={}", engine.id());
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(15));
        return;
    }
    let mut host = Raw(Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "parent_loss_leaves_no_engine", "--nocapture"])
        .env("OXIDEX_TEST_HOST", "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap());
    let id = BufReader::new(host.0.stdout.take().unwrap())
        .lines()
        .find_map(|line| {
            line.unwrap()
                .split_once("OXIDEX_PID=")
                .and_then(|(_, s)| s.parse().ok())
        })
        .unwrap();
    let handle = watch(id, 0);
    host.0.kill().unwrap();
    host.0.wait().unwrap();
    assert_eq!(
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 3000) },
        WAIT_OBJECT_0
    );
}
