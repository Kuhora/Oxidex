use super::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

const WIDTH: usize = 350_000;
const ROWS: usize = 8;

pub(super) fn memory(label: &str, engine: &Engine) {
    let root = std::process::id();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert_ne!(snapshot, INVALID_HANDLE_VALUE);
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut parents = BTreeMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    assert_ne!(
        unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) },
        0
    );
    loop {
        parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
        if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            break;
        }
    }
    let mut webviews = 0;
    let (mut resident, mut commit) = (0, 0);
    for &id in parents.keys() {
        let role = if id == root {
            "desktop"
        } else if id == engine.id() {
            "engine"
        } else {
            let mut ancestor = id;
            // A bounded walk also handles a stale parent PID in the snapshot.
            for _ in 0..parents.len() {
                if ancestor == root || !parents.contains_key(&ancestor) {
                    break;
                }
                ancestor = parents[&ancestor];
            }
            if ancestor != root {
                continue;
            }
            webviews += 1;
            "webview-child"
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, id) };
        if handle.is_null() {
            assert_eq!(role, "webview-child");
            println!("MEM-MISSING,{label},{role},{id}");
            continue;
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        if unsafe {
            K32GetProcessMemoryInfo(
                handle.as_raw_handle(),
                (&raw mut counters).cast(),
                size_of_val(&counters) as u32,
            )
        } == 0
        {
            assert_eq!(role, "webview-child");
            println!("MEM-MISSING,{label},{role},{id}");
            continue;
        }
        resident += counters.WorkingSetSize;
        commit += counters.PrivateUsage;
        println!(
            "MEM,{label},{role},{id},{},{},{},{}",
            counters.WorkingSetSize,
            counters.PrivateUsage,
            counters.PeakWorkingSetSize,
            counters.PeakPagefileUsage
        );
    }
    assert!(webviews > 0);
    println!("MEM-TOTAL,{label},{resident},{commit}");
}

struct Stream {
    session: u64,
    query: u64,
    fragment: Vec<u8>,
    sequence: u64,
    total: u32,
    rows: usize,
    fragments: usize,
}

impl Stream {
    fn receive(&mut self, engine: &Engine) -> SessionReply {
        engine
            .session(
                1,
                SessionOp::Poll {
                    session: self.session,
                    query: self.query,
                },
            )
            .unwrap()
    }

    fn append(&mut self, event: u64, offset: u32, total: u32, bytes: &[u8]) -> bool {
        assert_eq!(offset as usize, self.fragment.len());
        if offset == 0 {
            assert!(event > self.sequence && total as usize <= protocol::MAX_ENCODED_EVENT);
            self.sequence = event;
            self.total = total;
        }
        assert_eq!((event, total), (self.sequence, self.total));
        assert!(self.fragment.len() + bytes.len() <= total as usize);
        self.fragments += 1;
        self.fragment.extend_from_slice(bytes);
        if self.fragment.len() != total as usize {
            return false;
        }
        let event: Value = serde_json::from_slice(&self.fragment).unwrap();
        assert_eq!(event["queryId"], self.query.to_string());
        assert_eq!(event["kind"]["batch"]["command"], "0");
        let cell = event["kind"]["batch"]["rows"][0][0]["scriptField"]
            .as_str()
            .unwrap();
        assert_eq!(cell.len(), WIDTH);
        assert!(cell.bytes().all(|byte| byte == b'x'));
        self.rows += 1;
        self.fragment.clear();
        true
    }

    fn report(&self, engine: &Engine) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match engine
                .session(
                    1,
                    SessionOp::Report {
                        session: self.session,
                        query: self.query,
                    },
                )
                .unwrap()
            {
                SessionReply::Terminal(bytes) => return serde_json::from_slice(&bytes).unwrap(),
                SessionReply::Pending => std::thread::sleep(Duration::from_millis(10)),
                reply => panic!("unexpected report {reply:?}"),
            }
            assert!(Instant::now() < deadline);
        }
    }
}

pub(super) fn measure(engine: &Engine, fixture: &PostgresFixture) {
    let sessions: Vec<_> = (0..5)
        .map(|_| fixture.open(engine, 1, 1, &fixture.password))
        .collect();
    for &session in &sessions {
        assert_eq!(
            wait_for_session(engine, 1, session),
            SessionReply::State(SessionState::Connected)
        );
    }
    memory("baseline", engine);
    std::thread::sleep(Duration::from_secs(1));
    memory("idle-settled", engine);
    for paused in [false, true] {
        let rows = if paused { 40 } else { ROWS };
        let start = Instant::now();
        let mut streams: Vec<_> = sessions[..4].iter().map(|&session| Stream {
            session,
            query: start_sql(engine, session, json!({"script":format!("SELECT repeat('x',{WIDTH}) FROM generate_series(1,{rows})")}), 30_000),
            fragment: Vec::new(),
            sequence: 0,
            total: 0,
            rows: 0,
            fragments: 0,
        }).collect();
        let mut first = None;
        let mut fragment_ready = vec![false; streams.len()];
        while fragment_ready.iter().any(|ready| !ready) {
            for (stream, ready) in streams.iter_mut().zip(&mut fragment_ready) {
                if *ready {
                    continue;
                }
                match stream.receive(engine) {
                    SessionReply::Fragment {
                        event,
                        offset,
                        total,
                        bytes,
                    } => {
                        assert!(!stream.append(event, offset, total, &bytes));
                        *ready = true;
                    }
                    SessionReply::Event(_) | SessionReply::Pending => (),
                    reply => panic!("unexpected initial reply {reply:?}"),
                }
            }
            assert!(start.elapsed() < Duration::from_secs(5));
        }
        memory(
            if paused {
                "paused-fragments"
            } else {
                "four-fragments"
            },
            engine,
        );
        if paused {
            let pause = Instant::now();
            std::thread::sleep(Duration::from_secs(6));
            println!("PAUSE,sleep,{}", pause.elapsed().as_micros());
            for (index, stream) in streams.iter().enumerate() {
                let wait = Instant::now();
                let report = stream.report(engine);
                assert_eq!(report["deliveryComplete"], false);
                let terminal = &report["event"]["kind"]["terminal"];
                assert_eq!(terminal["report"]["outputComplete"], false);
                println!(
                    "PAUSE,report-{index},{},{}",
                    wait.elapsed().as_micros(),
                    terminal["outcome"]
                );
                assert_eq!(
                    engine
                        .session(
                            1,
                            SessionOp::Abandon {
                                session: stream.session,
                                query: stream.query
                            }
                        )
                        .unwrap(),
                    SessionReply::Abandoned
                );
                assert_eq!(stream.report(engine)["transportOutputOmitted"], true);
            }
        } else {
            let mut done = vec![false; streams.len()];
            while done.iter().any(|done| !done) {
                for (stream, done) in streams.iter_mut().zip(&mut done) {
                    if *done {
                        continue;
                    }
                    match stream.receive(engine) {
                        SessionReply::Fragment {
                            event,
                            offset,
                            total,
                            bytes,
                        } => {
                            if stream.append(event, offset, total, &bytes) {
                                first.get_or_insert_with(|| start.elapsed().as_micros());
                            }
                        }
                        SessionReply::End => {
                            assert!(stream.fragment.is_empty());
                            assert_eq!(stream.rows, ROWS);
                            assert_eq!(stream.report(engine)["deliveryComplete"], true);
                            *done = true;
                        }
                        SessionReply::Event(_) | SessionReply::Pending => (),
                        reply => panic!("unexpected streaming reply {reply:?}"),
                    }
                }
                assert!(start.elapsed() < Duration::from_secs(15));
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let ended = Instant::now();
        let delivered: usize = streams.iter().map(|stream| stream.rows * WIDTH).sum();
        let fragments: usize = streams.iter().map(|stream| stream.fragments).sum();
        if paused {
            for stream in &streams {
                assert_eq!(
                    engine
                        .session(
                            1,
                            SessionOp::Close {
                                session: stream.session
                            }
                        )
                        .unwrap(),
                    SessionReply::Closing
                );
                assert_eq!(
                    wait_for_session(engine, 1, stream.session),
                    SessionReply::State(SessionState::Closed)
                );
            }
        }
        drop(streams);
        let (_, report, _) = execute_sql(engine, sessions[4], json!({"script":"SELECT 1"}), 2_000);
        assert_eq!(report["outcome"], "succeeded");
        let (case, delta) = (
            if paused { "paused" } else { "slow" },
            ended.duration_since(start),
        );
        println!(
            "LOAD,{case},{},{},{},{},{:.0},{}",
            first.map_or_else(|| "NA".into(), |first| first.to_string()),
            delta.as_micros(),
            delivered,
            fragments,
            delivered as f64 / delta.as_secs_f64(),
            ended.elapsed().as_micros()
        );
        memory(case, engine);
    }
}
