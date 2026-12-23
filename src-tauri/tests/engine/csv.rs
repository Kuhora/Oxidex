use super::*;
use oxidex_core::{SessionState, execution::CSV_CHUNK_BYTES};
use protocol::{CsvResult, SessionOp, SessionReply};
use serde_json::json;

#[test]
#[ignore = "requires the disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_csv_transfer() {
    let fixture = PostgresFixture::read();
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    assert_eq!(engine.control(Control::Document(1)), Ok(Reply::Ok));
    let admin = fixture.open(&engine, 1, 1, &fixture.password);
    assert_eq!(
        wait_for_session(&engine, 1, admin),
        SessionReply::State(SessionState::Connected)
    );
    let sql = |text: &str| {
        let (row, terminal, omitted) = execute_sql(
            &engine,
            admin,
            json!({"statement":{"text":text,"parameters":[]}}),
            5000,
        );
        assert_eq!(terminal["outcome"], "succeeded", "{terminal:?}");
        assert!(!omitted);
        row
    };
    sql(
        "CREATE TABLE public.oxidex_csv (id bigint PRIMARY KEY, note text, amount numeric, ready boolean, low smallint, high integer)",
    );
    sql("GRANT SELECT ON public.oxidex_csv TO oxidex_reader");
    sql("ALTER ROLE oxidex_probe SET default_transaction_isolation TO 'repeatable read'");
    sql("ALTER ROLE oxidex_reader SET default_transaction_isolation TO 'serializable'");
    sql(
        "CREATE FUNCTION public.oxidex_csv_check_isolation() RETURNS trigger LANGUAGE plpgsql AS \
         'BEGIN IF current_setting(''transaction_isolation'') <> ''read committed'' THEN \
         RAISE EXCEPTION ''wrong CSV isolation''; END IF; RETURN NEW; END;'",
    );
    sql(
        "CREATE TRIGGER csv_check_isolation BEFORE INSERT ON public.oxidex_csv \
         FOR EACH ROW EXECUTE FUNCTION public.oxidex_csv_check_isolation()",
    );
    sql("ALTER TABLE public.oxidex_csv ENABLE ROW LEVEL SECURITY");
    sql(
        "CREATE POLICY csv_read_committed ON public.oxidex_csv FOR SELECT TO oxidex_reader \
         USING (current_setting('transaction_isolation') = 'read committed')",
    );
    let relation = sql("SELECT 'public.oxidex_csv'::regclass::oid::bigint").unwrap()[0]["bigInt"]
        .as_str()
        .unwrap()
        .parse::<u32>()
        .unwrap();
    let open_catalog = |profile, username, read_only| {
        let config = fixture.config_for(profile, &fixture.password, username, read_only);
        let SessionReply::Opening(session) = fixture_session(
            &engine,
            1,
            SessionOp::OpenCatalog {
                profile,
                config: &config,
            },
        ) else {
            panic!("catalog admission failed");
        };
        assert_eq!(
            wait_for_session(&engine, 1, session),
            SessionReply::State(SessionState::Connected)
        );
        session
    };
    let writer = open_catalog(2, "oxidex_probe", false);
    let reader = open_catalog(3, "oxidex_reader", true);
    let start = |session, import| {
        let op = SessionOp::CsvStart {
            session,
            relation,
            import,
        };
        assert_eq!(
            fixture_session(&engine, 99, op),
            SessionReply::Error(PublicError::Unauthorized)
        );
        fixture_session(&engine, 1, op)
    };
    assert_eq!(
        start(admin, false),
        SessionReply::Error(PublicError::Unauthorized)
    );
    assert_eq!(
        start(reader, true),
        SessionReply::Error(PublicError::Unauthorized)
    );
    let transfer = |session, input: Option<&[u8]>| {
        let SessionReply::Started(query) = start(session, input.is_some()) else {
            panic!("transfer admission failed");
        };
        assert_eq!(
            fixture_session(&engine, 1, SessionOp::Poll { session, query }),
            SessionReply::Error(PublicError::Unauthorized),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        let mut chunks = input.map(|bytes| {
            let size = if bytes.len() > CSV_CHUNK_BYTES {
                CSV_CHUNK_BYTES
            } else {
                53
            };
            bytes.chunks(size).chain([&[][..]]).peekable()
        });
        let mut output = Vec::new();
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "CSV transfer did not finish"
            );
            match fixture_session(&engine, 1, SessionOp::CsvPoll { session, query }) {
                SessionReply::CsvChunk(data) => {
                    assert!((1..=CSV_CHUNK_BYTES).contains(&data.len()));
                    output.extend_from_slice(&data);
                }
                SessionReply::CsvFinished(completion) => return (completion, output),
                SessionReply::Pending => {
                    if let Some(chunks) = chunks.as_mut()
                        && let Some(data) = chunks.peek()
                    {
                        match fixture_session(
                            &engine,
                            1,
                            SessionOp::CsvInput {
                                session,
                                query,
                                data,
                            },
                        ) {
                            SessionReply::CsvAccepted => {
                                chunks.next();
                            }
                            SessionReply::Pending => {}
                            other => panic!("unexpected import reply: {other:?}"),
                        }
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                other => panic!("unexpected transfer reply: {other:?}"),
            }
        }
    };
    let header = "id,note,amount,ready,low,high\n";
    let good = format!(
        "{header}9223372036854775807,\\N,123456789012345678901234567890.00100,true,-32768,2147483647\n\
         2,\"\",NaN,f,32767,-2147483648\n3,\"\\N\",-Infinity,t,0,0\n4,\"héllo,\"\"世界\"\"\r\nnext\",1.00,true,0,0\n"
    );
    assert_eq!(
        transfer(writer, Some(good.as_bytes())).0.result,
        CsvResult::Complete
    );
    let bad = format!("{header}5,\"two\nlines\",1,t,0,0\n6,note,1,t,32768,0\n");
    assert_eq!(
        transfer(writer, Some(bad.as_bytes())).0.result,
        CsvResult::Input {
            record: 3,
            line: 4,
            column: 5
        },
    );
    assert_eq!(
        sql("SELECT count(*)::integer FROM public.oxidex_csv").unwrap()[0]["int32"],
        4
    );

    sql("INSERT INTO public.oxidex_csv VALUES (7, repeat('x', 90000), 0, true, 0, 0)");
    let (completion, exported) = transfer(reader, None);
    assert_eq!(completion.result, CsvResult::Complete);
    assert!(!completion.retired);
    assert!(exported.len() > CSV_CHUNK_BYTES);
    let text = std::str::from_utf8(&exported).unwrap();
    assert!(text.starts_with("\"id\",\"note\",\"amount\",\"ready\",\"low\",\"high\"\n"));
    assert!(text.contains("\"9223372036854775807\",\\N,\"123456789012345678901234567890.00100\""));
    assert!(text.contains("\"2\",\"\",\"NaN\""));
    assert!(text.contains("\"3\",\"\\N\",\"-Infinity\""));
    assert!(text.contains("\"héllo,\"\"世界\"\"\r\nnext\""));

    sql("TRUNCATE public.oxidex_csv");
    assert_eq!(
        transfer(writer, Some(&exported)).0.result,
        CsvResult::Complete
    );
    assert_eq!(
        sql("SELECT count(*)::integer FROM public.oxidex_csv").unwrap()[0]["int32"],
        5
    );
    assert_eq!(
        sql("SELECT (length(note) = 90000) FROM public.oxidex_csv WHERE id = 7").unwrap()[0]["bool"],
        true
    );

    sql(
        "CREATE FUNCTION public.oxidex_csv_disconnect() RETURNS trigger LANGUAGE plpgsql AS \
         'BEGIN PERFORM pg_terminate_backend(pg_backend_pid()); RETURN NEW; END;'",
    );
    sql(
        "CREATE CONSTRAINT TRIGGER csv_disconnect AFTER INSERT ON public.oxidex_csv \
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.id = 9) \
         EXECUTE FUNCTION public.oxidex_csv_disconnect()",
    );
    let interrupted = format!("{header}9,commit,1,t,0,0\n");
    let (completion, _) = transfer(writer, Some(interrupted.as_bytes()));
    assert_eq!(completion.result, CsvResult::Unknown);
    assert!(completion.retired);
    assert_eq!(
        wait_for_session(&engine, 1, writer),
        SessionReply::State(SessionState::Closed)
    );
    assert_eq!(
        sql("SELECT count(*)::integer FROM public.oxidex_csv").unwrap()[0]["int32"],
        5
    );
}
