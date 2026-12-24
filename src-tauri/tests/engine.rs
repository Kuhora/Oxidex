//! Real child processes and disposable Windows, pipe and database fixtures.
#![cfg(windows)]

#[path = "engine/csv.rs"]
mod csv;
#[path = "engine/desktop.rs"]
mod desktop;
#[path = "engine/mongo.rs"]
mod mongo;
#[path = "engine/mysql.rs"]
mod mysql;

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

#[test]
fn close_and_revocation_during_postgres_startup() {
    use oxidex_core::SessionState;
    use protocol::{SessionOp, SessionReply};

    let engine = Engine::launch(Path::new(EXE)).unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = format!(
        r#"{{"connect":{{"profileId":"1","config":{{"host":"127.0.0.1","port":{port},"database":"fixture","username":"fixture","tls":"disable","timeoutMs":15000,"frameBytes":1048576}}}}}}"#
    );
    for document in 1..=2 {
        assert_eq!(engine.control(Control::Document(document)), Ok(Reply::Ok));
        let SessionReply::Opening(session) = engine
            .session(
                document,
                SessionOp::Open {
                    profile: 1,
                    config: config.as_bytes(),
                },
            )
            .unwrap()
        else {
            panic!("expected opening")
        };
        let start = std::time::Instant::now();
        let (socket, _) = loop {
            match listener.accept() {
                Ok(accepted) => break accepted,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(start.elapsed() < Duration::from_secs(4));
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        };
        assert_eq!(
            engine
                .session(document, SessionOp::State { session })
                .unwrap(),
            SessionReply::State(SessionState::Connecting)
        );
        if document == 1 {
            assert_eq!(
                engine
                    .session(document, SessionOp::Close { session })
                    .unwrap(),
                SessionReply::Closing
            );
            let start = std::time::Instant::now();
            loop {
                match engine
                    .session(document, SessionOp::State { session })
                    .unwrap()
                {
                    SessionReply::State(SessionState::Closed) => break,
                    SessionReply::State(SessionState::Closing) => {
                        assert!(start.elapsed() < Duration::from_secs(5));
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    other => panic!("unexpected state {other:?}"),
                }
            }
        } else {
            assert_eq!(engine.control(Control::Document(3)), Ok(Reply::Ok));
            assert_eq!(
                engine.session(3, SessionOp::State { session }).unwrap(),
                SessionReply::Error(PublicError::Unauthorized)
            );
            assert!(engine.shutdown());
        }
        drop(socket);
    }
}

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
        *b"XX\x05\x05\0\0\0\x01",
        *b"OX\x05\x0d\0\0\0\x01",
        *b"OX\x05\x07\0\0\0\x01",
        header(0),
        header(MAX_REQUEST as u32 + 1),
        header(u32::MAX),
    ] {
        let mut raw = Raw::connect();
        raw.write(&bytes);
        assert_eq!(raw.exit(3000), 1);
    }
    for prefix in [b"".as_slice(), b"OX", b"OX\x05\x05\0\0\0\x09abc"] {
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

#[test]
fn native_session_interface_requires_document_and_matching_profile() {
    use protocol::{SessionOp, SessionReply};
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    let request = br#"{"connect":{"profileId":"2","config":{"host":"127.0.0.1","database":"test","username":"test","port":5432,"tls":"disable","timeoutMs":100,"frameBytes":16384}}}"#;
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Open {
                    profile: 1,
                    config: request
                }
            )
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Ok));
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Open {
                    profile: 1,
                    config: request
                }
            )
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    let synthetic = created(engine.control(Control::Open(1)).unwrap());
    assert_eq!(
        engine
            .session(1, SessionOp::Close { session: synthetic })
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert_eq!(
        engine.session(1, SessionOp::State { session: 0 }),
        Err(PublicError::InvalidInput)
    );
    assert!(engine.shutdown());
}

#[test]
fn reserved_opcode_is_rejected_by_session_protocol() {
    let mut raw = Raw::connect();
    let mut body = protocol::SessionOp::State { session: 1 }.encode(1, 1);
    body[0] = 14;
    protocol::send(raw.0.stdin.as_mut().unwrap(), protocol::DATABASE, &body).unwrap();
    assert_eq!(raw.exit(3000), 1);
}

#[test]
fn fragmented_reply_rejects_wrong_serial_and_out_of_range_offsets() {
    let fragment = || protocol::SessionReply::Fragment {
        event: 1,
        offset: 8,
        total: 10,
        bytes: vec![1, 2],
    };
    let mut wire = Vec::new();
    protocol::send(&mut wire, protocol::DATABASE_REPLY, &fragment().encode(1)).unwrap();
    assert!(protocol::session_response(&mut wire.as_slice(), 2, 4).is_err());
    assert_eq!(
        protocol::session_response(&mut wire.as_slice(), 1, 4).unwrap(),
        fragment()
    );
    let mut malformed = Vec::new();
    let fragment = protocol::SessionReply::Fragment {
        event: 1,
        offset: u32::MAX,
        total: 10,
        bytes: vec![1, 2],
    };
    protocol::send(
        &mut malformed,
        protocol::DATABASE_REPLY,
        &fragment.encode(1),
    )
    .unwrap();
    assert!(protocol::session_response(&mut malformed.as_slice(), 1, 4).is_err());
}

struct PostgresFixture {
    port: u16,
    ca_path: String,
    password: zeroize::Zeroizing<String>,
    ca: String,
}

impl PostgresFixture {
    fn read() -> Self {
        use std::fmt::Write as _;
        use zeroize::Zeroizing;
        let input = std::io::stdin();
        let mut lines = input.lock().lines();
        let port: u16 = lines
            .next()
            .unwrap()
            .unwrap()
            .trim_start_matches('\u{feff}')
            .parse()
            .unwrap();
        let ca_path = lines.next().unwrap().unwrap();
        let password = Zeroizing::new(lines.next().unwrap().unwrap());
        drop(lines);
        assert_eq!(password.len(), 64);
        assert!(password.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let mut ca = String::new();
        for byte in std::fs::read(&ca_path).unwrap() {
            write!(ca, "{byte:02x}").unwrap();
        }
        Self {
            port,
            ca_path,
            password,
            ca,
        }
    }

    fn config(&self, profile: u64, secret: &str) -> zeroize::Zeroizing<Vec<u8>> {
        self.config_for(profile, secret, "oxidex_probe", false)
    }

    fn config_for(
        &self,
        profile: u64,
        secret: &str,
        username: &str,
        read_only: bool,
    ) -> zeroize::Zeroizing<Vec<u8>> {
        let Self { port, ca, .. } = self;
        zeroize::Zeroizing::new(format!(
            r#"{{"connect":{{"profileId":"{profile}","config":{{"host":"127.0.0.1","port":{port},"database":"oxidex_probe","username":"{username}","password":"{secret}","tls":"verifyFull","privateCaHex":"{ca}","timeoutMs":5000,"frameBytes":1048576,"readOnly":{read_only}}}}}}}"#
        ).into_bytes())
    }

    fn open(&self, engine: &Engine, document: u64, profile: u64, secret: &str) -> u64 {
        use protocol::{SessionOp, SessionReply};
        let config = self.config(profile, secret);
        match fixture_session(
            engine,
            document,
            SessionOp::Open {
                profile,
                config: &config,
            },
        ) {
            SessionReply::Opening(id) => id,
            other => panic!("unexpected open status {other:?}"),
        }
    }
}

fn fixture_session(
    engine: &Engine,
    document: u64,
    op: protocol::SessionOp<'_>,
) -> protocol::SessionReply {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match engine.session(document, op) {
            // Busy from the supervisor means the request did not cross admission.
            Err(PublicError::Busy) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => return result.unwrap(),
        }
    }
}

fn wait_for_session(engine: &Engine, document: u64, session: u64) -> protocol::SessionReply {
    use oxidex_core::SessionState;
    use protocol::{SessionOp, SessionReply};
    let start = std::time::Instant::now();
    loop {
        match fixture_session(engine, document, SessionOp::State { session }) {
            SessionReply::State(SessionState::Connecting | SessionState::Closing) => {
                assert!(start.elapsed() < Duration::from_secs(8));
                std::thread::sleep(Duration::from_millis(20));
            }
            reply => break reply,
        }
    }
}

#[test]
#[ignore = "requires the disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_engine_sessions() {
    use oxidex_core::SessionState;
    use protocol::{SessionOp, SessionReply};

    let fixture = PostgresFixture::read();
    let password = &fixture.password;
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Ok));
    let open = |document, profile, secret: &str| fixture.open(&engine, document, profile, secret);
    let wait = |document, session| wait_for_session(&engine, document, session);

    let active_for_loss = || {
        let session = open(1, 1, password);
        let observer = open(1, 2, password);
        for id in [session, observer] {
            assert_eq!(wait(1, id), SessionReply::State(SessionState::Connected));
        }
        let sql = "SELECT pg_sleep(3) /* process-loss fixture */";
        start_sql(&engine, session, serde_json::json!({"script":sql}), 10_000);
        wait_for_sleep(&engine, 1, observer, sql);
    };
    if let Ok(mode) = std::env::var("OXIDEX_POSTGRES_LOSS") {
        active_for_loss();
        println!("OXIDEX_PID={}", engine.id());
        std::io::stdout().flush().unwrap();
        if mode == "parent" {
            std::thread::sleep(Duration::from_secs(10));
            panic!("fixture parent was not terminated");
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while engine.running() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(engine.probe(SAMPLE), Err(PublicError::Unavailable));
        assert!(!engine.shutdown());
        return;
    }
    let first: Vec<_> = (0..5).map(|_| open(1, 1, password)).collect();
    for &session in &first {
        assert_eq!(
            wait(1, session),
            SessionReply::State(SessionState::Connected)
        );
    }
    let config = fixture.config(1, password);
    for op in [
        SessionOp::Open {
            profile: 1,
            config: &config,
        },
        SessionOp::OpenCatalog {
            profile: 1,
            config: &config,
        },
    ] {
        let SessionReply::Opening(session) = fixture_session(&engine, 1, op) else {
            panic!("expected an asynchronous profile admission result");
        };
        assert_eq!(
            wait(1, session),
            SessionReply::Error(PublicError::LimitExceeded)
        );
        assert_eq!(wait(1, session), SessionReply::State(SessionState::Closed));
    }
    let rejected = open(1, 2, "invalid");
    assert_eq!(
        wait(1, rejected),
        SessionReply::Error(PublicError::Authentication)
    );
    assert_eq!(wait(1, rejected), SessionReply::State(SessionState::Closed));
    let other = open(1, 2, password);
    assert_eq!(wait(1, other), SessionReply::State(SessionState::Connected));
    assert_eq!(
        engine
            .session(2, SessionOp::Close { session: other })
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert_eq!(
        engine
            .session(1, SessionOp::Close { session: first[0] })
            .unwrap(),
        SessionReply::Closing
    );
    assert_eq!(wait(1, first[0]), SessionReply::State(SessionState::Closed));
    let replacement = open(1, 1, password);
    assert_eq!(
        wait(1, replacement),
        SessionReply::State(SessionState::Connected)
    );
    let mut extra_sessions = Vec::new();
    for profile in 3..=16 {
        let session = open(1, profile, password);
        assert_eq!(
            wait(1, session),
            SessionReply::State(SessionState::Connected)
        );
        extra_sessions.push(session);
    }
    let extra = br#"{"connect":{"profileId":"17","config":{"host":"127.0.0.1","database":"unused","username":"unused","port":1,"tls":"disable","timeoutMs":100,"frameBytes":1048576}}}"#;
    for op in [
        SessionOp::Open {
            profile: 17,
            config: extra,
        },
        SessionOp::OpenCatalog {
            profile: 17,
            config: extra,
        },
    ] {
        assert_eq!(
            fixture_session(&engine, 1, op),
            SessionReply::Error(PublicError::LimitExceeded)
        );
    }
    check_query_capacity(&engine, &extra_sessions[..5]);
    for session in extra_sessions.into_iter().skip(5) {
        assert_eq!(
            engine.session(1, SessionOp::Close { session }).unwrap(),
            SessionReply::Closing
        );
        assert_eq!(wait(1, session), SessionReply::State(SessionState::Closed));
    }
    let disconnected = open(1, 3, password);
    assert_eq!(
        wait(1, disconnected),
        SessionReply::State(SessionState::Connected)
    );
    check_real_execution(&engine, replacement, other, disconnected);
    check_streaming(&engine, first[1], first[2], first[3], first[4]);
    let active = start_sql(
        &engine,
        replacement,
        serde_json::json!({"script":"SELECT pg_sleep(20)"}),
        30_000,
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let (row, terminal, _) = execute_sql(
            &engine,
            first[1],
            serde_json::json!({
                "statement": {
                    "text": "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE query = 'SELECT pg_sleep(20)' AND wait_event = 'PgSleep')",
                    "parameters": []
                }
            }),
            2000,
        );
        assert_eq!(terminal["outcome"], "succeeded");
        if row.unwrap()[0]["bool"] == true {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "expected an active PostgreSQL query before revocation"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(engine.control(Control::Document(2)), Ok(Reply::Ok));
    assert_eq!(
        engine
            .session(1, SessionOp::State { session: other })
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert_eq!(
        engine
            .session(2, SessionOp::Close { session: other })
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert_eq!(
        engine
            .session(
                2,
                SessionOp::Poll {
                    session: replacement,
                    query: active
                }
            )
            .unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    let fresh = open(2, 3, password);
    let observer = open(2, 4, password);
    assert_eq!(wait(2, fresh), SessionReply::State(SessionState::Connected));
    assert_eq!(
        wait(2, observer),
        SessionReply::State(SessionState::Connected)
    );
    start_for(
        &engine,
        2,
        fresh,
        serde_json::json!({"script":"SELECT pg_sleep(21)"}),
        30_000,
    );
    wait_for_sleep(&engine, 2, observer, "SELECT pg_sleep(21)");
    let start = std::time::Instant::now();
    assert!(engine.shutdown());
    println!(
        "Active shutdown confirmed in {} ms",
        start.elapsed().as_millis()
    );
    assert!(!engine.running());
    check_postgres_process_loss(fixture.port, &fixture.ca_path, password);
}

fn check_query_capacity(engine: &Engine, sessions: &[u64]) {
    use oxidex_core::{SessionState, execution::CancelStatus};
    use protocol::{SessionOp, SessionReply};
    use serde_json::json;

    let sql = "SELECT pg_sleep(20) /* capacity fixture */";
    let query = start_sql(engine, sessions[0], json!({"script":sql}), 30_000);
    wait_for_sleep(engine, 1, sessions[4], sql);
    let other_query = start_sql(engine, sessions[1], json!({"script":sql}), 30_000);
    assert_ne!(query, other_query);
    for op in [
        SessionOp::Poll {
            session: sessions[1],
            query,
        },
        SessionOp::Cancel {
            session: sessions[1],
            query,
        },
        SessionOp::Abandon {
            session: sessions[1],
            query,
        },
        SessionOp::Report {
            session: sessions[1],
            query,
        },
    ] {
        assert_eq!(
            engine.session(1, op).unwrap(),
            SessionReply::Error(PublicError::Unauthorized)
        );
    }
    for &session in &sessions[2..4] {
        start_sql(engine, session, json!({"script":sql}), 30_000);
    }
    let request = serde_json::to_vec(&json!({
        "execute": {"sessionId":sessions[4].to_string(), "requestId":"1", "sql":{"script":"SELECT 1"},
            "options":{"timeoutMs":2000,"maxRows":10,"maxBytes":1024,"batchRows":1}}
    })).unwrap();
    let spare = SessionOp::Execute {
        session: sessions[4],
        request: &request,
    };
    assert_eq!(
        engine.session(1, spare).unwrap(),
        SessionReply::Error(PublicError::Busy)
    );
    assert!(matches!(
        engine
            .session(
                1,
                SessionOp::Cancel {
                    session: sessions[0],
                    query
                }
            )
            .unwrap(),
        SessionReply::Cancellation(CancelStatus::Requested(_))
    ));
    assert_eq!(
        engine.session(1, spare).unwrap(),
        SessionReply::Error(PublicError::Busy)
    );
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Abandon {
                    session: sessions[0],
                    query
                }
            )
            .unwrap(),
        SessionReply::Abandoned
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        match engine
            .session(
                1,
                SessionOp::Report {
                    session: sessions[0],
                    query,
                },
            )
            .unwrap()
        {
            SessionReply::Pending => {}
            SessionReply::Terminal(bytes) => {
                let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(report["deliveryComplete"], false);
                assert_eq!(report["transportOutputOmitted"], true);
                break;
            }
            reply => panic!("unexpected abandonment report {reply:?}"),
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    for &session in &sessions[..4] {
        assert_eq!(
            engine.session(1, SessionOp::Close { session }).unwrap(),
            SessionReply::Closing
        );
        loop {
            let state = engine.session(1, SessionOp::State { session }).unwrap();
            if state == SessionReply::State(SessionState::Closed) {
                break;
            }
            assert_eq!(state, SessionReply::State(SessionState::Closing));
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        if session == sessions[0] {
            let (_, terminal, _) =
                execute_sql(engine, sessions[4], json!({"script":"SELECT 1"}), 2000);
            assert_eq!(terminal["outcome"], "succeeded");
        }
    }
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Close {
                    session: sessions[4]
                }
            )
            .unwrap(),
        SessionReply::Closing
    );
}

fn check_postgres_process_loss(port: u16, ca_path: &str, password: &str) {
    for kill_parent in [false, true] {
        let mut host = Raw(Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "postgres_17_engine_sessions",
                "--ignored",
                "--nocapture",
            ])
            .env(
                "OXIDEX_POSTGRES_LOSS",
                if kill_parent { "parent" } else { "engine" },
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap());
        writeln!(
            host.0.stdin.take().unwrap(),
            "{port}\n{ca_path}\n{password}"
        )
        .unwrap();
        let mut output = BufReader::new(host.0.stdout.take().unwrap());
        let id = (&mut output)
            .lines()
            .find_map(|line| {
                line.unwrap()
                    .split_once("OXIDEX_PID=")
                    .and_then(|(_, id)| id.parse().ok())
            })
            .expect("host reported an active query before process loss");
        let handle = watch(id, PROCESS_TERMINATE);
        if kill_parent {
            host.0.kill().unwrap();
            host.0.wait().unwrap();
        } else {
            assert_ne!(unsafe { TerminateProcess(handle.as_raw_handle(), 4) }, 0);
        }
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 3000) },
            WAIT_OBJECT_0
        );
        if !kill_parent {
            assert_eq!(host.exit(6000), 0);
        }
    }
    println!("Engine and parent loss each confirmed after PostgreSQL observed an active query.");
}

fn start_for(
    engine: &Engine,
    document: u64,
    session: u64,
    sql: serde_json::Value,
    timeout_ms: u32,
) -> u64 {
    use protocol::{SessionOp, SessionReply};
    let request = serde_json::to_vec(&serde_json::json!({
        "execute": {"sessionId":session.to_string(), "requestId":"9007199254740993", "sql":sql,
             "options":{"timeoutMs":timeout_ms,"maxRows":1000,"maxBytes":16777216,"batchRows":1}}
    }))
    .unwrap();
    let op = SessionOp::Execute {
        session,
        request: &request,
    };
    assert_eq!(
        fixture_session(engine, 99, op),
        SessionReply::Error(PublicError::Unauthorized)
    );
    let SessionReply::Started(query) = fixture_session(engine, document, op) else {
        panic!("failed to start execution");
    };
    query
}

fn start_sql(engine: &Engine, session: u64, sql: serde_json::Value, timeout_ms: u32) -> u64 {
    start_for(engine, 1, session, sql, timeout_ms)
}

fn execute_sql(
    engine: &Engine,
    session: u64,
    sql: serde_json::Value,
    timeout_ms: u32,
) -> (Option<serde_json::Value>, serde_json::Value, bool) {
    execute_for(engine, 1, session, sql, timeout_ms)
}

fn execute_for(
    engine: &Engine,
    document: u64,
    session: u64,
    sql: serde_json::Value,
    timeout_ms: u32,
) -> (Option<serde_json::Value>, serde_json::Value, bool) {
    use protocol::{SessionOp, SessionReply};
    let query = start_for(engine, document, session, sql, timeout_ms);
    let report = SessionOp::Report { session, query };
    assert_eq!(
        fixture_session(
            engine,
            document,
            SessionOp::Poll {
                session,
                query: query + 1
            }
        ),
        SessionReply::Error(PublicError::Unauthorized)
    );
    let mut row = None;
    let mut omitted = false;
    let mut fragment = Vec::new();
    let mut fragment_event = 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "execution did not reach terminal"
        );
        let bytes = match fixture_session(engine, document, SessionOp::Poll { session, query }) {
            SessionReply::Event(bytes) => {
                assert!(fragment.is_empty());
                bytes
            }
            SessionReply::Fragment {
                event,
                offset,
                total,
                bytes,
            } => {
                if offset == 0 {
                    assert!(fragment.is_empty() && event > fragment_event);
                    fragment_event = event;
                }
                assert_eq!(event, fragment_event);
                assert_eq!(offset as usize, fragment.len());
                fragment.extend_from_slice(&bytes);
                if fragment.len() < total as usize {
                    continue;
                }
                assert_eq!(fragment.len(), total as usize);
                std::mem::take(&mut fragment)
            }
            SessionReply::Omitted => {
                omitted = true;
                continue;
            }
            SessionReply::Pending => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            SessionReply::End => {
                assert!(fragment.is_empty());
                break;
            }
            other => panic!("unexpected poll state {other:?}"),
        };
        let event: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(event["queryId"], query.to_string());
        assert_eq!(event["requestId"], "9007199254740993");
        if let Some(batch) = event["kind"].get("batch") {
            row = Some(batch["rows"][0].clone());
        }
    }
    let SessionReply::Terminal(data) = fixture_session(engine, document, report) else {
        panic!("missing terminal report")
    };
    let data: serde_json::Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(data["event"]["queryId"], query.to_string());
    assert_eq!(data["transportOutputOmitted"], omitted);
    assert_eq!(
        engine.session(document, report).unwrap(),
        SessionReply::Error(PublicError::Unauthorized)
    );
    (row, data["event"]["kind"]["terminal"].clone(), omitted)
}

fn check_real_execution(engine: &Engine, session: u64, timeout_session: u64, disconnected: u64) {
    use serde_json::json;
    let statement = |text: &str| json!({"statement": {"text":text, "parameters":[]}});
    let script = |text: &str| json!({"script":text});
    let bind = json!([
        {"numeric":"12345678901234567890.00100"}, {"bigInt":"9223372036854775807"},
        {"text":"Olá 🦀"}, {"bytea":"00ff80"}, null, {"json":"{\"integer\":9007199254740993}"},
        {"array":{"dimensions":[{"lowerBound":-2,"length":2}],"elements":[{"int32":42},null]}}
    ]);
    let (row, terminal, omitted) = execute_sql(
        engine,
        session,
        json!({
          "statement":{"text":"SELECT $1::numeric, $2::int8, $3::text, $4::bytea, $5::text, $6::json, $7::int4[]",
                       "parameters":bind}
        }),
        4000,
    );
    assert!(!omitted);
    assert_eq!(terminal["outcome"], "succeeded");
    let row = row.unwrap();
    for index in [0, 1, 3, 4, 6] {
        assert_eq!(row[index], bind[index]);
    }
    assert_eq!(
        row[2],
        json!({"unverifiedText":{"format":"text","view":{"uninterpreted":"4f6cc3a120f09fa680"}}})
    );
    assert!(row[5].to_string().contains("9007199254740993"));
    let (_, begin, _) = execute_sql(engine, session, script("BEGIN; SELECT 1;"), 4000);
    assert_eq!(begin["report"]["transaction"], "inTransaction");
    let (_, error, _) = execute_sql(engine, session, statement("SELECT 1/0"), 4000);
    assert_eq!(error["report"]["sqlstate"], "22012");
    assert_eq!(error["report"]["transaction"], "failedTransaction");
    assert!(!error.to_string().contains("division by zero"));
    let (_, rollback, _) = execute_sql(engine, session, script("ROLLBACK"), 4000);
    assert_eq!(rollback["report"]["transaction"], "idle");
    let (large, terminal, omitted) = execute_sql(
        engine,
        session,
        statement("SELECT decode(repeat('abcd', 200000), 'hex')"),
        4000,
    );
    assert!(!omitted);
    assert_eq!(terminal["outcome"], "succeeded");
    assert_eq!(
        large.unwrap()[0]["bytea"].as_str().unwrap(),
        "abcd".repeat(200000)
    );
    println!("Lossless fragmented BYTEA: 400000 raw bytes and 800000 hex bytes.");
    let (large, terminal, omitted) = execute_sql(
        engine,
        session,
        statement("SELECT ARRAY[repeat('a', 280000), repeat('b', 280000)]"),
        4000,
    );
    assert!(!omitted);
    assert_eq!(terminal["outcome"], "succeeded");
    let array = large.unwrap();
    let values = &array[0]["array"]["elements"];
    assert_eq!(values[0]["text"].as_str().unwrap(), "a".repeat(280000));
    assert_eq!(values[1]["text"].as_str().unwrap(), "b".repeat(280000));
    println!("Lossless fragmented array: two 280000-byte elements.");
    let (_, timeout, _) = execute_sql(
        engine,
        timeout_session,
        statement("SELECT pg_sleep(3)"),
        250,
    );
    assert_eq!(timeout["report"]["cancellation"], "timeout");
    assert!(timeout["outcome"] == "cancelled" || timeout["outcome"].get("unknown").is_some());
    let (_, lost, _) = execute_sql(
        engine,
        disconnected,
        script("SELECT pg_terminate_backend(pg_backend_pid())"),
        4000,
    );
    assert!(lost["outcome"].get("unknown").is_some());
    assert_eq!(lost["report"]["transaction"], "unknown");
}

fn wait_for_sleep(engine: &Engine, document: u64, observer: u64, sql: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        let (row, terminal, _) = execute_for(
            engine,
            document,
            observer,
            serde_json::json!({
                "statement": {
                    "text": "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE query = $1 AND wait_event = 'PgSleep')",
                    "parameters": [{"text":sql}]
                }
            }),
            2000,
        );
        assert_eq!(terminal["outcome"], "succeeded");
        if row.unwrap()[0]["bool"] == true {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "expected an active PostgreSQL query"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn check_streaming(engine: &Engine, observer: u64, paused: u64, natural: u64, abandoned: u64) {
    use oxidex_core::execution::{CancelOrigin, CancelStatus};
    use protocol::{SessionOp, SessionReply};
    use serde_json::{Value, json};

    let first_fragment = |session, query| {
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        let mut prefix = Vec::new();
        loop {
            let reply = engine
                .session(1, SessionOp::Poll { session, query })
                .unwrap();
            match reply {
                SessionReply::Pending => {}
                SessionReply::Event(bytes) => {
                    let event: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(event["queryId"], query.to_string());
                    prefix.push(event["kind"].clone());
                }
                SessionReply::Fragment {
                    offset: 0,
                    event,
                    total,
                    bytes,
                } => {
                    assert_eq!(event, 3);
                    assert_eq!(prefix.len(), 2);
                    assert_eq!(prefix[0], "started");
                    assert_eq!(prefix[1]["described"]["command"], "0");
                    break (event, total, bytes);
                }
                other => panic!("unexpected first fragment {other:?}"),
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let report = |session, query| -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            match engine
                .session(1, SessionOp::Report { session, query })
                .unwrap()
            {
                SessionReply::Pending => {}
                SessionReply::Terminal(report) => break serde_json::from_slice(&report).unwrap(),
                other => panic!("unexpected report {other:?}"),
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let query = start_sql(
        engine,
        natural,
        json!({"script":"SELECT repeat('x', 350000)"}),
        10_000,
    );
    let (event, total, mut payload) = first_fragment(natural, query);
    let process = watch(engine.id(), PROCESS_QUERY_INFORMATION | PROCESS_VM_READ);
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    assert_ne!(
        unsafe {
            K32GetProcessMemoryInfo(
                process.as_raw_handle(),
                &mut memory,
                size_of_val(&memory) as u32,
            )
        },
        0
    );
    let early = report(natural, query);
    assert_eq!(early["deliveryComplete"], false);
    let mut fragments = 1;
    let mut completed = false;
    let started = std::time::Instant::now();
    loop {
        let reply = engine
            .session(
                1,
                SessionOp::Poll {
                    session: natural,
                    query,
                },
            )
            .unwrap();
        match reply {
            SessionReply::Fragment {
                event: actual,
                offset,
                total: declared,
                bytes,
            } => {
                assert!(!completed);
                assert_eq!(
                    (actual, offset, declared),
                    (event, payload.len() as u32, total)
                );
                payload.extend(bytes);
                fragments += 1;
            }
            SessionReply::Pending => {}
            SessionReply::Event(bytes) => {
                assert_eq!(payload.len(), total as usize);
                assert!(!completed);
                let event: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(event["queryId"], query.to_string());
                assert_eq!(event["kind"]["commandComplete"]["command"], "0");
                completed = true;
            }
            SessionReply::End => {
                assert!(completed);
                break;
            }
            other => panic!("unexpected resumed poll {other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(4));
        std::thread::sleep(Duration::from_millis(35));
    }
    assert_eq!(payload.len(), total as usize);
    let batch: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(batch["queryId"], query.to_string());
    assert_eq!(batch["kind"]["batch"]["command"], "0");
    assert_eq!(
        batch["kind"]["batch"]["rows"][0][0]["scriptField"],
        "x".repeat(350000)
    );
    assert_eq!(report(natural, query)["deliveryComplete"], true);
    println!(
        "Slow consumer reassembled {total} bytes in {fragments} fragments. Engine peak working set at pause: {} bytes.",
        memory.PeakWorkingSetSize
    );

    let stalled = start_sql(
        engine,
        natural,
        json!({"script":"SELECT generate_series(1,500)"}),
        15_000,
    );
    let stalled_report = report(natural, stalled);
    assert_eq!(stalled_report["deliveryComplete"], false);
    assert_eq!(
        stalled_report["event"]["kind"]["terminal"]["report"]["outputComplete"],
        false
    );
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Abandon {
                    session: natural,
                    query: stalled
                }
            )
            .unwrap(),
        SessionReply::Abandoned
    );
    assert_eq!(report(natural, stalled)["transportOutputOmitted"], true);

    let command = "SELECT CASE WHEN n = 1 THEN repeat('p', 370000) ELSE pg_sleep(22)::text END FROM generate_series(1, 2) AS n";
    let query = start_sql(
        engine,
        paused,
        json!({"statement":{"text":command,"parameters":[]}}),
        30_000,
    );
    first_fragment(paused, query);
    wait_for_sleep(engine, 1, observer, command);
    let started = std::time::Instant::now();
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Cancel {
                    session: paused,
                    query
                }
            )
            .unwrap(),
        SessionReply::Cancellation(CancelStatus::Requested(CancelOrigin::User))
    );
    let early = report(paused, query);
    assert_eq!(early["deliveryComplete"], false);
    assert_eq!(
        early["event"]["kind"]["terminal"]["report"]["cancellation"],
        "user"
    );
    let outcome = &early["event"]["kind"]["terminal"]["outcome"];
    assert!(outcome == "cancelled" || outcome.get("unknown").is_some());
    println!(
        "Cancellation report while paused in {} ms",
        started.elapsed().as_millis()
    );
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Abandon {
                    session: paused,
                    query
                }
            )
            .unwrap(),
        SessionReply::Abandoned
    );
    assert_eq!(report(paused, query)["transportOutputOmitted"], true);

    let command = "SELECT pg_sleep(23)";
    let query = start_sql(engine, abandoned, json!({"script":command}), 30_000);
    wait_for_sleep(engine, 1, observer, command);
    assert_eq!(
        engine
            .session(
                1,
                SessionOp::Abandon {
                    session: abandoned,
                    query
                }
            )
            .unwrap(),
        SessionReply::Abandoned
    );
    let discarded = report(abandoned, query);
    assert_eq!(discarded["deliveryComplete"], false);
    assert_eq!(
        discarded["event"]["kind"]["terminal"]["report"]["cancellation"],
        "user"
    );
}
