use super::*;

async fn setup() -> (SessionManager, SessionId, TcpStream) {
    install_filter();
    let manager = SessionManager::default();
    let id = manager.create_session(ProfileId::new()).unwrap();
    let peer = open(&manager, id, &listener().await).await;
    (manager, id, peer)
}

async fn command(peer: &mut TcpStream, rows: usize) {
    send(peer, b'C', format!("SELECT {rows}\0").as_bytes()).await;
}

async fn finish(peer: &mut TcpStream) {
    ready(peer).await;
    fence_response(peer).await;
}

async fn drain(mut stream: ExecutionStream) -> Vec<Event> {
    let mut events = Vec::new();
    while let Some(event) = stream.recv().await {
        events.push(event.kind);
    }
    validate_events(&events, ExecutionOptions::default());
    assert!(stream.recv().await.is_none());
    events
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn early_terminal_allows_immediate_reuse_and_preserves_ordered_terminal() {
    timeout(DEADLINE, async {
        let (manager, id, mut peer) = setup().await;
        let server = async {
            for _ in 0..128 {
                frame(&mut peer, b'Q').await;
                command(&mut peer, 0).await;
                finish(&mut peer).await;
            }
        };
        let consumer = async {
            let run = || {
                manager
                    .execute(request(id, Sql::Script("select".into())))
                    .unwrap()
            };
            let mut stream = run();
            for index in 0..128 {
                let (early, report) = loop {
                    if let Some(terminal) = stream.try_terminal() {
                        break terminal;
                    }
                    tokio::task::yield_now().await;
                };
                assert_eq!(report.session, SessionDisposition::Reusable);
                let next = (index < 127).then(run);
                assert!(matches!(stream.recv().await.unwrap().kind, Event::Started));
                assert!(matches!(
                    stream.recv().await.unwrap().kind,
                    Event::CommandComplete { .. }
                ));
                let ordered = stream.recv().await.unwrap();
                assert_eq!(early.query_id, ordered.query_id);
                assert!(matches!(early.kind, Event::Terminal(Outcome::Succeeded)));
                assert!(matches!(ordered.kind, Event::Terminal(Outcome::Succeeded)));
                assert_eq!(stream.try_terminal().unwrap().1, report);
                assert!(stream.recv().await.is_none());
                if let Some(next) = next {
                    stream = next;
                }
            }
        };
        tokio::join!(server, consumer);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordered_terminal_remains_observable_and_allows_immediate_reuse() {
    timeout(DEADLINE, async {
        let (manager, id, mut peer) = setup().await;
        let server = async {
            for _ in 0..2 {
                frame(&mut peer, b'Q').await;
                command(&mut peer, 0).await;
                finish(&mut peer).await;
            }
        };
        let consumer = async {
            for _ in 0..2 {
                let mut stream = manager
                    .execute(request(id, Sql::Script("select".into())))
                    .unwrap();
                while let Some(event) = stream.recv().await {
                    if matches!(event.kind, Event::Terminal(Outcome::Succeeded)) {
                        let (terminal, report) = stream.try_terminal().unwrap();
                        assert_eq!(terminal.query_id, event.query_id);
                        assert_eq!(report.session, SessionDisposition::Reusable);
                        break;
                    }
                }
                assert!(stream.report().is_some());
                assert!(stream.recv().await.is_none());
            }
        };
        tokio::join!(server, consumer);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn paused_and_slow_consumer_preserves_order_and_result_boundaries() {
    timeout(Duration::from_secs(15), async {
        let (manager, id, mut peer) = setup().await;
        let stream = manager
            .execute(request(id, Sql::Script("series".into())))
            .unwrap();
        let counts = [999, 1000, 1001, 1000, 1000, 0];
        let retained = [999, 1000, 1000, 1000, 97, 0];
        let server = async {
            frame(&mut peer, b'Q').await;
            for n in counts {
                describe(&mut peer).await;
                for index in 0..n {
                    data(&mut peer, &index.to_string()).await;
                }
                command(&mut peer, n).await;
            }
            finish(&mut peer).await;
        };
        let consumer = async {
            sleep(Duration::from_millis(40)).await;
            assert_eq!(
                manager
                    .execute(request(id, Sql::Script("busy".into())))
                    .err(),
                Some(ExecutionError::Busy)
            );
            let mut stream = stream;
            let mut index = 0;
            let mut row = 0;
            let mut described = false;
            let mut truncated = None;
            while let Some(event) = stream.recv().await {
                match event.kind {
                    Event::Started => assert_eq!(index, 0),
                    Event::Described { command, .. } => {
                        assert_eq!(command.0 as usize, index);
                        assert!(!described);
                        described = true;
                    }
                    Event::Batch { command, rows } => {
                        assert!(described && truncated.is_none());
                        assert_eq!(command.0 as usize, index);
                        assert_eq!(rows.rows().len(), (retained[index] - row).min(100));
                        for values in rows.rows() {
                            assert_eq!(values[0], Value::ScriptField(row.to_string()));
                            row += 1;
                        }
                        sleep(Duration::from_millis(1)).await;
                    }
                    Event::Truncated { command, reason } => {
                        assert_eq!(command.0 as usize, index);
                        assert!(truncated.replace(reason).is_none());
                    }
                    Event::CommandComplete {
                        command,
                        completion,
                    } => {
                        assert!(described);
                        assert_eq!(command.0 as usize, index);
                        assert_eq!(completion.driver_count, Some(counts[index] as u64));
                        assert_eq!(row, retained[index]);
                        assert_eq!(
                            truncated.take(),
                            match index {
                                2 => Some(Truncation::RowBudget),
                                4 => Some(Truncation::ExecutionBudget),
                                _ => None,
                            }
                        );
                        index += 1;
                        row = 0;
                        described = false;
                    }
                    Event::Terminal(Outcome::Succeeded) => {
                        assert_eq!(index, counts.len());
                        return;
                    }
                    _ => panic!("unexpected event"),
                }
            }
            panic!("missing terminal")
        };
        tokio::join!(server, consumer);
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn exact_sixteen_mib_and_one_extra_byte() {
    timeout(Duration::from_secs(20), payload_cases())
        .await
        .unwrap();
}

async fn payload_cases() {
    let (manager, id, mut peer) = setup().await;
    for extra in [false, true] {
        let start = std::time::Instant::now();
        let mut stream = manager
            .execute(request(id, Sql::Script("payload".into())))
            .unwrap();
        let server = async {
            frame(&mut peer, b'Q').await;
            describe(&mut peer).await;
            let field = "x".repeat(65536);
            for _ in 0..256 {
                data(&mut peer, &field).await;
            }
            if extra {
                data(&mut peer, "x").await;
            }
            command(&mut peer, 256 + usize::from(extra)).await;
            finish(&mut peer).await;
        };
        let consumer = async {
            let mut bytes = 0;
            let mut batches = 0;
            let mut truncated = false;
            let mut complete = false;
            let mut first = None;
            while let Some(event) = stream.recv().await {
                match event.kind {
                    Event::Started | Event::Described { .. } => (),
                    Event::Batch { rows, .. } => {
                        assert!(!truncated);
                        first.get_or_insert_with(|| start.elapsed());
                        batches += 1;
                        let mut cost = 0;
                        for row in rows.rows() {
                            let Value::ScriptField(s) = &row[0] else {
                                panic!("wrong field")
                            };
                            assert_eq!(s.len(), 65536);
                            cost += s.len() + size_of::<Vec<Value>>() + size_of::<Value>();
                            bytes += s.len();
                        }
                        assert!(cost <= MAX_BATCH_BYTES);
                        sleep(Duration::from_millis(2)).await;
                    }
                    Event::Truncated {
                        reason: Truncation::ByteBudget,
                        ..
                    } => {
                        assert!(!truncated);
                        truncated = true;
                    }
                    Event::CommandComplete { .. } => complete = true,
                    Event::Terminal(Outcome::Succeeded) => {
                        assert!(complete);
                        assert_eq!(bytes, 16 * 1024 * 1024);
                        assert_eq!(batches, 9);
                        assert_eq!(truncated, extra);
                        println!(
                            "extra={extra} first={:?} elapsed={:?} batches={batches} bytes={bytes}",
                            first.unwrap(),
                            start.elapsed()
                        );
                        return;
                    }
                    _ => panic!("unexpected event"),
                }
            }
            panic!("missing terminal")
        };
        tokio::join!(server, consumer);
    }
    manager.shutdown().await.unwrap();
}

#[tokio::test]
async fn command_cap_drains_suffix_and_observes_late_error() {
    timeout(DEADLINE, late_error()).await.unwrap();
}

async fn late_error() {
    let (manager, id, mut peer) = setup().await;
    let server = async {
        frame(&mut peer, b'Q').await;
        for _ in 0..129 {
            command(&mut peer, 0).await;
        }
        send(&mut peer, b'E', b"SERROR\0C22012\0Mprivate-test-marker\0\0").await;
        finish(&mut peer).await;
    };
    let ((_, events), ()) = tokio::join!(
        collect(&manager, request(id, Sql::Script("many".into()))),
        server
    );
    assert_eq!(events.len(), 131);
    assert!(
        matches!(&events[128..],[Event::CommandComplete{command:CommandIndex(127),..},
            Event::OutputOmitted{from:CommandIndex(128),reason:Omission::CommandLimit},
            Event::Terminal(Outcome::Failed(ExecutionError::ServerRejected(Some(code))))] if code.code()=="22012")
    );
    manager.shutdown().await.unwrap();
}

#[tokio::test]
async fn network_loss_flushes_partial_batch_without_completion() {
    timeout(DEADLINE, async {
        let (manager, id, mut peer) = setup().await;
        let server = async move {
            frame(&mut peer, b'Q').await;
            describe(&mut peer).await;
            for _ in 0..107 {
                data(&mut peer, "x").await;
            }
            peer.shutdown().await.unwrap();
        };
        let ((_, events), ()) = tokio::join!(
            collect(&manager, request(id, Sql::Script("partial".into()))),
            server
        );
        assert!(
            matches!(events.as_slice(),[Event::Started,Event::Described{..},
            Event::Batch{rows:a,..},Event::Batch{rows:b,..},
            Event::Terminal(Outcome::Unknown(UnknownReason::TransportLost))]
            if a.rows().len()==100 && b.rows().len()==7)
        );
        assert_ne!(manager.state(id), SessionState::Connected);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shutdown_wakes_a_producer_with_a_paused_receiver() {
    timeout(DEADLINE, async {
        let (manager, id, mut peer) = setup().await;
        let stream = manager
            .execute(request(id, Sql::Script("paused".into())))
            .unwrap();
        frame(&mut peer, b'Q').await;
        describe(&mut peer).await;
        for _ in 0..101 {
            data(&mut peer, "x").await;
        }
        command(&mut peer, 101).await;
        ready(&mut peer).await;
        sleep(Duration::from_millis(20)).await;
        manager.shutdown().await.unwrap();
        assert_eq!(manager.state(id), SessionState::Closed);
        let events = drain(stream).await;
        assert!(matches!(
            events.last(),
            Some(Event::Terminal(Outcome::Unknown(
                UnknownReason::SessionClosing
            )))
        ));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stalled_consumer_gets_explicit_omission_and_terminal_without_blocking_cleanup() {
    timeout(Duration::from_secs(10), async {
        let (manager, id, mut peer) = setup().await;
        let stream = manager
            .execute(request(id, Sql::Script("stalled".into())))
            .unwrap();
        frame(&mut peer, b'Q').await;
        describe(&mut peer).await;
        data(&mut peer, "x").await;
        command(&mut peer, 1).await;
        // No recv while the channel is full. The producer must still reach Sync.
        finish(&mut peer).await;
        while operation(&manager, id).is_err() {
            yield_now().await;
        }
        let events = drain(stream).await;
        assert!(matches!(
            events.as_slice(),
            [
                Event::Started,
                Event::Described { .. },
                Event::OutputOmitted {
                    from: CommandIndex(0),
                    reason: Omission::ConsumerStalled
                },
                Event::Terminal(Outcome::Succeeded)
            ]
        ));
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_text_is_preserved_before_late_encoding_status_and_connection_retired() {
    timeout(DEADLINE, encoding_status()).await.unwrap();
}

async fn encoding_status() {
    let (manager, id, mut peer) = setup().await;
    let server = async {
        frame(&mut peer, b'Q').await;
        send(&mut peer, b'C', b"SET\0").await;
        describe(&mut peer).await;
        // C3 A9 also denotes two LATIN1 characters. UTF-8 validity cannot prove intent.
        data(&mut peer, "é").await;
        command(&mut peer, 1).await;
        send(&mut peer, b'S', b"client_encoding\0LATIN1\0").await;
        finish(&mut peer).await;
    };
    let ((_, events), ()) = tokio::join!(
        collect(
            &manager,
            request(id, Sql::Script("SET NAMES 'LATIN1'; SELECT 1".into()))
        ),
        server
    );
    assert!(
        matches!(&events[3],Event::Batch{rows,..} if rows.rows()[0][0]==Value::UnverifiedText{format:TextFormat::Script,bytes:vec![0xc3,0xa9]})
    );
    assert!(matches!(
        &events[5..],
        [Event::EncodingChanged, Event::Terminal(Outcome::Succeeded)]
    ));
    assert_eq!(
        manager
            .execute(request(id, Sql::Script("next".into())))
            .err(),
        Some(ExecutionError::SessionUnavailable)
    );
    manager.close(id).await.unwrap();
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_streaming() {
    install_filter();
    let config = fixture_config();
    timeout(Duration::from_secs(90), exercise_streaming(config))
        .await
        .expect("streaming fixture timed out");
}

async fn exercise_streaming(config: impl Fn() -> PostgresConfig) {
    let manager = SessionManager::default();
    let profile = ProfileId::new();
    let writer = manager.create_session(profile).unwrap();
    let reader = manager.create_session(profile).unwrap();
    manager.connect(writer, config()).await.unwrap();
    manager.connect(reader, config()).await.unwrap();
    script_ok(
        &manager,
        writer,
        "CREATE TABLE public.oxidex_stream (id integer)",
    )
    .await;
    let sql = "INSERT INTO public.oxidex_stream SELECT generate_series(1,1001) RETURNING id";
    let mut stream = manager
        .execute(request(writer, statement(sql, vec![])))
        .unwrap();
    let mut seen = 0;
    let mut truncated = false;
    let mut complete = false;
    let mut terminal = false;
    while let Some(event) = stream.recv().await {
        match event.kind {
            Event::Started | Event::Described { .. } => (),
            Event::Batch { rows, .. } => {
                assert!(!truncated);
                assert_eq!(rows.rows().len(), 100);
                for row in rows.rows() {
                    seen += 1;
                    assert_eq!(row[0], Value::Int32(seen));
                }
                if seen == 100 {
                    sleep(Duration::from_millis(100)).await;
                    assert_eq!(
                        manager
                            .execute(request(writer, Sql::Script("SELECT 1".into())))
                            .err(),
                        Some(ExecutionError::Busy)
                    );
                    script_ok(&manager, reader, "SELECT 1").await;
                }
            }
            Event::Truncated {
                reason: Truncation::RowBudget,
                ..
            } => {
                assert!(!truncated);
                truncated = true;
            }
            Event::CommandComplete { completion, .. } => {
                assert_eq!(completion.driver_count, Some(1001));
                complete = true;
            }
            Event::Terminal(Outcome::Succeeded) => terminal = true,
            _ => panic!("unexpected returning event"),
        }
    }
    assert!(seen == 1000 && truncated && complete && terminal);
    let count = success(
        &manager,
        reader,
        statement(
            "SELECT count(*), count(DISTINCT id) FROM public.oxidex_stream",
            vec![],
        ),
    )
    .await;
    assert!(
        matches!(&count[2],Event::Batch{rows,..} if rows.rows()[0]==[Value::BigInt(1001),Value::BigInt(1001)])
    );
    let huge = success(
        &manager,
        writer,
        statement("SELECT repeat('x', 2097153)", vec![]),
    )
    .await;
    assert!(matches!(
        &huge[2],
        Event::Truncated {
            reason: Truncation::BatchBytes,
            ..
        }
    ));
    let script = "SELECT 1;".repeat(128) + "INSERT INTO public.oxidex_stream VALUES (1002)";
    let events = script_ok(&manager, writer, &script).await;
    assert!(matches!(
        &events[events.len() - 2],
        Event::OutputOmitted {
            from: CommandIndex(128),
            reason: Omission::CommandLimit
        }
    ));
    let visible = script_ok(
        &manager,
        reader,
        "SELECT count(*) FROM public.oxidex_stream",
    )
    .await;
    assert!(
        matches!(&visible[2],Event::Batch{rows,..} if rows.rows()[0]==[Value::ScriptField("1002".into())])
    );

    // An intermediate change and reset may produce no ParameterStatus.
    let events = script_ok(
        &manager,
        writer,
        "SET client_encoding TO LATIN1; SELECT chr(195) || chr(169); SET NAMES 'UTF8'",
    )
    .await;
    assert!(
        matches!(&events[3],Event::Batch{rows,..} if rows.rows()[0][0]==Value::UnverifiedText{format:TextFormat::Script,bytes:vec![195,169]})
    );
    let events = script_ok(
        &manager,
        reader,
        "SET NAMES 'LATIN1'; SELECT chr(195) || chr(169)",
    )
    .await;
    assert!(matches!(&events[events.len() - 2], Event::EncodingChanged));
    assert_ne!(manager.state(reader), SessionState::Connected);
    let other = manager.create_session(profile).unwrap();
    manager.connect(other, config()).await.unwrap();
    let events = success(
        &manager,
        other,
        statement(
            "SELECT set_config('client_encoding','LATIN1',false)",
            vec![],
        ),
    )
    .await;
    assert!(matches!(&events[events.len() - 2], Event::EncodingChanged));
    assert_ne!(manager.state(other), SessionState::Connected);
    manager.shutdown().await.unwrap();
}

#[tokio::test]
async fn startup_requires_positive_utf8_evidence() {
    install_filter();
    for status in [&b""[..], &b"client_encoding\0LATIN1\0"[..]] {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let server = listener().await;
        let backend = async {
            let mut peer = startup(&server).await;
            send(&mut peer, b'R', &[0; 4]).await;
            if !status.is_empty() {
                send(&mut peer, b'S', status).await;
            }
            ready(&mut peer).await;
            peer
        };
        let (result, _peer) = tokio::join!(manager.connect(id, config(&server)), backend);
        assert_eq!(
            result,
            Err(SessionError::Connection(ConnectionError::Connection))
        );
        assert_eq!(manager.state(id), SessionState::Disconnected);
    }
}

#[tokio::test]
async fn temporary_encoding_change_without_status_does_not_certify_utf8() {
    timeout(DEADLINE, async {
        let (manager, id, mut peer) = setup().await;
        let server = async {
            frame(&mut peer, b'Q').await;
            send(&mut peer, b'C', b"SET\0").await;
            describe(&mut peer).await;
            data(&mut peer, "é").await;
            send(&mut peer, b'D', &[0, 1, 0, 0, 0, 1, 0xe9]).await;
            command(&mut peer, 2).await;
            send(&mut peer, b'C', b"SET\0").await;
            finish(&mut peer).await;
        };
        let sql = "SET client_encoding TO LATIN1; SELECT chr(195) || chr(169); SET NAMES 'UTF8'";
        let ((_, events), ()) = tokio::join!(
            collect(&manager, request(id, Sql::Script(sql.into()))),
            server
        );
        let Event::Batch { rows, .. } = &events[3] else {
            panic!("no rows")
        };
        assert_eq!(
            rows.rows()[0][0],
            Value::UnverifiedText {
                format: TextFormat::Script,
                bytes: vec![195, 169]
            }
        );
        assert_eq!(
            rows.rows()[1][0],
            Value::UnverifiedText {
                format: TextFormat::Script,
                bytes: vec![0xe9]
            }
        );
        assert_eq!(manager.state(id), SessionState::Connected);
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}
