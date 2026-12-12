use super::*;
use TransactionState::{FailedTransaction, Idle, InTransaction, Unknown};

const LIMIT: usize = 64 * 1024;

async fn limited(manager: &SessionManager, id: SessionId, server: &TcpListener) -> TcpStream {
    let settings = config(server).with_backend_frame_limit(LIMIT).unwrap();
    let (result, peer) = tokio::join!(manager.connect(id, settings), async {
        let mut peer = startup(server).await;
        peer.write_all(READY).await.unwrap();
        peer
    });
    result.unwrap();
    peer
}

async fn finish(mut stream: ExecutionStream) -> (Outcome, ExecutionReport) {
    while let Some(event) = stream.recv().await {
        if let Event::Terminal(outcome) = event.kind {
            assert!(stream.recv().await.is_none());
            return (outcome, *stream.report().unwrap());
        }
    }
    panic!("missing Terminal")
}

fn header(tag: u8, length: i32) -> [u8; 5] {
    let mut bytes = [tag; 5];
    bytes[1..].copy_from_slice(&length.to_be_bytes());
    bytes
}

#[tokio::test]
async fn startup_checks_authentication_status_and_each_fragmented_header() {
    install_filter();
    let server = listener().await;
    assert_eq!(config(&server).backend_frame_limit(), 4 << 20);
    for n in [0, LIMIT - 1, (4 << 20) + 1, usize::MAX] {
        assert!(matches!(
            config(&server).with_backend_frame_limit(n),
            Err(crate::ConfigError::InvalidFrameLimit)
        ));
    }
    let manager = SessionManager::with_limits(1, 1).unwrap();
    let id = manager.create_session(ProfileId::new()).unwrap();
    for (tag, size) in [
        (b'R', LIMIT as i32),
        (b'S', i32::MAX),
        (b'E', 3),
        (b'K', -1),
        (b'Z', 6),
    ] {
        let backend = async {
            let mut peer = startup(&server).await;
            for b in header(tag, size) {
                peer.write_u8(b).await.unwrap();
                yield_now().await;
            }
            released(peer, false).await;
        };
        let settings = config(&server).with_backend_frame_limit(LIMIT).unwrap();
        let (result, ()) = timeout(DEADLINE, async {
            tokio::join!(manager.connect(id, settings), backend)
        })
        .await
        .unwrap();
        assert!(result.is_err());
        assert_eq!(manager.state(id), SessionState::Disconnected);
    }
}

#[tokio::test]
async fn data_row_frame_limit_includes_tag_and_length() {
    install_filter();
    let check = async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let mut peer = limited(&manager, id, &listener().await).await;
        for size in [LIMIT - 1, LIMIT, LIMIT + 1] {
            let mut stream = manager
                .execute(request(id, Sql::Script("SELECT x".into())))
                .unwrap();
            frame(&mut peer, b'Q').await;
            describe(&mut peer).await;
            let h = header(b'D', (size - 1) as i32);
            peer.write_all(&h[..4]).await.unwrap();
            assert!(matches!(stream.recv().await.unwrap().kind, Event::Started));
            assert!(matches!(
                stream.recv().await.unwrap().kind,
                Event::Described { .. }
            ));
            assert!(stream.recv().now_or_never().is_none());
            peer.write_all(&h[4..]).await.unwrap();
            if size > LIMIT {
                // Never transmit a body. The five bytes suffice to reject.
                let (outcome, report) = finish(stream).await;
                assert!(matches!(outcome, Outcome::Unknown(_)));
                assert_eq!(report.transaction, Unknown);
                assert_eq!(report.session, SessionDisposition::Retired);
                released(peer, false).await;
                return;
            }
            peer.write_u16(1).await.unwrap();
            peer.write_u32((size - 11) as u32).await.unwrap();
            peer.write_all(&vec![b'x'; size - 11]).await.unwrap();
            peer.write_all(b"C\0\0\0\x0dSELECT 1\0Z\0\0\0\x05I")
                .await
                .unwrap();
            assert!(
                matches!(stream.recv().await.unwrap().kind,Event::Batch{rows,..} if matches!(&rows.rows()[0][0],Value::ScriptField(s) if s.len()==size-11))
            );
            fence_response(&mut peer).await;
            let (outcome, report) = finish(stream).await;
            assert_eq!(outcome, Outcome::Succeeded);
            assert!(report.output_complete);
        }
    };
    timeout(DEADLINE, check).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_grouped_oversized_responses_retire_and_release_all_slots() {
    install_filter();
    timeout(Duration::from_secs(15), async {
        let manager = SessionManager::default();
        let server = listener().await;
        let mut live = Vec::new();
        let mut owners = Vec::new();
        for i in 0..20 {
            let id = manager.create_session(ProfileId::new()).unwrap();
            let mut peer = limited(&manager, id, &server).await;
            // The protocol driver and the session slot share this allocation.
            // Weak references observe their destruction without keeping either alive.
            let owner =
                std::sync::Arc::downgrade(&operation(&manager, id).unwrap().encoding_changed);
            assert!(owner.strong_count() >= 2);
            owners.push(owner);
            let stream = manager
                .execute(request(
                    id,
                    Sql::Script("UPDATE t SET v = v+1 RETURNING v".into()),
                ))
                .unwrap();
            frame(&mut peer, b'Q').await;
            // Retain a real, maximum-sized frame on every connection before
            // injecting a grouped completion and a rejected successor.
            describe(&mut peer).await;
            data(&mut peer, &"x".repeat(LIMIT - 11)).await;
            live.push((id, peer, stream, b"TDGHENRSdZ"[i % 10]));
        }
        let extra = manager.create_session(ProfileId::new()).unwrap();
        assert!(matches!(
            manager.reserve(extra),
            Err(SessionError::GlobalLimit)
        ));
        for (_, peer, _, tag) in &mut live {
            let mut bytes = b"C\0\0\0\x0dUPDATE 1\0".to_vec();
            bytes.extend(header(*tag, LIMIT as i32));
            peer.write_all(&bytes).await.unwrap();
        }
        for (id, peer, stream, _) in live {
            let (outcome, report) = finish(stream).await;
            assert!(matches!(outcome, Outcome::Unknown(_)));
            assert_eq!(report.previous_transaction, Idle);
            assert_eq!(report.transaction, Unknown);
            assert!(!report.output_complete);
            assert_eq!(report.session, SessionDisposition::Retired);
            released(peer, false).await;
            wait_state(&manager, id, SessionState::Closed).await;
        }
        assert!(owners.iter().all(|owner| owner.upgrade().is_none()));
        let mut reservations = vec![];
        for _ in 0..20 {
            let id = manager.create_session(ProfileId::new()).unwrap();
            reservations.push(manager.reserve(id).unwrap());
        }
        drop(reservations);
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn simple_status_is_ordered_and_independent_of_command_text() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let mut peer = open(&manager, id, &listener().await).await;
        let mut prior = Idle;
        for (status, expected) in [
            (b'T', InTransaction),
            (b'E', FailedTransaction),
            (b'T', InTransaction),
            (b'I', Idle),
        ] {
            let stream = manager
                .execute(request(id, Sql::Script(SECRET.into())))
                .unwrap();
            assert_eq!(manager.transaction_observation(id), (Unknown, prior));
            frame(&mut peer, b'Q').await;
            if status == b'E' {
                cancellation::error(&mut peer, "22012").await;
            } else {
                send(&mut peer, b'C', b"SELECT 0\0").await;
            }
            send(&mut peer, b'Z', &[status]).await;
            frame(&mut peer, b'S').await;
            assert_eq!(manager.transaction_observation(id), (Unknown, prior));
            send(&mut peer, b'Z', &[status]).await;
            let (outcome, report) = finish(stream).await;
            assert_eq!(matches!(outcome, Outcome::Failed(_)), status == b'E');
            assert_eq!(report.previous_transaction, prior);
            assert_eq!(report.transaction, expected);
            assert_eq!(manager.transaction_state(id), expected);
            prior = expected;
        }
        let stream = manager
            .execute(request(id, Sql::Script("COMMIT".into())))
            .unwrap();
        frame(&mut peer, b'Q').await;
        peer.write_all(b"C\0\0\0\x0bCOMMIT\0Z\0\0\0\x05X")
            .await
            .unwrap();
        let (outcome, report) = finish(stream).await;
        assert!(matches!(outcome, Outcome::Unknown(_)));
        assert_eq!(report.transaction, Unknown);
        assert_eq!(manager.transaction_state(id), Unknown);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn nullable_script_bytes_are_lossless_and_sticky_status_survives_one_poll() {
    install_filter();
    let check = async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let mut peer = open(&manager, id, &listener().await).await;
        let server = async {
            frame(&mut peer, b'Q').await;
            describe(&mut peer).await;
            send(&mut peer, b'D', b"\0\x01\xff\xff\xff\xff").await;
            data(&mut peer, "").await;
            send(&mut peer, b'D', b"\0\x01\0\0\0\x01\xff").await;
            data(&mut peer, "雪").await;
            send(&mut peer, b'C', b"SELECT 4\0").await;
            peer.write_all(b"S\0\0\0\x1bclient_encoding\0LATIN1\0S\0\0\0\x19client_encoding\0UTF8\0Z\0\0\0\x05I").await.unwrap();
            fence_response(&mut peer).await;
        };
        let ((_, events), ()) = tokio::join!(
            collect(&manager, request(id, Sql::Script(SECRET.into()))),
            server
        );
        let Event::Batch { rows, .. } = &events[2] else {
            panic!()
        };
        assert_eq!(rows.rows()[0][0], Value::Null);
        assert_eq!(rows.rows()[1][0], Value::ScriptField(String::new()));
        assert_eq!(
            rows.rows()[2][0],
            Value::UnverifiedText {
                format: TextFormat::Script,
                bytes: vec![255]
            }
        );
        assert_eq!(
            rows.rows()[3][0],
            Value::UnverifiedText {
                format: TextFormat::Script,
                bytes: "雪".as_bytes().to_vec()
            }
        );
        assert!(matches!(events[4], Event::EncodingChanged));
        assert_ne!(manager.state(id), SessionState::Connected);
    };
    timeout(DEADLINE, check).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encoding_observation_precedes_final_sync_publication() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let mut peer = open(&manager, id, &listener().await).await;
        let mut stream = manager
            .execute(request(id, Sql::Script(SECRET.into())))
            .unwrap();
        frame(&mut peer, b'Q').await;
        send(&mut peer, b'C', b"SELECT 0\0").await;
        ready(&mut peer).await;
        frame(&mut peer, b'S').await;
        peer.write_all(
            b"S\0\0\0\x1bclient_encoding\0LATIN1\0S\0\0\0\x19client_encoding\0UTF8\0Z\0\0\0\x05I",
        )
        .await
        .unwrap();
        let mut warned = false;
        while let Some(event) = stream.recv().await {
            warned |= matches!(event.kind, Event::EncodingChanged);
        }
        assert!(warned);
        assert_eq!(
            stream.report().unwrap().session,
            SessionDisposition::Retired
        );
        assert_ne!(manager.state(id), SessionState::Connected);
    })
    .await
    .unwrap();
}

#[test]
fn display_is_opt_in_borrowed_and_rejects_lossy_utf8() {
    use TextInterpretation::{AssumeUtf8, PreserveBytes};
    assert!(matches!(
        PreserveBytes.interpret(b"hello"),
        TextView::Ascii("hello")
    ));
    for text in [
        "雪",
        "Olá",
        "e\u{301}",
        "é",
        "مرحبا",
        "नमस्ते",
        "🦀",
        "Привет",
    ] {
        let bytes = text.as_bytes();
        assert!(matches!(PreserveBytes.interpret(bytes),TextView::Uninterpreted(b) if b==bytes));
        assert!(
            matches!(AssumeUtf8.interpret(bytes),TextView::AssumedUtf8(s) if s==text && s.as_ptr()==bytes.as_ptr())
        );
    }
    for policy in [PreserveBytes, AssumeUtf8] {
        assert!(matches!(
            policy.interpret(&[0xc3, 0x28]),
            TextView::InvalidUtf8(&[0xc3, 0x28])
        ));
        assert!(matches!(policy.interpret(&[0]), TextView::Uninterpreted(_)));
    }
}

#[tokio::test]
async fn startup_state_and_lost_sync_are_distinct_from_sql_success() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let server = listener().await;
        let (result, mut peer) = tokio::join!(manager.connect(id, config(&server)), async {
            let mut peer = startup(&server).await;
            let mut response = READY.to_vec();
            *response.last_mut().unwrap() = b'T';
            peer.write_all(&response).await.unwrap();
            peer
        });
        result.unwrap();
        assert_eq!(manager.transaction_state(id), InTransaction);
        let stream = manager
            .execute(request(id, Sql::Script("SELECT 1".into())))
            .unwrap();
        frame(&mut peer, b'Q').await;
        send(&mut peer, b'C', b"SELECT 1\0").await;
        send(&mut peer, b'Z', b"T").await;
        frame(&mut peer, b'S').await;
        peer.shutdown().await.unwrap();
        let (outcome, report) = finish(stream).await;
        assert_eq!(outcome, Outcome::Succeeded);
        assert_eq!(report.previous_transaction, InTransaction);
        assert_eq!(report.transaction, Unknown);
        assert_eq!(report.session, SessionDisposition::Retired);
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires OpenSSL 3 on PATH"]
async fn ephemeral_tls_rejects_oversized_headers_before_the_body() {
    use crate::connection::tests::{ephemeral_server, ssl_request};
    install_filter();
    let (acceptor, cert) = ephemeral_server();
    for startup_attack in [true, false] {
        timeout(DEADLINE, async {
            let manager = SessionManager::default();
            let id = manager.create_session(ProfileId::new()).unwrap();
            let server = listener().await;
            let settings = config(&server)
                .with_tls_policy(TlsPolicy::VerifyFull)
                .with_private_ca_der(&cert)
                .unwrap()
                .with_backend_frame_limit(LIMIT)
                .unwrap();
            let backend = async {
                let mut socket = ssl_request(&server).await;
                socket.write_all(b"S").await.unwrap();
                let mut tls = acceptor.accept(socket).await.unwrap();
                let len = tls.read_u32().await.unwrap();
                assert!((8..1024).contains(&len));
                tls.read_exact(&mut vec![0; len as usize - 4])
                    .await
                    .unwrap();
                if !startup_attack {
                    tls.write_all(READY).await.unwrap();
                    tls.flush().await.unwrap();
                    assert_eq!(tls.read_u8().await.unwrap(), b'Q');
                    let len = tls.read_u32().await.unwrap();
                    tls.read_exact(&mut vec![0; len as usize - 4])
                        .await
                        .unwrap();
                }
                let h = header(if startup_attack { b'R' } else { b'D' }, LIMIT as i32);
                tls.write_all(&h[..3]).await.unwrap();
                tls.flush().await.unwrap();
                tls.write_all(&h[3..]).await.unwrap();
                tls.flush().await.unwrap();
                assert!(!matches!(tls.read(&mut [0]).await,Ok(n) if n>0));
            };
            let client = async {
                let result = manager.connect(id, settings).await;
                if startup_attack {
                    assert!(result.is_err());
                } else {
                    result.unwrap();
                    let stream = manager
                        .execute(request(id, Sql::Script(SECRET.into())))
                        .unwrap();
                    let (outcome, report) = finish(stream).await;
                    assert!(matches!(outcome, Outcome::Unknown(_)));
                    assert_eq!(report.session, SessionDisposition::Retired);
                }
            };
            tokio::join!(backend, client);
            assert!(server.accept().now_or_never().is_none());
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_safeguards() {
    install_filter();
    let config = fixture_config();
    let check = async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        manager
            .connect(id, config().with_backend_frame_limit(LIMIT).unwrap())
            .await
            .unwrap();
        assert_eq!(manager.transaction_state(id), Idle);
        for (sql, state) in [
            ("BEGIN", InTransaction),
            ("SAVEPOINT saved", InTransaction),
            ("SELECT 1/0", FailedTransaction),
            ("ROLLBACK TO saved", InTransaction),
            ("COMMIT", Idle),
        ] {
            let stream = manager
                .execute(request(id, statement(sql, vec![])))
                .unwrap();
            let (outcome, report) = finish(stream).await;
            assert_eq!(
                matches!(outcome, Outcome::Failed(_)),
                state == FailedTransaction
            );
            assert_eq!(report.session, SessionDisposition::Reusable);
            assert_eq!(report.transaction, state);
            assert_eq!(manager.transaction_state(id), state);
        }
        let text = "e\u{301}雪Oláمرحبا🦀";
        for sql in [
            Sql::Script(format!("SELECT '{text}'")),
            statement("SELECT $1::text", vec![Value::Text(text.into())]),
        ] {
            let events = success(&manager, id, sql).await;
            let Event::Batch { rows, .. } = &events[2] else {
                panic!()
            };
            let Value::UnverifiedText { bytes, .. } = &rows.rows()[0][0] else {
                panic!()
            };
            assert!(
                matches!(TextInterpretation::AssumeUtf8.interpret(bytes),TextView::AssumedUtf8(s) if s==text)
            );
        }

        // Same bytes for different intended characters. Restore the encoding
        // within each simple query so there need not be an intermediate status.
        script_ok(&manager,id,"CREATE FUNCTION pg_temp.change_wire() RETURNS text LANGUAGE plpgsql VOLATILE AS $$ BEGIN PERFORM set_config('client_encoding','LATIN1',true); RETURN chr(233); END $$").await;
        for (sql, expected) in [
            ("SELECT 'é'", &[195u8, 169][..]),
            (
                "SET NAMES 'LATIN1'; SELECT chr(195)||chr(169); SET NAMES 'UTF8'",
                &[195, 169],
            ),
            (
                "BEGIN; SELECT pg_temp.change_wire(); SET LOCAL client_encoding='UTF8'; COMMIT",
                &[233],
            ),
            (
                "BEGIN; SET LOCAL client_encoding='LATIN1'; SELECT chr(233); ROLLBACK",
                &[233],
            ),
        ] {
            let events = script_ok(&manager, id, sql).await;
            assert!(events.iter().any(|e|matches!(e,Event::Batch{rows,..} if rows.rows()[0][0]==Value::UnverifiedText{format:TextFormat::Script,bytes:expected.to_vec()})));
            assert_eq!(manager.transaction_state(id), Idle);
        }
        let stream = manager
            .execute(request(id, statement("SELECT repeat('x',65526)", vec![])))
            .unwrap();
        let (outcome, report) = finish(stream).await;
        assert!(matches!(outcome, Outcome::Unknown(_)));
        assert_eq!(report.transaction, Unknown);
        assert_eq!(report.session, SessionDisposition::Retired);
        wait_state(&manager, id, SessionState::Closed).await;
        manager.shutdown().await.unwrap();
    };
    timeout(Duration::from_secs(45), check).await.unwrap();
}

#[tokio::test]
async fn single_byte_transport_reassembles_headers_and_rejects_a_bodyless_frame() {
    use tokio_postgres::{Config, NoTls, config::SslMode};
    timeout(DEADLINE, async {
        // A one-byte duplex buffer prevents the OS from coalescing test writes.
        let (client, mut peer) = tokio::io::duplex(1);
        let mut config = Config::new();
        config
            .user("test")
            .ssl_mode(SslMode::Disable)
            .backend_frame_limit(LIMIT);
        let backend = async {
            let len = peer.read_u32().await.unwrap();
            assert!((8..1024).contains(&len));
            peer.read_exact(&mut vec![0; len as usize - 4])
                .await
                .unwrap();
            peer.write_all(READY).await.unwrap();
            let mut sync = [0; 5];
            peer.read_exact(&mut sync).await.unwrap();
            assert_eq!(&sync, b"S\0\0\0\x04");
            peer.write_all(b"Z\0\0\0\x05T").await.unwrap();
            peer.read_exact(&mut sync).await.unwrap();
            peer.write_all(&header(b'E', LIMIT as i32)).await.unwrap();
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        };
        let frontend = async {
            let (client, io) = config.connect_raw(client, NoTls).await.unwrap();
            assert_eq!(client.startup_status(), b'I');
            let task = tokio::spawn(io);
            assert_eq!(client.sync_status().await.unwrap(), b'T');
            assert!(client.sync_status().await.is_err());
            assert!(task.await.unwrap().is_err());
        };
        tokio::join!(backend, frontend);
    })
    .await
    .unwrap();
}
