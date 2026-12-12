//! One release-process sample. PowerShell observes this process at two barriers.
use super::*;
use std::io::Write;
use std::time::Instant;

struct Case {
    rows: usize,
    width: usize,
    sessions: usize,
    mode: String,
}

impl Case {
    fn from_name(name: &str) -> Self {
        let mut case = Self {
            rows: 1000,
            width: 8,
            sessions: 1,
            mode: name.into(),
        };
        match name {
            "rows100" => case.rows = 100,
            "rows1000" | "slow" | "pause" | "cancel-execute" | "cancel-stream" => (),
            "rows10000" => case.rows = 10000,
            "rows100000" => case.rows = 100000,
            "rows1000000" => case.rows = 1000000,
            "field64k" | "field1m" | "field16m" | "frame-limit" => {
                case.rows = 1;
                case.width = match name {
                    "field64k" => 65536,
                    "field1m" => 1 << 20,
                    "frame-limit" => PostgresConfig::MAX_BACKEND_FRAME - 11,
                    _ => 16 << 20,
                };
            }
            "parallel5" | "parallel10" | "parallel20" => {
                case.rows = 10000;
                case.sessions = name["parallel".len()..].parse().unwrap();
            }
            _ => panic!("unknown benchmark case"),
        }
        case
    }

    fn sql(&self) -> Sql {
        Sql::Script(match self.mode.as_str() {
            "cancel-execute" => "SELECT pg_sleep(20)".into(),
            // Enough data to flush the first batch before the server pauses.
            "cancel-stream" => "SELECT CASE WHEN i = 10000 THEN pg_sleep(20)::text ELSE 'xxxxxxxx' END FROM generate_series(1,10000) i".into(),
            _ => format!("SELECT repeat('x',{}) FROM generate_series(1,{})",self.width,self.rows),
        })
    }
}

#[derive(Default)]
struct Stats {
    first: Option<Duration>,
    terminal: Duration,
    rows: usize,
    bytes: usize,
    cancellation: Option<Duration>,
}

fn distribution(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    if times.is_empty() {
        return "0,NA,NA,NA".into();
    }
    let middle = times.len() / 2;
    let median = if times.len().is_multiple_of(2) {
        let lower = times[middle - 1];
        lower + (times[middle] - lower) / 2
    } else {
        times[middle]
    };
    format!(
        "{},{},{},{}",
        times.len(),
        times[0].as_micros(),
        median.as_micros(),
        times[times.len() - 1].as_micros(),
    )
}

async fn consume(
    manager: Arc<SessionManager>,
    id: SessionId,
    mut stream: ExecutionStream,
    case: Arc<Case>,
    start: Instant,
    mut requested: Option<Instant>,
) -> Stats {
    let mut stats = Stats::default();
    let mut truncated = false;
    let mut count = None;
    if case.mode == "pause" {
        sleep(Duration::from_millis(750)).await;
    }
    while let Some(event) = stream.recv().await {
        match event.kind {
            Event::Batch { rows, .. } => {
                stats.first.get_or_insert_with(|| start.elapsed());
                if case.mode == "cancel-stream" && requested.is_none() {
                    requested = Some(Instant::now());
                    assert_eq!(
                        manager.cancel(id, stream.query_id()),
                        CancelStatus::Requested(CancelOrigin::User)
                    );
                }
                for row in rows.rows() {
                    let [Value::ScriptField(value)] = row.as_slice() else {
                        panic!("unexpected field")
                    };
                    assert_eq!(value.len(), case.width);
                    stats.rows += 1;
                    stats.bytes += value.len();
                }
                if case.mode == "slow" {
                    sleep(Duration::from_millis(20)).await;
                }
            }
            Event::CommandComplete { completion, .. } => count = completion.driver_count,
            Event::Truncated { .. } => truncated = true,
            Event::Terminal(outcome) => {
                stats.terminal = start.elapsed();
                let report = stream.report().unwrap();
                if let Some(at) = requested {
                    stats.cancellation = Some(at.elapsed());
                    assert_eq!(outcome, Outcome::Cancelled);
                    assert_eq!(report.delivery, CancelDelivery::Sent);
                    assert_eq!(report.session, SessionDisposition::Retired);
                } else if case.mode == "field16m" {
                    assert!(matches!(outcome, Outcome::Unknown(_)));
                    assert_eq!(report.session, SessionDisposition::Retired);
                    assert!(!report.output_complete && !truncated);
                    assert_eq!((stats.rows, stats.bytes), (0, 0));
                } else {
                    assert_eq!(outcome, Outcome::Succeeded);
                    assert_eq!(count, Some(case.rows as u64));
                    let expected = if case.width > MAX_BATCH_BYTES {
                        0
                    } else {
                        case.rows.min(1000)
                    };
                    assert_eq!(stats.rows, expected);
                    assert_eq!(truncated, expected < case.rows);
                    assert_eq!(report.output_complete, !truncated);
                }
                return stats;
            }
            Event::OutputOmitted { .. } if requested.is_none() => panic!("unexpected omission"),
            Event::EncodingChanged => panic!("encoding changed"),
            _ => (),
        }
    }
    panic!("missing Terminal")
}

async fn measure(
    manager: Arc<SessionManager>,
    ids: Vec<SessionId>,
    case: Arc<Case>,
    observer: Option<(SessionId, i32)>,
) -> (Stats, Duration, String, String) {
    let mut tasks = JoinSet::new();
    let start = Instant::now();
    for &id in &ids {
        let stream = manager.execute(request(id, case.sql())).unwrap();
        let mut requested = None;
        if let Some((other, pid)) = observer {
            let guard = operation(&manager, other).unwrap();
            let client = guard.client.as_ref().unwrap();
            timeout(DEADLINE,async {
                while client.query_opt("SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND state='active' AND wait_event='PgSleep'", &[&pid]).await.unwrap().is_none(){
                    sleep(Duration::from_millis(5)).await;
                }
            }).await.unwrap();
            requested = Some(Instant::now());
            assert_eq!(
                manager.cancel(id, stream.query_id()),
                CancelStatus::Requested(CancelOrigin::User)
            );
        }
        tasks.spawn(consume(
            manager.clone(),
            id,
            stream,
            case.clone(),
            start,
            requested,
        ));
    }
    let mut all = Stats::default();
    let mut first = Vec::with_capacity(ids.len());
    let mut terminal = Vec::with_capacity(ids.len());
    while let Some(result) = tasks.join_next().await {
        let stats = result.unwrap();
        first.extend(stats.first);
        terminal.push(stats.terminal);
        all.first = all.first.into_iter().chain(stats.first).min();
        all.terminal = all.terminal.max(stats.terminal);
        all.rows += stats.rows;
        all.bytes += stats.bytes;
        all.cancellation = stats.cancellation.or(all.cancellation);
    }
    manager.shutdown().await.unwrap();
    let cleanup = start.elapsed().saturating_sub(all.terminal);
    assert_eq!(all.cancellation.is_some(), case.mode.starts_with("cancel-"));
    assert_eq!(terminal.len(), ids.len());
    assert!(
        ids.iter()
            .all(|&id| manager.state(id) == SessionState::Closed)
    );
    (all, cleanup, distribution(first), distribution(terminal))
}

async fn smoke(mut peer: TcpStream, server: TcpListener, case: Arc<Case>) {
    frame(&mut peer, b'Q').await;
    describe(&mut peer).await;
    if matches!(case.mode.as_str(), "field16m" | "frame-limit") {
        peer.write_u8(b'D').await.unwrap();
        peer.write_u32(case.width as u32 + 10).await.unwrap();
        if case.mode == "field16m" {
            // A conforming client closes on the header alone.
            timeout(DEADLINE, released(peer, false)).await.unwrap();
            return;
        }
        peer.write_u16(1).await.unwrap();
        peer.write_u32(case.width as u32).await.unwrap();
        for _ in 0..case.width / 8192 {
            peer.write_all(&[b'x'; 8192]).await.unwrap();
        }
        peer.write_all(&[b'x'; 8192][..case.width % 8192])
            .await
            .unwrap();
        send(&mut peer, b'C', b"SELECT 1\0").await;
    } else {
        for _ in 0..case.rows {
            data(&mut peer, "xxxxxxxx").await;
        }
        if case.mode == "cancel-stream" {
            cancellation::packet(&server).await;
            cancellation::error(&mut peer, "57014").await;
        } else {
            send(
                &mut peer,
                b'C',
                format!("SELECT {}\0", case.rows).as_bytes(),
            )
            .await;
        }
    }
    ready(&mut peer).await;
    fence_response(&mut peer).await;
    released(peer, true).await;
}

fn barrier(message: &str) {
    println!("\n{message}");
    std::io::stdout().flush().unwrap();
    let mut response = String::new();
    std::io::stdin().read_line(&mut response).unwrap();
    assert!(response.trim() == "continue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "use postgres-validation.ps1 -Benchmark or -BenchmarkSmoke"]
async fn release_measurement() {
    let release = !cfg!(debug_assertions);
    assert!(release, "release build required");
    install_filter();
    let name = std::env::var("OXIDEX_BENCH_CASE").unwrap();
    let mut case = Case::from_name(name.strip_prefix("smoke-").unwrap_or(&name));
    if name == "smoke-cancel-stream" {
        // Keep the original one-batch cancellation control.
        case.rows = 100;
    }
    let case = Arc::new(case);
    let manager = Arc::new(SessionManager::default());
    let mut ids = vec![];
    let mut observer = None;
    let mut peers = JoinSet::new();
    if name.starts_with("smoke-") {
        for _ in 0..case.sessions {
            let id = manager.create_session(ProfileId::new()).unwrap();
            let server = listener().await;
            let socket = open(&manager, id, &server).await;
            peers.spawn(smoke(socket, server, case.clone()));
            ids.push(id);
        }
    } else {
        let config = fixture_config();
        let mut profile = ProfileId::new();
        for i in 0..case.sessions {
            if i > 0 && i % 5 == 0 {
                profile = ProfileId::new();
            }
            let id = manager.create_session(profile).unwrap();
            manager.connect(id, config()).await.unwrap();
            ids.push(id);
        }
        if case.mode == "cancel-execute" {
            let other = manager.create_session(profile).unwrap();
            manager.connect(other, config()).await.unwrap();
            let pid = tls_pid(
                operation(&manager, ids[0])
                    .unwrap()
                    .client
                    .as_ref()
                    .unwrap(),
            )
            .await;
            observer = Some((other, pid));
        }
    }
    barrier("OXIDEX_READY");
    let (s, cleanup, first, terminal) = timeout(
        Duration::from_secs(80),
        measure(manager, ids, case, observer),
    )
    .await
    .unwrap();
    while let Some(peer) = peers.join_next().await {
        peer.unwrap();
    }
    let micros =
        |d: Option<Duration>| d.map_or_else(|| "NA".to_owned(), |v| v.as_micros().to_string());
    barrier(&format!(
        "OXIDEX_RESULT {},{},{},{},{:.2},{},{},{first},{terminal}",
        micros(s.first),
        s.terminal.as_micros(),
        s.rows,
        s.bytes,
        s.rows as f64 / s.terminal.as_secs_f64(),
        micros(s.cancellation),
        cleanup.as_micros()
    ));
}
