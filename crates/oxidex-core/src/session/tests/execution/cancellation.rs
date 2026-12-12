use super::*;

async fn setup() -> (SessionManager, SessionId, TcpListener, TcpStream) {
    install_filter();
    let manager = SessionManager::default();
    let id = manager.create_session(ProfileId::new()).unwrap();
    let server = listener().await;
    let peer = open(&manager, id, &server).await;
    (manager, id, server, peer)
}

fn start(manager: &SessionManager, id: SessionId) -> ExecutionStream {
    manager
        .execute(request(id, Sql::Script(SECRET.into())))
        .unwrap()
}

fn cancel(manager: &SessionManager, id: SessionId, query: QueryId) {
    assert_eq!(
        manager.cancel(id, query),
        CancelStatus::Requested(CancelOrigin::User)
    );
}

pub(super) async fn packet(server: &TcpListener) {
    let (mut socket, _) = server.accept().await.unwrap();
    let mut packet = Vec::new();
    socket.read_to_end(&mut packet).await.unwrap();
    assert!(packet == b"\0\0\0\x10\x04\xd2\x16\x2epid1key1");
}

pub(super) async fn error(peer: &mut TcpStream, code: &str) {
    send(
        peer,
        b'E',
        format!("SERROR\0C{code}\0M{SECRET}\0\0").as_bytes(),
    )
    .await;
}

async fn complete(peer: &mut TcpStream) {
    send(peer, b'C', b"UPDATE 1\0").await;
    ready(peer).await;
    fence_response(peer).await;
}

async fn end(mut stream: ExecutionStream, expected: Outcome) -> (ExecutionReport, Vec<Event>) {
    let mut events = vec![];
    while let Some(event) = stream.recv().await {
        let log = format!("{event:?}");
        assert!(!log.contains(SECRET) && !log.contains("key1"));
        events.push(event.kind);
        if let Event::Terminal(result) = events.last().unwrap() {
            assert_eq!(*result, expected);
            break;
        }
        assert!(stream.report().is_none());
    }
    assert!(stream.recv().await.is_none());
    let report = *stream.report().unwrap();
    assert!(!format!("{report:?}").contains(SECRET));
    if report.session == SessionDisposition::Reusable {
        assert_ne!(report.transaction, TransactionState::Unknown);
    }
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::CancelRequested(_)))
            .count(),
        usize::from(report.cancellation.is_some())
    );
    (report, events)
}

#[tokio::test]
async fn before_submission_and_stale_or_foreign_ids_never_send() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let other = manager.create_session(ProfileId::new()).unwrap();
        let mut second = open(&manager, other, &server).await;
        let early = start(&manager, id);
        let old = early.query_id();
        cancel(&manager, id, old);
        cancel(&manager, id, old);
        let (report, _) = end(early, Outcome::CancelledBeforeSubmission).await;
        assert_eq!(report.submission, Submission::None);
        assert_eq!(report.session, SessionDisposition::Reusable);
        assert_eq!(report.delivery, CancelDelivery::NotAttempted);

        let mut input = request(id, statement(SECRET, vec![]));
        input.options = ExecutionOptions::new(Duration::from_nanos(1), 1, 1, 1).unwrap();
        let early = manager.execute(input).unwrap();
        // Current-thread runtime. The producer cannot run before the first yield.
        let (report, _) = end(early, Outcome::TimedOutBeforeSubmission).await;
        assert_eq!(report.cancellation, Some(CancelOrigin::Timeout));
        assert_eq!(report.submission, Submission::None);

        let a = start(&manager, id);
        let b = start(&manager, other);
        for (session, query) in [(id, old), (other, a.query_id()), (id, b.query_id())] {
            assert_eq!(manager.cancel(session, query), CancelStatus::NotActive);
        }
        for socket in [&mut peer, &mut second] {
            assert!(frame(socket, b'Q').await == format!("{SECRET}\0").as_bytes());
            complete(socket).await;
        }
        for stream in [a, b] {
            let query = stream.query_id();
            let (report, _) = end(stream, Outcome::Succeeded).await;
            assert_eq!(report.cancellation, None);
            assert_eq!(manager.cancel(id, query), CancelStatus::NotActive);
        }
        assert!(server.accept().now_or_never().is_none());
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn simultaneous_requests_during_prepare_send_once_and_never_bind() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let stream = manager
            .execute(request(id, statement(SECRET, vec![])))
            .unwrap();
        for tag in b"PDS" {
            frame(&mut peer, *tag).await;
        }
        let query = stream.query_id();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    barrier.wait();
                    cancel(&manager, id, query);
                });
            }
        });
        packet(&server).await;
        cancel(&manager, id, query);
        error(&mut peer, "57014").await;
        ready(&mut peer).await;
        fence_response(&mut peer).await;
        let (report, _) = end(stream, Outcome::Cancelled).await;
        assert_eq!(report.submission, Submission::Prepare);
        assert_eq!(report.delivery, CancelDelivery::Sent);
        assert_eq!(report.session, SessionDisposition::Retired);
        assert!(server.accept().now_or_never().is_none());
        wait_state(&manager, id, SessionState::Closed).await;
        released(peer, true).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn request_at_prepare_sync_stops_bind_without_wire_cancel() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let stream = manager
            .execute(request(id, statement(SECRET, vec![])))
            .unwrap();
        for tag in b"PDS" {
            frame(&mut peer, *tag).await;
        }
        send(&mut peer, b'1', &[]).await;
        send(&mut peer, b't', &[0, 0]).await;
        send(&mut peer, b'n', &[]).await;
        ready(&mut peer).await;
        frame(&mut peer, b'S').await;
        cancel(&manager, id, stream.query_id());
        ready(&mut peer).await;
        frame(&mut peer, b'C').await;
        frame(&mut peer, b'S').await;
        send(&mut peer, b'3', &[]).await;
        ready(&mut peer).await;
        fence_response(&mut peer).await;
        let (report, _) = end(stream, Outcome::StoppedBeforeBind).await;
        assert_eq!(report.delivery, CancelDelivery::NotAttempted);
        assert_eq!(report.session, SessionDisposition::Reusable);
        assert!(server.accept().now_or_never().is_none());
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn deadline_interrupts_full_queue_and_preserves_first_pending_batch() {
    timeout(DEADLINE,async {
        let (manager,id,server,mut peer) = setup().await;
        let mut input = request(id,Sql::Script(SECRET.into()));
        input.options = ExecutionOptions::new(Duration::from_millis(250),100,1024,1).unwrap();
        let stream = manager.execute(input).unwrap();
        frame(&mut peer,b'Q').await;
        describe(&mut peer).await;
        data(&mut peer,SECRET).await;
        data(&mut peer,"omitted").await;
        packet(&server).await;
        assert_eq!(manager.cancel(id,stream.query_id()),CancelStatus::Requested(CancelOrigin::Timeout));
        error(&mut peer,"57014").await;
        send(&mut peer,b'Z',b"E").await;
        fence_response(&mut peer).await;
        wait_state(&manager,id,SessionState::Closed).await;
        let (report,events)=end(stream,Outcome::Cancelled).await;
        assert_eq!(report.cancellation,Some(CancelOrigin::Timeout));
        assert_eq!(report.delivery,CancelDelivery::Sent);
        assert_eq!(report.sqlstate.unwrap().code(),"57014");
        assert!(!report.output_complete);
        assert!(matches!(&events[..],[Event::Started, Event::CancelRequested(CancelOrigin::Timeout), Event::Described{..},
            Event::Batch{rows,..},Event::OutputOmitted{reason:Omission::Interrupted,..},Event::Terminal(_)]
            if rows.rows()[0][0]==Value::ScriptField(SECRET.into())));
    }).await.unwrap();
}

#[tokio::test]
async fn normal_completion_can_win_but_no_successor_inherits_a_wire_cancel() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let other = manager.create_session(ProfileId::new()).unwrap();
        let mut second = open(&manager, other, &server).await;
        let stream = start(&manager, id);
        frame(&mut peer, b'Q').await;
        cancel(&manager, id, stream.query_id());
        packet(&server).await;
        assert_eq!(
            manager
                .execute(request(id, Sql::Script(SECRET.into())))
                .err(),
            Some(ExecutionError::Busy)
        );
        let independent = start(&manager, other);
        frame(&mut second, b'Q').await;
        complete(&mut second).await;
        let (report, _) = end(independent, Outcome::Succeeded).await;
        assert_eq!(report.session, SessionDisposition::Reusable);
        complete(&mut peer).await;
        let (report, _) = end(stream, Outcome::Succeeded).await;
        assert_eq!(report.cancellation, Some(CancelOrigin::User));
        assert_eq!(report.delivery, CancelDelivery::Sent);
        assert_eq!(report.session, SessionDisposition::Retired);
        assert!(report.output_complete);
        assert_eq!(
            manager
                .execute(request(id, Sql::Script(SECRET.into())))
                .err(),
            Some(ExecutionError::SessionUnavailable)
        );
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn late_request_at_final_sync_cannot_cancel_next_execution() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let stream = start(&manager, id);
        frame(&mut peer, b'Q').await;
        send(&mut peer, b'C', b"COMMIT\0").await;
        ready(&mut peer).await;
        frame(&mut peer, b'S').await;
        cancel(&manager, id, stream.query_id());
        ready(&mut peer).await;
        let (report, _) = end(stream, Outcome::Succeeded).await;
        assert_eq!(report.delivery, CancelDelivery::NotAttempted);
        assert_eq!(report.session, SessionDisposition::Reusable);
        let next = start(&manager, id);
        frame(&mut peer, b'Q').await;
        complete(&mut peer).await;
        end(next, Outcome::Succeeded).await;
        assert!(server.accept().now_or_never().is_none());
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn missing_response_after_transport_failure_expires_without_replay() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let stream = start(&manager, id);
        frame(&mut peer, b'Q').await;
        drop(server);
        cancel(&manager, id, stream.query_id());
        let (report, _) = end(
            stream,
            Outcome::Unknown(UnknownReason::CancellationUnconfirmed),
        )
        .await;
        // TCP refusal can be immediate or outlast the cancellation deadline.
        assert!(matches!(
            report.delivery,
            CancelDelivery::Failed | CancelDelivery::TimedOut
        ));
        assert_eq!(report.session, SessionDisposition::Retired);
        assert!(!report.output_complete);
        ready(&mut peer).await;
        wait_state(&manager, id, SessionState::Closed).await;
        released(peer, true).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn server_uncertainty_and_unrequested_cancellation_keep_their_evidence() {
    for code in ["08007", "40003", "57P01", "57014", "23505"] {
        timeout(DEADLINE, async {
            let (manager, id, _server, mut peer) = setup().await;
            let stream = start(&manager, id);
            frame(&mut peer, b'Q').await;
            error(&mut peer, code).await;
            if code == "23505" {
                peer.shutdown().await.unwrap();
            } else {
                send(&mut peer, b'Z', b"E").await;
                fence_response(&mut peer).await;
            }
            let expected = if code == "57014" {
                Outcome::Failed(ExecutionError::ServerRejected(Some(
                    SqlState::parse(code).unwrap(),
                )))
            } else {
                Outcome::Unknown(UnknownReason::ServerUncertain)
            };
            let (report, _) = end(stream, expected).await;
            assert_eq!(report.cancellation, None);
            assert_eq!(report.sqlstate.unwrap().code(), code);
            assert_eq!(
                report.session == SessionDisposition::Reusable,
                code == "57014"
            );
            if code == "57014" {
                manager.shutdown().await.unwrap();
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn commit_count_without_ready_is_unknown_and_never_replayed() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let stream = manager
            .execute(request(id, Sql::Script("COMMIT".into())))
            .unwrap();
        assert_eq!(frame(&mut peer, b'Q').await, b"COMMIT\0");
        send(&mut peer, b'C', b"COMMIT\0").await;
        peer.shutdown().await.unwrap();
        let (report, events) = end(stream, Outcome::Unknown(UnknownReason::TransportLost)).await;
        assert!(matches!(events[1], Event::CommandComplete { .. }));
        assert_eq!(report.session, SessionDisposition::Retired);
        assert!(server.accept().now_or_never().is_none());
        released(peer, false).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shutdown_and_abandonment_during_cancel_release_capacity_and_partial_rows() {
    for abandon in [false, true] {
        timeout(DEADLINE, async {
            let (manager, id, server, mut peer) = setup().await;
            let mut stream = start(&manager, id);
            frame(&mut peer, b'Q').await;
            describe(&mut peer).await;
            for _ in 0..101 {
                data(&mut peer, SECRET).await;
            }
            while !matches!(stream.recv().await.unwrap().kind, Event::Batch { .. }) {}
            cancel(&manager, id, stream.query_id());
            packet(&server).await;
            // The first batch proves delivery. Ensure the producer has also
            // seen a second partial batch before interrupting it.
            send(&mut peer, b'C', b"SELECT 101\0").await;
            let Event::Batch { rows, .. } = (loop {
                let event = stream.recv().await.unwrap();
                if !matches!(event.kind, Event::CancelRequested(_)) {
                    break event.kind;
                }
            }) else {
                panic!("partial batch missing")
            };
            assert_eq!(rows.rows().len(), 1);
            if abandon {
                drop(stream);
                wait_state(&manager, id, SessionState::Closing).await;
                ready(&mut peer).await;
                wait_state(&manager, id, SessionState::Closed).await;
                let next = manager.create_session(ProfileId::new()).unwrap();
                drop(manager.reserve(next).unwrap());
            } else {
                let mut shutdown = Box::pin(manager.shutdown());
                assert!(shutdown.as_mut().now_or_never().is_none());
                wait_state(&manager, id, SessionState::Closing).await;
                ready(&mut peer).await;
                shutdown.await.unwrap();
                let mut terminal = 0;
                while let Some(event) = stream.recv().await {
                    if let Event::Terminal(outcome) = event.kind {
                        terminal += 1;
                        assert_eq!(outcome, Outcome::Unknown(UnknownReason::SessionClosing));
                    }
                }
                assert_eq!(terminal, 1);
                let report = stream.report().unwrap();
                assert!(!report.output_complete);
                assert_eq!(report.delivery, CancelDelivery::Sent);
            }
            released(peer, true).await;
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires OpenSSL 3 on PATH"]
async fn ephemeral_tls_cancel_uses_private_trust_and_never_downgrades() {
    use crate::connection::tests::{ephemeral_server, ssl_request};
    install_filter();
    let (acceptor, cert) = ephemeral_server();
    for expected in [
        CancelDelivery::Failed,
        CancelDelivery::TimedOut,
        CancelDelivery::Sent,
    ] {
        timeout(DEADLINE, async {
            let manager = SessionManager::default();
            let id = manager.create_session(ProfileId::new()).unwrap();
            let server = listener().await;
            let settings = config(&server)
                .with_tls_policy(TlsPolicy::VerifyFull)
                .with_private_ca_der(&cert)
                .unwrap();
            let connect = async {
                let mut socket = ssl_request(&server).await;
                socket.write_all(b"S").await.unwrap();
                let mut tls = acceptor.accept(socket).await.unwrap();
                let len = tls.read_u32().await.unwrap();
                assert!((8..1024).contains(&len));
                tls.read_exact(&mut vec![0; len as usize - 4])
                    .await
                    .unwrap();
                tls.write_all(READY).await.unwrap();
                tls.flush().await.unwrap();
                tls
            };
            let (result, mut tls) = tokio::join!(manager.connect(id, settings), connect);
            result.unwrap();
            let stream = start(&manager, id);
            assert_eq!(tls.read_u8().await.unwrap(), b'Q');
            let len = tls.read_u32().await.unwrap();
            tls.read_exact(&mut vec![0; len as usize - 4])
                .await
                .unwrap();
            cancel(&manager, id, stream.query_id());
            let mut socket = ssl_request(&server).await;
            if expected == CancelDelivery::Sent {
                socket.write_all(b"S").await.unwrap();
                let mut cancel = acceptor.accept(socket).await.unwrap();
                let mut packet = [0; 16];
                cancel.read_exact(&mut packet).await.unwrap();
                assert!(&packet == b"\0\0\0\x10\x04\xd2\x16\x2epid1key1");
            } else {
                if expected == CancelDelivery::Failed {
                    socket.write_all(b"N").await.unwrap();
                }
                // No cancellation key in plaintext, even on refusal or stall.
                assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
            }
            tls.write_all(b"C\0\0\0\x0dUPDATE 1\0Z\0\0\0\x05I")
                .await
                .unwrap();
            tls.flush().await.unwrap();
            let mut sync = [0; 5];
            tls.read_exact(&mut sync).await.unwrap();
            assert_eq!(&sync, b"S\0\0\0\x04");
            tls.write_all(b"Z\0\0\0\x05I").await.unwrap();
            tls.flush().await.unwrap();
            let (report, _) = end(stream, Outcome::Succeeded).await;
            assert_eq!(report.delivery, expected);
            assert_eq!(report.session, SessionDisposition::Retired);
            assert!(server.accept().now_or_never().is_none());
            wait_state(&manager, id, SessionState::Closed).await;
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_cancellation() {
    install_filter();
    let config = fixture_config();
    timeout(Duration::from_secs(45),async {
        let manager=SessionManager::with_limits(2,2).unwrap();
        let profile=ProfileId::new();
        let observer=manager.create_session(profile).unwrap();
        let id=manager.create_session(profile).unwrap();
        manager.connect(observer,config()).await.unwrap();
        manager.connect(id,config()).await.unwrap();
        use TransactionState::{Idle,InTransaction,FailedTransaction};
        let state = |expected| assert_eq!(manager.transaction_state(id),expected);
        state(Idle);
        for (sql,expected) in [("BEGIN",InTransaction),("SAVEPOINT point_a",InTransaction),
            ("SELECT 1",InTransaction),("RELEASE SAVEPOINT point_a",InTransaction),("COMMIT",Idle),
            ("BEGIN",InTransaction),("SAVEPOINT point_b",InTransaction),("SET LOCAL statement_timeout = '100ms'",InTransaction)] {
            script_ok(&manager,id,sql).await;
            state(expected);
        }
        // Server-side timeout. No local CancelRequest can arrive after recovery.
        let stream=manager.execute(request(id,Sql::Script("SELECT pg_sleep(10)".into()))).unwrap();
        let (report,_)=end(stream,Outcome::Failed(ExecutionError::ServerRejected(SqlState::parse("57014")))).await;
        assert_eq!(report.cancellation,None);
        assert_eq!(report.session,SessionDisposition::Reusable);
        assert_eq!(report.transaction,FailedTransaction);
        state(FailedTransaction);
        rejected(&manager,id,Sql::Script("SELECT 1".into()),"25P02").await;
        state(FailedTransaction);
        for (sql,expected) in [("ROLLBACK TO SAVEPOINT point_b",InTransaction),("SELECT 1",InTransaction),("ROLLBACK",Idle),("SELECT 1",Idle)] {
            script_ok(&manager,id,sql).await;
            state(expected);
        }
        for user in [true,false] {
            let target = if user { id } else {
                let replacement=manager.create_session(profile).unwrap();
                manager.connect(replacement,config()).await.unwrap();
                replacement
            };
            let pid=tls_pid(operation(&manager,target).unwrap().client.as_ref().unwrap()).await;
            script_ok(&manager,target,"BEGIN; SET LOCAL statement_timeout = 0").await;
            let mut input=request(target, if user {statement("SELECT pg_sleep(20)",vec![])}
                else {Sql::Script("SELECT 1; SELECT pg_sleep(20)".into())});
            if !user {input.options=ExecutionOptions::new(Duration::from_secs(2),1000,16 * 1024 * 1024,100).unwrap();}
            let stream=manager.execute(input).unwrap();
            let check=operation(&manager,observer).unwrap();
            let client=check.client.as_ref().unwrap();
            timeout(DEADLINE,async {
                while client.query_opt("SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND state='active' AND wait_event='PgSleep'", &[&pid]).await.unwrap().is_none() {
                    sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
            if user {cancel(&manager,target,stream.query_id());}
            let (report,events)=end(stream,Outcome::Cancelled).await;
            assert_eq!(report.transaction,FailedTransaction);
            assert_eq!(report.cancellation,Some(if user {CancelOrigin::User}else{CancelOrigin::Timeout}));
            assert_eq!(report.delivery,CancelDelivery::Sent);
            assert_eq!(report.sqlstate.unwrap().code(),"57014");
            assert_eq!(report.session,SessionDisposition::Retired);
            assert!(!report.output_complete);
            if !user {assert!(events.iter().any(|e|matches!(e,Event::Batch{..})));}
            assert_gone(client,pid).await;
            wait_state(&manager,target,SessionState::Closed).await;
            drop(check);
            script_ok(&manager,observer,"SELECT 1").await;
        }
        manager.shutdown().await.unwrap();
    }).await.expect("cancellation fixture timed out");
}

#[tokio::test]
async fn extended_execution_distinguishes_interruption_from_completed_sql_on_shutdown() {
    for wire_cancel in [true, false] {
        timeout(DEADLINE, async {
            let (manager, id, server, mut peer) = setup().await;
            let stream = manager
                .execute(request(id, statement(SECRET, vec![])))
                .unwrap();
            for tag in b"PDS" {
                frame(&mut peer, *tag).await;
            }
            send(&mut peer, b'1', &[]).await;
            send(&mut peer, b't', &[0, 0]).await;
            describe(&mut peer).await;
            ready(&mut peer).await;
            fence_response(&mut peer).await;
            for tag in b"BES" {
                frame(&mut peer, *tag).await;
            }
            send(&mut peer, b'2', &[]).await;
            data(&mut peer, SECRET).await;
            if wire_cancel {
                cancel(&manager, id, stream.query_id());
                packet(&server).await;
                error(&mut peer, "57014").await;
            } else {
                send(&mut peer, b'C', b"SELECT 1\0").await;
            }
            ready(&mut peer).await;
            // Statement drop queues Close only after the executor leaves the row loop.
            frame(&mut peer, b'C').await;
            frame(&mut peer, b'S').await;
            send(&mut peer, b'3', &[]).await;
            ready(&mut peer).await;
            if wire_cancel {
                fence_response(&mut peer).await;
            } else {
                // Description is queued. The final batch cannot get a permit.
                manager.shutdown().await.unwrap();
            }
            let (report, events) = end(
                stream,
                if wire_cancel {
                    Outcome::Cancelled
                } else {
                    Outcome::Succeeded
                },
            )
            .await;
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e,Event::Batch{rows,..} if rows.rows().len()==1))
            );
            assert_eq!(report.session, SessionDisposition::Retired);
            assert!(!report.output_complete);
            assert_eq!(report.submission, Submission::Execute);
            assert_eq!(
                report.delivery,
                if wire_cancel {
                    CancelDelivery::Sent
                } else {
                    CancelDelivery::NotAttempted
                }
            );
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn expired_execution_without_server_evidence_is_unknown() {
    timeout(DEADLINE, async {
        let (manager, id, server, mut peer) = setup().await;
        let mut input = request(id, Sql::Script("UPDATE t SET n=n+1".into()));
        input.options = ExecutionOptions::new(Duration::from_millis(150), 1, 1, 1).unwrap();
        let stream = manager.execute(input).unwrap();
        frame(&mut peer, b'Q').await;
        packet(&server).await;
        let (report, _) = end(stream, Outcome::Unknown(UnknownReason::DeadlineExpired)).await;
        assert_eq!(report.delivery, CancelDelivery::Sent);
        assert_eq!(report.cancellation, Some(CancelOrigin::Timeout));
        assert_eq!(report.session, SessionDisposition::Retired);
        assert!(report.sqlstate.is_none());
        ready(&mut peer).await;
        released(peer, true).await;
    })
    .await
    .unwrap();
}
