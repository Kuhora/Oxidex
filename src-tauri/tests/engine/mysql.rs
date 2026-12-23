use super::*;
use oxidex_core::{SessionState, execution::TransactionState};
use protocol::{SessionOp, SessionReply, TransactionAction};
use serde_json::json;

#[test]
#[ignore = "requires the disposable MySQL 8.4 TLS fixture"]
fn mysql_84_engine_sessions() {
    let fixture = PostgresFixture::read();
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Ok));
    let config = |port: u16, username: &str, read_only: bool| {
        zeroize::Zeroizing::new(format!(
            r#"{{"connect":{{"profileId":"1","config":{{"host":"127.0.0.1","port":{},"database":"probe","username":"{username}","password":"{}","tls":"verifyFull","privateCaHex":"{}","timeoutMs":5000,"frameBytes":1048576,"mysql":true,"readOnly":{read_only}}}}}}}"#,
            port, *fixture.password, fixture.ca,
        ).into_bytes())
    };
    let normal = config(fixture.port, "probe", false);
    let open = |op| {
        let SessionReply::Opening(id) = fixture_session(&engine, 1, op) else {
            panic!("MySQL open rejected")
        };
        id
    };
    let connect = |id| {
        assert_eq!(
            wait_for_session(&engine, 1, id),
            SessionReply::State(SessionState::Connected)
        )
    };
    let close = |session| {
        assert_eq!(
            fixture_session(&engine, 1, SessionOp::Close { session }),
            SessionReply::Closing
        );
        assert_eq!(
            wait_for_session(&engine, 1, session),
            SessionReply::State(SessionState::Closed)
        );
    };
    let open_normal = SessionOp::Open {
        profile: 1,
        config: &normal,
    };
    let writer = open(open_normal);
    let reader = open(open_normal);
    connect(writer);
    connect(reader);
    assert_eq!(
        fixture_session(&engine, 1, open_normal),
        SessionReply::Error(PublicError::LimitExceeded)
    );
    let run = |session, statement: &str| {
        execute_sql(&engine, session, json!({"script":statement}), 10_000)
    };
    let observe = |session| {
        fixture_session(
            &engine,
            1,
            SessionOp::Transaction {
                session,
                action: TransactionAction::Observe,
            },
        )
    };
    let ok = |session, sql| assert_eq!(run(session, sql).1["outcome"], "succeeded");

    ok(
        writer,
        "CREATE TABLE contract_rows(id INT PRIMARY KEY) ENGINE=InnoDB",
    );
    ok(writer, "START TRANSACTION");
    assert_eq!(
        observe(writer),
        SessionReply::Transaction(TransactionState::InTransaction)
    );
    ok(writer, "INSERT INTO contract_rows VALUES (1)");
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows").0.unwrap()[0]["bigInt"],
        "0"
    );
    ok(writer, "COMMIT");
    assert_eq!(
        observe(writer),
        SessionReply::Transaction(TransactionState::Idle)
    );
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows").0.unwrap()[0]["bigInt"],
        "1"
    );
    ok(writer, "START TRANSACTION");
    ok(writer, "INSERT INTO contract_rows VALUES (2)");
    ok(writer, "ROLLBACK");
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows").0.unwrap()[0]["bigInt"],
        "1"
    );
    ok(writer, "START TRANSACTION");
    ok(writer, "CREATE TABLE ddl_commit(id INT)");
    assert_eq!(
        observe(writer),
        SessionReply::Transaction(TransactionState::Idle)
    );

    let row = run(writer, "SELECT NULL, '', X'00FF', CAST(18446744073709551615 AS UNSIGNED), CAST('12345678901234567890.0001' AS DECIMAL(24,4))").0.unwrap();
    assert!(row[0].is_null());
    assert_eq!(row[1]["unverifiedText"]["view"]["ascii"], "");
    assert_eq!(row[2]["bytea"], "00ff");
    assert_eq!(row[3]["unsigned"], "18446744073709551615");
    assert_eq!(row[4]["numeric"], "12345678901234567890.0001");
    assert_eq!(
        run(
            writer,
            "INSERT INTO contract_rows VALUES (10); INSERT INTO contract_rows VALUES (20)"
        )
        .1["outcome"]["failed"],
        "serverRejected"
    );
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows").0.unwrap()[0]["bigInt"],
        "1"
    );
    assert_eq!(
        run(
            writer,
            "LOAD DATA LOCAL INFILE 'unused-oxidex-fixture.csv' INTO TABLE contract_rows"
        )
        .1["outcome"]["failed"],
        "serverRejected"
    );

    let query = start_sql(
        &engine,
        writer,
        json!({"script":"SELECT 17 WHERE SLEEP(12) = 0 /* oxidex cancellation fixture */"}),
        15_000,
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        let row = run(reader, "SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE INFO LIKE 'SELECT 17 WHERE SLEEP(12)%'").0.unwrap();
        if row[0]["bigInt"] == "1" {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        fixture_session(
            &engine,
            2,
            SessionOp::Cancel {
                session: writer,
                query
            }
        ),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert!(matches!(
        fixture_session(
            &engine,
            1,
            SessionOp::Cancel {
                session: writer,
                query
            }
        ),
        SessionReply::Cancellation(_)
    ));
    let report = loop {
        assert!(std::time::Instant::now() < deadline);
        match fixture_session(
            &engine,
            1,
            SessionOp::Report {
                session: writer,
                query,
            },
        ) {
            SessionReply::Pending => std::thread::sleep(Duration::from_millis(20)),
            SessionReply::Terminal(bytes) => {
                break serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
            }
            other => panic!("unexpected terminal status {other:?}"),
        }
    };
    assert_eq!(report["event"]["kind"]["terminal"]["outcome"], "cancelled");
    loop {
        assert!(std::time::Instant::now() < deadline);
        match fixture_session(
            &engine,
            1,
            SessionOp::Poll {
                session: writer,
                query,
            },
        ) {
            SessionReply::End => break,
            SessionReply::Pending | SessionReply::Event(_) => {}
            other => panic!("unexpected drain status {other:?}"),
        }
    }
    assert!(matches!(
        fixture_session(
            &engine,
            1,
            SessionOp::Report {
                session: writer,
                query
            }
        ),
        SessionReply::Terminal(_)
    ));
    ok(writer, "SELECT 73");
    close(writer);

    let catalog = open(SessionOp::OpenCatalog {
        profile: 1,
        config: &normal,
    });
    connect(catalog);
    assert_eq!(run(catalog, "SELECT CONVERT(TABLE_NAME USING utf8mb4) FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'probe' AND TABLE_NAME = 'contract_rows'").0.unwrap()[0]["unverifiedText"]["view"]["ascii"], "contract_rows");
    let metadata = |text: &str, parameters| {
        execute_sql(
            &engine,
            catalog,
            json!({"statement":{"text":text,"parameters":parameters}}),
            5000,
        )
    };
    let (_, reply, _) = metadata(
        "SELECT CONVERT(SCHEMA_NAME USING utf8mb4) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') AND BINARY SCHEMA_NAME > BINARY ? ORDER BY BINARY SCHEMA_NAME LIMIT 33",
        json!([{"text":""}]),
    );
    assert_eq!(reply["outcome"], "succeeded", "{reply}");
    let (row, reply, _) = metadata(
        "SELECT CONVERT(TABLE_NAME USING utf8mb4) FROM information_schema.TABLES WHERE BINARY TABLE_SCHEMA = BINARY ? AND BINARY TABLE_NAME > BINARY ? ORDER BY BINARY TABLE_NAME LIMIT 33",
        json!([{"text":"probe"},{"text":""}]),
    );
    assert_eq!(reply["outcome"], "succeeded", "{reply}");
    assert!(row.is_some());
    assert_eq!(
        fixture_session(
            &engine,
            1,
            SessionOp::CsvStart {
                session: catalog,
                relation: 1,
                import: false
            }
        ),
        SessionReply::Error(PublicError::Unauthorized)
    );
    close(catalog);

    let ro = config(fixture.port, "probe_read", true);
    let restricted = open(SessionOp::Open {
        profile: 1,
        config: &ro,
    });
    connect(restricted);
    ok(restricted, "SELECT COUNT(*) FROM contract_rows");
    let request = serde_json::to_vec(&json!({"execute":{"sessionId":restricted.to_string(),"requestId":"1","sql":{"script":"SET SESSION TRANSACTION READ WRITE"},"options":{"timeoutMs":2000,"maxRows":50,"maxBytes":65536,"batchRows":10}}})).unwrap();
    assert_eq!(
        fixture_session(
            &engine,
            1,
            SessionOp::Execute {
                session: restricted,
                request: &request
            }
        ),
        SessionReply::Error(PublicError::Unsupported)
    );
    close(restricted);

    let relay = CommitRelay::start(fixture.port);
    let forwarded = config(relay.port, "probe", false);
    let writer = open(SessionOp::Open {
        profile: 1,
        config: &forwarded,
    });
    connect(writer);
    ok(writer, "START TRANSACTION");
    ok(writer, "INSERT INTO contract_rows VALUES (99)");
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows WHERE id=99")
            .0
            .unwrap()[0]["bigInt"],
        "0"
    );
    relay.arm.send(()).unwrap();
    relay.armed.recv_timeout(Duration::from_secs(5)).unwrap();
    let query = start_sql(&engine, writer, json!({"script":"COMMIT"}), 10_000);
    assert!(relay.held.recv_timeout(Duration::from_secs(5)).unwrap() > 0);
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows WHERE id=99")
            .0
            .unwrap()[0]["bigInt"],
        "1"
    );
    relay.drop_reply.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        assert!(std::time::Instant::now() < deadline);
        match fixture_session(
            &engine,
            1,
            SessionOp::Poll {
                session: writer,
                query,
            },
        ) {
            SessionReply::End => break,
            SessionReply::Pending | SessionReply::Event(_) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            other => panic!("unexpected poll status {other:?}"),
        }
    }
    let SessionReply::Terminal(report) = fixture_session(
        &engine,
        1,
        SessionOp::Report {
            session: writer,
            query,
        },
    ) else {
        panic!("missing commit terminal");
    };
    let report: serde_json::Value = serde_json::from_slice(&report).unwrap();
    let terminal = &report["event"]["kind"]["terminal"];
    assert_eq!(terminal["outcome"]["unknown"], "transportLost");
    assert_eq!(terminal["report"]["transaction"], "unknown");
    assert_eq!(terminal["report"]["session"], "retired");
    assert_eq!(
        wait_for_session(&engine, 1, writer),
        SessionReply::State(SessionState::Closed)
    );
    relay.worker.join().unwrap();
    assert_eq!(
        run(reader, "SELECT COUNT(*) FROM contract_rows WHERE id=99")
            .0
            .unwrap()[0]["bigInt"],
        "1"
    );
    println!(
        "MySQL COMMIT reply withheld: persisted row observed, engine returned Unknown and retired the session."
    );

    let wide_session = open(open_normal);
    connect(wide_session);
    let wide_sql = format!("SELECT {}", vec!["0"; 2049].join(","));
    let (row, terminal, _) = run(wide_session, &wide_sql);
    assert!(row.is_none());
    assert_eq!(terminal["report"]["session"], "retired");
    assert_eq!(
        wait_for_session(&engine, 1, wide_session),
        SessionReply::State(SessionState::Closed)
    );
    close(reader);
    assert!(engine.shutdown());
}

type Signal<T> = std::sync::mpsc::Sender<T>;
type Wait<T> = std::sync::mpsc::Receiver<T>;

struct CommitRelay {
    port: u16,
    arm: Signal<()>,
    armed: Wait<()>,
    held: Wait<usize>,
    drop_reply: Signal<()>,
    worker: std::thread::JoinHandle<()>,
}

impl CommitRelay {
    fn start(server: u16) -> Self {
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::sync::mpsc::channel;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (arm, arm_request) = channel();
        let (park, armed) = channel();
        let (hold, held) = channel();
        let (drop_reply, drop_request) = channel();
        let worker = std::thread::spawn(move || {
            // The driver opens the cancellation channel first. Keep it usable
            // to let the engine confirm cleanup of the data connection.
            let (mut cancel_client, _) = listener.accept().unwrap();
            let mut cancel_server = TcpStream::connect(("127.0.0.1", server)).unwrap();
            let mut cancel_upload = cancel_client.try_clone().unwrap();
            let mut cancel_target = cancel_server.try_clone().unwrap();
            let upload = std::thread::spawn(move || {
                let _ = std::io::copy(&mut cancel_upload, &mut cancel_target);
                let _ = cancel_target.shutdown(Shutdown::Write);
            });
            let control = std::thread::spawn(move || {
                let _ = std::io::copy(&mut cancel_server, &mut cancel_client);
                let _ = cancel_client.shutdown(Shutdown::Both);
                upload.join().unwrap();
            });
            let (mut client, _) = listener.accept().unwrap();
            let mut remote = TcpStream::connect(("127.0.0.1", server)).unwrap();
            let mut incoming = client.try_clone().unwrap();
            let mut upstream = remote.try_clone().unwrap();
            let data = std::thread::spawn(move || {
                let _ = std::io::copy(&mut incoming, &mut upstream);
                let _ = upstream.shutdown(Shutdown::Write);
            });
            remote
                .set_read_timeout(Some(Duration::from_millis(25)))
                .unwrap();
            let mut buffer = [0; 8192];
            loop {
                match arm_request.try_recv() {
                    Ok(()) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
                match remote.read(&mut buffer) {
                    Ok(0) => panic!("MySQL closed before COMMIT was sent"),
                    Ok(count) => client.write_all(&buffer[..count]).unwrap(),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(error) => panic!("relay read failed: {error}"),
                }
            }
            park.send(()).unwrap();
            remote
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            hold.send(remote.read(&mut buffer).unwrap()).unwrap();
            drop_request.recv_timeout(Duration::from_secs(5)).unwrap();
            let _ = client.shutdown(Shutdown::Both);
            let _ = remote.shutdown(Shutdown::Both);
            data.join().unwrap();
            control.join().unwrap();
        });
        Self {
            port,
            arm,
            armed,
            held,
            drop_reply,
            worker,
        }
    }
}
