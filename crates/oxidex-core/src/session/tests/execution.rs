use super::*;
use crate::execution::{ExecutionEventKind as Event, ExecutionOutcome as Outcome, *};
use log::{Log, Metadata, Record};
use std::{num::NonZeroU64, sync::Once};

struct Probe;
impl Log for Probe {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &Record<'_>) {
        assert!(!record.target().starts_with("tokio_postgres"));
        assert!(!record.args().to_string().contains(SECRET));
    }
    fn flush(&self) {}
}

fn install_filter() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        DriverLogFilter(Some(&Probe)).install().unwrap();
        log::set_max_level(log::LevelFilter::Trace);
        assert!(log::log_enabled!(log::Level::Trace));
        for target in [
            "tokio_postgres",
            "tokio_postgres::prepare",
            "tokio_postgres::query",
            "tokio_postgres::simple_query",
        ] {
            assert!(!log::log_enabled!(target: target, log::Level::Debug));
            log::error!(target: target, "{SECRET}");
        }
    });
}

fn request(id: SessionId, sql: Sql) -> ExecutionRequest {
    ExecutionRequest {
        request_id: RequestId(NonZeroU64::MIN),
        session_id: id,
        sql,
        options: ExecutionOptions::default(),
    }
}

fn statement(sql: &str, parameters: Vec<Value>) -> Sql {
    Sql::Statement {
        sql: sql.into(),
        parameters,
    }
}

async fn collect(manager: &SessionManager, request: ExecutionRequest) -> (QueryId, Vec<Event>) {
    let mut events = vec![];
    let options = request.options;
    let request_id = request.request_id;
    let mut stream = manager.execute(request).unwrap();
    let query = stream.query_id();
    while let Some(event) = stream.recv().await {
        assert_eq!(event.request_id, request_id);
        assert_eq!(query, event.query_id);
        assert!(!format!("{event:?}").contains(SECRET));
        events.push(event.kind);
    }
    validate_events(&events, options);
    (query, events)
}

// Independent check over the delivered prefix, including interrupted commands.
fn validate_events(events: &[Event], options: ExecutionOptions) {
    let [Event::Started, body @ .., Event::Terminal(outcome)] = events else {
        panic!("missing execution boundaries");
    };
    let mut next = CommandIndex(0);
    let mut width = None;
    let mut truncated = false;
    let mut omitted = false;
    let mut encoding_changed = false;
    let mut count = 0;
    let mut total = 0;
    for event in body {
        assert!(!encoding_changed);
        match event {
            Event::EncodingChanged => encoding_changed = true,
            Event::OutputOmitted { from, .. } => {
                assert!(!omitted && *from == next);
                omitted = true;
            }
            Event::Described { command, columns } => {
                assert!(!omitted && *command == next && width.is_none());
                width = Some(match columns {
                    ResultColumns::Script(names) => names.len(),
                    ResultColumns::Statement(columns) => columns.len(),
                    ResultColumns::Mysql(_) => panic!("unexpected MySQL metadata"),
                });
            }
            Event::Batch { command, rows } => {
                assert!(!omitted && !truncated && *command == next);
                assert!((1..=options.batch_rows()).contains(&rows.rows().len()));
                assert!(rows.rows().iter().all(|r| Some(r.len()) == width));
                count += rows.rows().len();
                total += rows.rows().len();
                assert!(count <= options.max_rows() && total <= 4096);
            }
            Event::Truncated { command, .. } => {
                assert!(!omitted && !truncated && *command == next && width.is_some());
                truncated = true;
            }
            Event::CommandComplete { command, .. } => {
                assert!(!omitted && *command == next);
                next.0 += 1;
                width = None;
                truncated = false;
                count = 0;
            }
            _ => panic!("unexpected event inside execution"),
        }
    }
    if *outcome == Outcome::Succeeded && !omitted {
        assert!(width.is_none());
    }
}

async fn frame(peer: &mut TcpStream, tag: u8) -> Vec<u8> {
    assert_eq!(peer.read_u8().await.unwrap(), tag);
    let len = peer.read_u32().await.unwrap();
    assert!((4..4096).contains(&len));
    let mut body = vec![0; len as usize - 4];
    peer.read_exact(&mut body).await.unwrap();
    body
}

async fn send(peer: &mut TcpStream, tag: u8, body: &[u8]) {
    let mut message = vec![tag];
    message.extend_from_slice(&(4 + body.len() as u32).to_be_bytes());
    message.extend_from_slice(body);
    peer.write_all(&message).await.unwrap();
}

async fn describe(peer: &mut TcpStream) {
    let mut body = b"\0\x01label\0".to_vec();
    body.extend_from_slice(&[0; 6]);
    body.extend_from_slice(&25u32.to_be_bytes());
    body.extend_from_slice(&[255; 6]);
    body.extend_from_slice(&[0; 2]);
    send(peer, b'T', &body).await;
}

async fn data(peer: &mut TcpStream, value: &str) {
    let mut body = vec![0, 1];
    body.extend_from_slice(&(value.len() as u32).to_be_bytes());
    body.extend_from_slice(value.as_bytes());
    send(peer, b'D', &body).await;
}

async fn fence_response(peer: &mut TcpStream) {
    frame(peer, b'S').await;
    ready(peer).await;
}

async fn ready(peer: &mut TcpStream) {
    send(peer, b'Z', b"I").await;
}

#[tokio::test]
async fn filtered_statement_bind_script_partial_failure_and_sync() {
    install_filter();
    timeout(DEADLINE, protocol_exchange()).await.unwrap();
}

async fn protocol_exchange() {
    let manager = SessionManager::default();
    let id = manager.create_session(ProfileId::new()).unwrap();
    let mut peer = open(&manager, id, &listener().await).await;
    let backend = async {
        let parse = frame(&mut peer, b'P').await;
        assert!(parse.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
        frame(&mut peer, b'D').await;
        frame(&mut peer, b'S').await;
        send(&mut peer, b'1', &[]).await;
        send(&mut peer, b't', &[0, 1, 0, 0, 0, 25]).await;
        describe(&mut peer).await;
        ready(&mut peer).await;
        fence_response(&mut peer).await;
        let bind = frame(&mut peer, b'B').await;
        assert!(bind.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
        frame(&mut peer, b'E').await;
        frame(&mut peer, b'S').await;
        send(&mut peer, b'2', &[]).await;
        data(&mut peer, SECRET).await;
        send(&mut peer, b'C', b"SELECT 1\0").await;
        ready(&mut peer).await;
        frame(&mut peer, b'C').await;
        frame(&mut peer, b'S').await;
        send(&mut peer, b'3', &[]).await;
        ready(&mut peer).await;
        frame(&mut peer, b'S').await;
        ready(&mut peer).await;
        assert_eq!(
            frame(&mut peer, b'Q').await,
            format!("SELECT '{SECRET}'; SELECT 1/0\0").as_bytes()
        );
        describe(&mut peer).await;
        data(&mut peer, SECRET).await;
        send(&mut peer, b'C', b"SELECT 1\0").await;
        send(
            &mut peer,
            b'E',
            format!("SERROR\0C22012\0M{SECRET}\0\0").as_bytes(),
        )
        .await;
        ready(&mut peer).await;
        frame(&mut peer, b'S').await;
        ready(&mut peer).await;
    };
    let run = async {
        let (first, events) = collect(
            &manager,
            request(
                id,
                statement(
                    &format!("SELECT $1::text /*{SECRET}*/"),
                    vec![Value::Text(SECRET.into())],
                ),
            ),
        )
        .await;
        assert!(
            matches!(events.as_slice(),[Event::Started,Event::Described{..},Event::Batch{rows,..},
                Event::CommandComplete{..},Event::Terminal(Outcome::Succeeded)]
                if rows.rows()[0][0] == Value::Text(SECRET.into()))
        );
        let (second, events) = collect(
            &manager,
            request(id, Sql::Script(format!("SELECT '{SECRET}'; SELECT 1/0"))),
        )
        .await;
        assert_ne!(first, second);
        assert!(
            matches!(events.as_slice(),[Event::Started,Event::Described{..},Event::Batch{..},
                Event::CommandComplete{..},Event::Terminal(Outcome::Failed(ExecutionError::ServerRejected(Some(state))))]
                if state.code()=="22012")
        );
    };
    tokio::join!(run, backend);
    manager.shutdown().await.unwrap();
}

#[tokio::test]
async fn exclusive_until_ready_independent_sessions_and_abandoned_future() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let profile = ProfileId::new();
        let a = manager.create_session(profile).unwrap();
        let b = manager.create_session(profile).unwrap();
        let mut first = open(&manager, a, &listener().await).await;
        let mut second = open(&manager, b, &listener().await).await;
        let run = |id| manager.execute(request(id, Sql::Script("SELECT 1".into())));
        let mut pending = run(a).unwrap();
        frame(&mut first, b'Q').await;
        send(&mut first, b'C', b"SELECT 1\0").await;
        assert!(matches!(pending.recv().await.unwrap().kind, Event::Started));
        assert!(matches!(
            pending.recv().await.unwrap().kind,
            Event::CommandComplete { .. }
        ));
        assert_eq!(run(a).err(), Some(ExecutionError::Busy));
        let backend = async {
            frame(&mut second, b'Q').await;
            send(&mut second, b'C', b"SELECT 1\0").await;
            ready(&mut second).await;
            fence_response(&mut second).await;
        };
        tokio::join!(script_ok(&manager, b, "SELECT 1"), backend);
        drop(pending);
        wait_state(&manager, a, SessionState::Closing).await;
        assert_eq!(run(a).err(), Some(ExecutionError::SessionUnavailable));
        ready(&mut first).await;
        manager.close(a).await.unwrap();
        assert_eq!(manager.state(b), SessionState::Connected);
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn script_budgets_reset_and_disconnect_never_replays() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let mut peer = open(&manager, id, &listener().await).await;
        let mut input = request(
            id,
            Sql::Script("SELECT 'a'; SELECT 'abcd'; SELECT 3".into()),
        );
        input.options = ExecutionOptions::new(DEADLINE, 1, 3, 1).unwrap();
        let backend = async move {
            frame(&mut peer, b'Q').await;
            for fields in [&["a", "b"][..], &["abcd"], &["3"]] {
                describe(&mut peer).await;
                for field in fields {
                    data(&mut peer, field).await;
                }
                send(&mut peer, b'C', b"SELECT 1\0").await;
            }
            // Lose the response boundary after partial output.
            peer.shutdown().await.unwrap();
            let mut tail = vec![];
            peer.read_to_end(&mut tail).await.unwrap();
            assert!(tail.is_empty());
        };
        let ((_, events), ()) = tokio::join!(collect(&manager, input), backend);
        assert!(matches!(
            events.as_slice(),
            [
                Event::Started,
                Event::Described { .. },
                Event::Batch { .. },
                Event::Truncated {
                    command: CommandIndex(0),
                    reason: Truncation::RowBudget
                },
                Event::CommandComplete { .. },
                Event::Described { .. },
                Event::Truncated {
                    command: CommandIndex(1),
                    reason: Truncation::ByteBudget
                },
                Event::CommandComplete { .. },
                Event::Described { .. },
                Event::Batch {
                    command: CommandIndex(2),
                    ..
                },
                Event::CommandComplete { .. },
                Event::Terminal(Outcome::Unknown(UnknownReason::TransportLost))
            ]
        ));
        assert_ne!(manager.state(id), SessionState::Connected);
    })
    .await
    .unwrap();
}

async fn success(manager: &SessionManager, id: SessionId, sql: Sql) -> Vec<Event> {
    let (_, events) = collect(manager, request(id, sql)).await;
    assert!(
        matches!(events.last(), Some(Event::Terminal(Outcome::Succeeded))),
        "{events:?}"
    );
    events
}

async fn script_ok(manager: &SessionManager, id: SessionId, sql: &str) -> Vec<Event> {
    success(manager, id, Sql::Script(sql.into())).await
}

async fn rejected(manager: &SessionManager, id: SessionId, sql: Sql, expected: &str) {
    let (_, events) = collect(manager, request(id, sql)).await;
    assert!(
        matches!(events.last(), Some(Event::Terminal(Outcome::Failed(
        ExecutionError::ServerRejected(Some(code))))) if code.code() == expected),
        "{events:?}"
    );
}

async fn count(manager: &SessionManager, id: SessionId, n: i64) {
    let events = success(
        manager,
        id,
        statement("SELECT count(*) FROM public.oxidex_execution", vec![]),
    )
    .await;
    assert!(
        matches!(events.as_slice(),[Event::Started,Event::Described{..},Event::Batch{rows,..},
        Event::CommandComplete{..},Event::Terminal(_)] if rows.rows()[0] == [Value::BigInt(n)])
    );
}

async fn real_values(manager: &SessionManager, id: SessionId) {
    let sql = r#"SELECT $1::bigint, $2::numeric, $3::boolean, $4::int2, $5::float4, $6::float8,
        $7::uuid, $8::bytea, $9::json, $10::jsonb, $11::date, $12::timestamp, $13::timestamptz,
        $14::int4[], $15::text, $16::text, '127.0.0.1'::inet, 'NaN'::numeric,
        'Infinity'::numeric, '-Infinity'::numeric, 'NaN'::float8, '-infinity'::date,
        '[-1:0][3:4]={{1,NULL},{-2,0}}'::int4[], 0.00001200::numeric"#;
    let values = || {
        vec![
            Value::BigInt(i64::MAX),
            Value::Numeric("12345678901234567890.000012300".into()),
            Value::Bool(true),
            Value::Int16(-12),
            Value::Float32Bits(f32::NEG_INFINITY.to_bits()),
            Value::Float64Bits((-0.0f64).to_bits()),
            Value::Uuid([0xab; 16]),
            Value::Bytea(vec![0, 255, 1]),
            Value::Json(r#"{"n":9007199254740993}"#.into()),
            Value::Jsonb(r#"{"n": 9007199254740993}"#.into()),
            Value::Date(Temporal::Finite(-1)),
            Value::Timestamp(Temporal::Finite(123456)),
            Value::TimestampTz(Temporal::PositiveInfinity),
            Value::Array(
                ArrayValue::new(
                    vec![
                        ArrayDimension {
                            length: 2,
                            lower_bound: -1,
                        },
                        ArrayDimension {
                            length: 2,
                            lower_bound: 3,
                        },
                    ],
                    vec![
                        Value::Int32(1),
                        Value::Null,
                        Value::Int32(-2),
                        Value::Int32(0),
                    ],
                )
                .unwrap(),
            ),
            Value::Text(format!("{SECRET}'; SELECT '雪")),
            Value::Null,
        ]
    };
    let events = success(manager, id, statement(sql, values())).await;
    let [
        Event::Started,
        Event::Described {
            columns: ResultColumns::Statement(cols),
            ..
        },
        Event::Batch { rows, .. },
        Event::CommandComplete { .. },
        Event::Terminal(_),
    ] = events.as_slice()
    else {
        panic!("missing result")
    };
    assert_eq!(cols[0].data_type.oid, 20);
    assert_eq!(cols[16].data_type.name.0, b"inet");
    let row = &rows.rows()[0];
    let mut expected = values();
    expected[14] = Value::UnverifiedText {
        format: TextFormat::Text,
        bytes: format!("{SECRET}'; SELECT '雪").into_bytes(),
    };
    assert_eq!(&row[..16], expected);
    assert!(matches!(&row[16..], [
        Value::Undecodable(DecodeIssue::UnsupportedType), Value::Numeric(nan),
        Value::Numeric(pos), Value::Numeric(neg), Value::Float64Bits(bits),
        Value::Date(Temporal::NegativeInfinity), array, Value::Numeric(decimal)
    ] if nan=="NaN" && pos=="Infinity" && neg=="-Infinity" && f64::from_bits(*bits).is_nan()
        && *array == row[13] && decimal=="0.00001200"));
    for params in [vec![], vec![Value::Text(SECRET.into())]] {
        let (_, events) =
            collect(manager, request(id, statement("SELECT $1::bigint", params))).await;
        assert!(matches!(
            events.last(),
            Some(Event::Terminal(Outcome::Failed(
                ExecutionError::InvalidParameters
            )))
        ));
    }
    rejected(
        manager,
        id,
        statement("SELECT $1::jsonb", vec![Value::Jsonb("{".into())]),
        "22P02",
    )
    .await;
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_execution() {
    install_filter();
    let config = fixture_config();
    timeout(Duration::from_secs(60), exercise_postgres(config))
        .await
        .expect("execution fixture timed out");
}

async fn exercise_postgres(config: impl Fn() -> PostgresConfig) {
    let manager = SessionManager::default();
    let profile = ProfileId::new();
    let a = manager.create_session(profile).unwrap();
    let b = manager.create_session(profile).unwrap();
    manager.connect(a, config()).await.unwrap();
    manager.connect(b, config()).await.unwrap();
    real_values(&manager, a).await;
    success(
        &manager,
        a,
        statement(
            "CREATE TABLE public.oxidex_execution (id int PRIMARY KEY)",
            vec![],
        ),
    )
    .await;
    let insert = "INSERT INTO public.oxidex_execution VALUES ($1)";
    let events = success(&manager, a, statement(insert, vec![Value::Int32(1)])).await;
    assert!(matches!(
        events.as_slice(),
        [
            Event::Started,
            Event::CommandComplete {
                completion: CommandCompletion {
                    driver_count: Some(1)
                },
                ..
            },
            Event::Terminal(_)
        ]
    ));
    count(&manager, b, 1).await;
    script_ok(
        &manager,
        a,
        "BEGIN; INSERT INTO public.oxidex_execution VALUES (2)",
    )
    .await;
    count(&manager, b, 1).await;
    success(&manager, a, statement("COMMIT", vec![])).await;
    count(&manager, b, 2).await;
    script_ok(
        &manager,
        a,
        "BEGIN; INSERT INTO public.oxidex_execution VALUES (3); ROLLBACK",
    )
    .await;
    count(&manager, b, 2).await;
    let events = script_ok(&manager,a,
            "CREATE FUNCTION pg_temp.test_semicolon() RETURNS text LANGUAGE sql AS $$ SELECT 'a;b'::text; $$;
             SELECT pg_temp.test_semicolon(), NULL::text; SELECT 1 WHERE false").await;
    assert!(
        matches!(events.as_slice(),[Event::Started,Event::CommandComplete{command:CommandIndex(0),..},
            Event::Described{command:CommandIndex(1),..},Event::Batch{rows,..},Event::CommandComplete{..},
            Event::Described{command:CommandIndex(2),..},Event::CommandComplete{..},Event::Terminal(_)]
            if rows.rows()[0]==[Value::ScriptField("a;b".into()),Value::Null])
    );
    let empty = success(
        &manager,
        a,
        statement("SELECT id FROM public.oxidex_execution WHERE false", vec![]),
    )
    .await;
    assert!(
        matches!(empty.as_slice(),[Event::Started,Event::Described{columns:ResultColumns::Statement(cols),..},
            Event::CommandComplete{..},Event::Terminal(_)] if cols[0].table_oid.is_some() && cols[0].column_id==Some(1))
    );
    rejected(
        &manager,
        a,
        statement(
            "INSERT INTO public.oxidex_execution VALUES (4); SELECT 1",
            vec![],
        ),
        "42601",
    )
    .await;
    count(&manager, b, 2).await;
    script_ok(
        &manager,
        a,
        "BEGIN; CREATE ROLE oxidex_exec_reader NOLOGIN; SET LOCAL ROLE oxidex_exec_reader",
    )
    .await;
    rejected(
        &manager,
        a,
        statement(insert, vec![Value::Int32(4)]),
        "42501",
    )
    .await;
    script_ok(&manager, a, "ROLLBACK").await;
    let (_, partial) = collect(
        &manager,
        request(a, Sql::Script("SELECT 1; SELECT 1/0".into())),
    )
    .await;
    assert!(
        matches!(partial.as_slice(),[Event::Started,Event::Described{..},Event::Batch{..},Event::CommandComplete{..},
            Event::Terminal(Outcome::Failed(ExecutionError::ServerRejected(Some(state))))] if state.code()=="22012")
    );
    // Hold the first session at a server lock while the second makes progress.
    script_ok(
        &manager,
        b,
        "BEGIN; LOCK TABLE public.oxidex_execution IN ACCESS EXCLUSIVE MODE",
    )
    .await;
    let waiting = request(
        a,
        Sql::Script("SELECT * FROM public.oxidex_execution".into()),
    );
    let mut pending = Box::pin(collect(&manager, waiting));
    assert!(pending.as_mut().now_or_never().is_none());
    let another = request(a, Sql::Script("SELECT 1".into()));
    assert_eq!(manager.execute(another).err(), Some(ExecutionError::Busy));
    count(&manager, b, 2).await;
    script_ok(&manager, b, "ROLLBACK").await;
    let (_, completed) = pending.await;
    assert!(matches!(
        completed.last(),
        Some(Event::Terminal(Outcome::Succeeded))
    ));
    let abandon = request(a, Sql::Script("SELECT generate_series(1,1000)".into()));
    let mut stream = manager.execute(abandon).unwrap();
    while !matches!(stream.recv().await.unwrap().kind, Event::Batch { .. }) {}
    drop(stream);
    wait_state(&manager, a, SessionState::Closed).await;
    manager.close(a).await.unwrap();
    count(&manager, b, 2).await;
    manager.shutdown().await.unwrap();
}

#[tokio::test]
async fn stopping_at_first_row_retires_the_connection_and_keeps_capacity_until_cleanup() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::with_limits(1, 1).unwrap();
        let profile = ProfileId::new();
        let id = manager.create_session(profile).unwrap();
        let next = manager.create_session(profile).unwrap();
        let mut peer = open(&manager, id, &listener().await).await;
        let mut input = request(id, Sql::Script("SELECT 1".into()));
        input.options = ExecutionOptions::new(DEADLINE, 1, 100, 1).unwrap();
        let mut stream = manager.execute(input).unwrap();
        frame(&mut peer, b'Q').await;
        describe(&mut peer).await;
        data(&mut peer, "1").await;
        while !matches!(stream.recv().await.unwrap().kind, Event::Batch { .. }) {}
        drop(stream);
        wait_state(&manager, id, SessionState::Closing).await;
        assert!(matches!(
            manager.reserve(next),
            Err(SessionError::ProfileLimit)
        ));
        assert_eq!(
            manager
                .execute(request(id, Sql::Script("SELECT 2".into())))
                .err(),
            Some(ExecutionError::SessionUnavailable)
        );
        send(&mut peer, b'C', b"SELECT 1\0").await;
        ready(&mut peer).await;
        manager.close(id).await.unwrap();
        released(peer, true).await;
        drop(manager.reserve(next).unwrap());
    })
    .await
    .unwrap();
}

mod audit;
mod benchmark;
mod cancellation;
mod safeguards;
mod streaming;
