use super::{EXE, Engine};
use mongodb::{
    Client,
    bson::{Document, doc, raw::RawDocument},
    options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions},
};
use oxidex_core::{SessionState, mongo::MongoOutcome};
use oxidex_desktop::{
    ipc::PublicError,
    protocol::{Control, MongoOp, Reply, SessionOp, SessionReply},
};
use serde_json::json;
use std::{
    env,
    net::TcpListener,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

struct Fixture {
    port: u16,
    ca_file: PathBuf,
    ca_der: Vec<u8>,
    password: Zeroizing<String>,
    root_password: Zeroizing<String>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            port: env::var("OX_MONGO_PROOF_PORT").unwrap().parse().unwrap(),
            ca_file: PathBuf::from(env::var_os("OX_MONGO_PROOF_CA").unwrap()),
            ca_der: std::fs::read(PathBuf::from(env::var_os("OX_MONGO_PROOF_CA_DER").unwrap()))
                .unwrap(),
            password: Zeroizing::new(env::var("OX_MONGO_PROOF_PASSWORD").unwrap()),
            root_password: Zeroizing::new(env::var("OX_MONGO_PROOF_ROOT").unwrap()),
        }
    }

    fn config(&self, host: &str, ca_der: Option<&[u8]>, password: &str) -> Zeroizing<Vec<u8>> {
        use std::fmt::Write;
        let ca_hex = ca_der.map(|der| {
            let mut hex = String::with_capacity(der.len() * 2);
            for byte in der {
                write!(hex, "{byte:02x}").unwrap();
            }
            hex
        });
        Zeroizing::new(
            serde_json::to_vec(&json!({
                "host": host, "port": self.port, "authDatabase": "admin",
                "privateCaHex": ca_hex,
                "username": "fixture_read", "password": password,
            }))
            .unwrap(),
        )
    }

    fn connect(&self, engine: &Engine, profile: u64) -> u64 {
        let config = self.config("127.0.0.1", Some(&self.ca_der), &self.password);
        let session = open(engine, profile, &config);
        assert_eq!(
            opening(engine, session),
            SessionReply::State(SessionState::Connected)
        );
        session
    }

    fn admin(&self) -> Client {
        Client::with_options(
            ClientOptions::builder()
                .hosts(vec![ServerAddress::Tcp {
                    host: "127.0.0.1".into(),
                    port: Some(self.port),
                }])
                .direct_connection(true)
                .server_selection_timeout(Duration::from_secs(3))
                .tls(Tls::Enabled(
                    TlsOptions::builder()
                        .ca_file_path(self.ca_file.clone())
                        .build(),
                ))
                .credential(
                    Credential::builder()
                        .source("admin".to_string())
                        .username("fixture_admin".to_string())
                        .password(self.root_password.to_string())
                        .build(),
                )
                .build(),
        )
        .unwrap()
    }
}

fn open(engine: &Engine, profile: u64, config: &[u8]) -> u64 {
    let SessionReply::Opening(session) =
        engine.mongo(1, MongoOp::Open { profile, config }).unwrap()
    else {
        panic!("expected opening");
    };
    session
}

fn state(engine: &Engine, session: u64) -> SessionReply {
    engine.session(1, SessionOp::State { session }).unwrap()
}

fn opening(engine: &Engine, session: u64) -> SessionReply {
    wait(|| {
        let reply = state(engine, session);
        (reply != SessionReply::State(SessionState::Connecting)).then_some(reply)
    })
}

fn close(engine: &Engine, session: u64) -> SessionReply {
    assert_eq!(
        engine.session(1, SessionOp::Close { session }),
        Ok(SessionReply::Closing)
    );
    wait(|| {
        let reply = state(engine, session);
        (reply != SessionReply::State(SessionState::Closing)).then_some(reply)
    })
}

fn wait<T>(mut attempt: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = attempt() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(11),
            "native MongoDB operation timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn start(engine: &Engine, session: u64, request: &[u8]) -> u64 {
    let SessionReply::Started(query) = engine
        .mongo(1, MongoOp::Start { session, request })
        .unwrap()
    else {
        panic!("expected document query");
    };
    query
}

fn next(engine: &Engine, session: u64, query: u64) -> SessionReply {
    wait(|| {
        let reply = engine.mongo(1, MongoOp::Poll { session, query }).unwrap();
        (reply != SessionReply::Pending).then_some(reply)
    })
}

fn fetch(engine: &Engine, session: u64, request: &[u8]) -> (Vec<Document>, MongoOutcome) {
    let query = start(engine, session, request);
    let mut rows = Vec::new();
    loop {
        match next(engine, session, query) {
            SessionReply::Event(bytes) => {
                rows.push(RawDocument::from_bytes(&bytes).unwrap().try_into().unwrap())
            }
            SessionReply::Terminal(bytes) => {
                return (rows, serde_json::from_slice(&bytes).unwrap());
            }
            other => panic!("unexpected document response {other:?}"),
        }
    }
}

async fn cursors(admin: &Client) -> Vec<i64> {
    let mut cursor = admin
        .database("admin")
        .aggregate([
            doc! { "$currentOp": { "allUsers": true, "idleCursors": true } },
            doc! { "$match": { "type": "idleCursor", "ns": "probe.items" } },
            doc! { "$project": { "id": "$cursor.cursorId" } },
        ])
        .await
        .unwrap();
    let mut ids = Vec::new();
    while cursor.advance().await.unwrap() {
        ids.push(cursor.deserialize_current().unwrap().get_i64("id").unwrap());
    }
    ids
}

async fn fail_command(admin: &Client, command: &str) {
    admin
        .database("admin")
        .run_command(doc! {
            "configureFailPoint": "failCommand", "mode": { "times": 1 },
            "data": { "appName": "Oxidex", "failCommands": [command], "closeConnection": true },
        })
        .await
        .unwrap();
}

const FIND: &[u8] =
    br#"{"find":{"database":"probe","collection":"items","sort":[["_id",1]],"limit":12}}"#;

#[test]
#[ignore = "requires disposable authenticated MongoDB with verified TLS and failpoints"]
fn mongodb_engine_sessions() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let fixture = Fixture::new();
    let admin = runtime.block_on(async { fixture.admin() });
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Ok));

    // The native grant keeps approved bytes even if the selected source is replaced.
    std::fs::write(
        env::var_os("OX_MONGO_PROOF_CA_DER").unwrap(),
        b"replacement",
    )
    .unwrap();
    let path_config = br#"{"host":"127.0.0.1","port":27017,"authDatabase":"admin","username":"fixture","password":"fixture","caFile":"fixture.pem"}"#;
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Open {
                profile: 1,
                config: path_config
            }
        ),
        Ok(SessionReply::Error(PublicError::InvalidInput))
    );
    let invalid_ca = fixture.config("127.0.0.1", Some(b"replacement"), &fixture.password);
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Open {
                profile: 1,
                config: &invalid_ca
            }
        ),
        Ok(SessionReply::Error(PublicError::InvalidInput))
    );

    for (host, ca, pass, expected) in [
        (
            "127.0.0.1",
            None,
            fixture.password.as_str(),
            PublicError::Transport,
        ),
        (
            "localhost",
            Some(fixture.ca_der.as_slice()),
            fixture.password.as_str(),
            PublicError::Transport,
        ),
        (
            "127.0.0.1",
            Some(fixture.ca_der.as_slice()),
            "invalid",
            PublicError::Authentication,
        ),
    ] {
        let session = open(&engine, 1, &fixture.config(host, ca, pass));
        assert_eq!(opening(&engine, session), SessionReply::Error(expected));
        assert_eq!(
            state(&engine, session),
            SessionReply::State(SessionState::Closed)
        );
    }

    let spent = fixture.connect(&engine, 1);
    runtime.block_on(fail_command(&admin, "listDatabases"));
    assert_eq!(
        fetch(&engine, spent, br#""databases""#).1,
        MongoOutcome::Rejected
    );
    assert_eq!(
        fetch(&engine, spent, br#""databases""#).1,
        MongoOutcome::Rejected
    );
    assert_eq!(
        close(&engine, spent),
        SessionReply::State(SessionState::Closed)
    );
    println!(
        "The authorized CA bytes survived source replacement; a spent password could not reopen a socket"
    );

    let sessions: Vec<_> = [1, 1, 2, 2, 3, 3, 4, 4]
        .map(|profile| fixture.connect(&engine, profile))
        .into();
    let config = fixture.config("127.0.0.1", Some(&fixture.ca_der), &fixture.password);
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Open {
                profile: 1,
                config: &config
            }
        ),
        Ok(SessionReply::Error(PublicError::LimitExceeded))
    );

    // Hold two connections in SQL startup so the mixed budget is checked before authentication.
    let sql_peer = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = sql_peer.local_addr().unwrap().port();
    let sql = |profile: u64, mysql: bool| {
        serde_json::to_vec(
            &json!({"connect":{"profileId":profile.to_string(),"config":{
                "host":"127.0.0.1","port":port,"database":"fixture","username":"fixture",
                "tls":if mysql { "verifyFull" } else { "disable" },
                "timeoutMs":15000,"frameBytes":1048576,"mysql":mysql
            }}}),
        )
        .unwrap()
    };
    for (profile, mysql) in [(1, false), (10, true), (11, false)] {
        assert!(matches!(
            engine.session(
                1,
                SessionOp::Open {
                    profile,
                    config: &sql(profile, mysql)
                }
            ),
            Ok(SessionReply::Opening(_))
        ));
    }
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Open {
                profile: 5,
                config: &config
            }
        ),
        Ok(SessionReply::Error(PublicError::LimitExceeded))
    );
    assert_eq!(
        engine.session(
            1,
            SessionOp::Open {
                profile: 12,
                config: &sql(12, false)
            }
        ),
        Ok(SessionReply::Error(PublicError::LimitExceeded))
    );
    drop(sql_peer);

    let session = sessions[0];
    assert_eq!(
        engine.mongo(
            2,
            MongoOp::Start {
                session,
                request: FIND
            }
        ),
        Ok(SessionReply::Error(PublicError::Unauthorized))
    );
    let sql_payload = br#"{"execute":{"sessionId":"1","requestId":"1","sql":{"script":"SELECT 1"},"options":{"timeoutMs":1000,"maxRows":1,"maxBytes":100,"batchRows":1}}}"#;
    assert_eq!(
        engine.session(
            1,
            SessionOp::Execute {
                session,
                request: sql_payload
            }
        ),
        Ok(SessionReply::Error(PublicError::Unauthorized))
    );
    assert_eq!(
        engine.mongo(1, MongoOp::Start {
            session,
            request: br#"{"find":{"database":"probe","collection":"items","filter":{"$where":"true"},"limit":1}}"#,
        }),
        Ok(SessionReply::Error(PublicError::InvalidInput))
    );
    let (rows, outcome) = fetch(&engine, session, br#""databases""#);
    assert_eq!(outcome, MongoOutcome::Complete);
    assert_eq!(
        rows.iter()
            .map(|row| row.get_str("name").unwrap())
            .collect::<Vec<_>>(),
        ["probe"]
    );
    let (rows, outcome) = fetch(&engine, session, br#"{"collections":{"database":"probe"}}"#);
    assert_eq!(outcome, MongoOutcome::Complete);
    assert!(
        rows.iter()
            .any(|row| row.get_str("name").unwrap() == "items")
    );
    let (rows, outcome) = fetch(
        &engine, session,
        br#"{"find":{"database":"probe","collection":"items","filter":{"_id":{"$gte":2}},"projection":{"_id":1},"sort":[["_id",-1]],"limit":3}}"#,
    );
    assert_eq!(outcome, MongoOutcome::Complete);
    assert_eq!(
        rows.iter()
            .map(|row| row.get_i32("_id").unwrap())
            .collect::<Vec<_>>(),
        [11, 10, 9]
    );
    let (rows, outcome) = fetch(
        &engine,
        session,
        br#"{"find":{"database":"probe","collection":"large","limit":10}}"#,
    );
    assert!(rows.is_empty());
    assert_eq!(outcome, MongoOutcome::Truncated);
    let (rows, outcome) = fetch(
        &engine,
        session,
        br#"{"find":{"database":"probe","collection":"budget","limit":10}}"#,
    );
    assert_eq!(rows.len(), 5);
    assert_eq!(outcome, MongoOutcome::Truncated);
    let stress = br#"{"find":{"database":"probe","collection":"stress","limit":1}}"#;
    let stress_jobs = sessions[..4]
        .iter()
        .map(|&session| (session, start(&engine, session, stress)))
        .collect::<Vec<_>>();
    for (session, query) in stress_jobs {
        let SessionReply::Terminal(bytes) = next(&engine, session, query) else {
            panic!("oversized document reached the native link");
        };
        assert_eq!(
            serde_json::from_slice::<MongoOutcome>(&bytes).unwrap(),
            MongoOutcome::Truncated
        );
    }
    println!(
        "Native limits: 20 reserved sockets, 5 per profile, 4 queries, 64 KiB/document and 256 KiB/query"
    );
    println!("Four large replies were truncated by the contained engine");

    let jobs = sessions[..4]
        .iter()
        .map(|&session| (session, start(&engine, session, FIND)))
        .collect::<Vec<_>>();
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Start {
                session: sessions[4],
                request: FIND
            }
        ),
        Ok(SessionReply::Error(PublicError::Busy))
    );
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Poll {
                session: jobs[0].0,
                query: jobs[1].1
            }
        ),
        Ok(SessionReply::Error(PublicError::Unauthorized))
    );
    for (session, query) in jobs {
        engine.mongo(1, MongoOp::Cancel { session, query }).unwrap();
        let SessionReply::Terminal(bytes) = next(&engine, session, query) else {
            panic!("expected cancelled terminal")
        };
        assert_eq!(
            serde_json::from_slice::<MongoOutcome>(&bytes).unwrap(),
            MongoOutcome::Cancelled
        );
    }
    assert!(runtime.block_on(cursors(&admin)).is_empty());

    let cursor_session = sessions[6];
    let query = start(&engine, cursor_session, FIND);
    assert!(matches!(
        next(&engine, cursor_session, query),
        SessionReply::Event(_)
    ));
    let ids = runtime.block_on(cursors(&admin));
    assert_eq!(ids.len(), 1);
    runtime.block_on(fail_command(&admin, "killCursors"));
    engine
        .mongo(
            1,
            MongoOp::Cancel {
                session: cursor_session,
                query,
            },
        )
        .unwrap();
    let SessionReply::Terminal(bytes) = next(&engine, cursor_session, query) else {
        panic!("expected unknown cleanup")
    };
    assert_eq!(
        serde_json::from_slice::<MongoOutcome>(&bytes).unwrap(),
        MongoOutcome::CleanupUnconfirmed
    );
    assert_eq!(runtime.block_on(cursors(&admin)), ids);
    let failure = wait(|| {
        let reply = state(&engine, cursor_session);
        (reply != SessionReply::State(SessionState::Closing)).then_some(reply)
    });
    assert_eq!(
        failure,
        SessionReply::Error(PublicError::CleanupUnconfirmed)
    );
    assert_eq!(
        engine.mongo(
            1,
            MongoOp::Start {
                session: cursor_session,
                request: FIND
            }
        ),
        Ok(SessionReply::Error(PublicError::Busy))
    );
    runtime.block_on(async {
        admin
            .database("probe")
            .run_command(doc! { "killCursors": "items", "cursors": ids })
            .await
            .unwrap();
    });

    let session = sessions[7];
    runtime.block_on(fail_command(&admin, "getMore"));
    let (_, outcome) = fetch(&engine, session, FIND);
    assert_eq!(outcome, MongoOutcome::CleanupUnconfirmed);
    runtime.block_on(async {
        let ids = cursors(&admin).await;
        if !ids.is_empty() {
            admin
                .database("probe")
                .run_command(doc! { "killCursors": "items", "cursors": ids })
                .await
                .unwrap();
        }
        assert!(cursors(&admin).await.is_empty());
    });
    let stalled = sessions[5];
    let query = start(&engine, stalled, FIND);
    assert!(matches!(
        next(&engine, stalled, query),
        SessionReply::Event(_)
    ));
    runtime.block_on(async {
        admin
            .database("admin")
            .run_command(doc! {
                "configureFailPoint": "failCommand", "mode": { "times": 1 },
                "data": {
                    "appName": "Oxidex", "failCommands": ["killCursors"],
                    "blockConnection": true, "blockTimeMS": 9500,
                },
            })
            .await
            .unwrap();
    });
    engine
        .mongo(
            1,
            MongoOp::Cancel {
                session: stalled,
                query,
            },
        )
        .unwrap();
    let SessionReply::Terminal(bytes) = next(&engine, stalled, query) else {
        panic!("expected the cleanup deadline to retire the session");
    };
    assert_eq!(
        serde_json::from_slice::<MongoOutcome>(&bytes).unwrap(),
        MongoOutcome::CleanupUnconfirmed
    );
    assert_eq!(
        state(&engine, stalled),
        SessionReply::State(SessionState::Closing)
    );
    assert_eq!(
        wait(|| {
            let reply = state(&engine, stalled);
            (reply != SessionReply::State(SessionState::Closing)).then_some(reply)
        }),
        SessionReply::State(SessionState::Closed)
    );
    assert!(runtime.block_on(cursors(&admin)).is_empty());
    println!("Lost or delayed cleanup acknowledgement retired the native session");

    for &session in &sessions[..5] {
        assert_eq!(
            close(&engine, session),
            SessionReply::State(SessionState::Closed)
        );
    }
    assert!(
        !engine.shutdown(),
        "a missing remote acknowledgement cannot yield clean shutdown"
    );
    runtime.block_on(async { admin.shutdown().await });
}

#[test]
fn mongo_wire_is_separate_from_renderer_session_opcodes() {
    let request = MongoOp::Start {
        session: 9,
        request: FIND,
    }
    .encode(3, 2);
    assert!(SessionOp::decode(&request).is_err());
    let (_, _, MongoOp::Start { session, request }) = MongoOp::decode(&request).unwrap() else {
        panic!()
    };
    assert_eq!((session, request), (9, FIND));
}
