use super::*;

#[tokio::test]
async fn copy_modes_release_a_stalled_backend_without_waiting_for_input() {
    install_filter();
    for response in *b"GH" {
        timeout(Duration::from_secs(2), async {
            let manager = SessionManager::with_limits(1, 1).unwrap();
            let id = manager.create_session(ProfileId::new()).unwrap();
            let mut peer = open(&manager, id, &listener().await).await;
            let stream = manager
                .execute(request(id, Sql::Script("COPY t FROM STDIN".into())))
                .unwrap();
            frame(&mut peer, b'Q').await;
            send(&mut peer, response, &[0, 0, 1, 0, 0]).await;
            let mut stream = stream;
            while stream.recv().await.is_some() {}
            assert_eq!(
                stream.report().unwrap().session,
                SessionDisposition::Retired
            );
            released(peer, false).await;
            wait_state(&manager, id, SessionState::Closed).await;
            let replacement = manager.create_session(ProfileId::new()).unwrap();
            drop(manager.reserve(replacement).unwrap());
        })
        .await
        .unwrap();
    }
}

async fn prepare_empty(peer: &mut TcpStream, tag: u8) {
    for t in b"PDS" {
        frame(peer, *t).await;
    }
    send(peer, b'1', &[]).await;
    send(peer, b't', &[0, 0]).await;
    if tag == b'T' {
        send(peer, tag, &[0, 0]).await;
    } else {
        send(peer, tag, &[]).await;
    }
    ready(peer).await;
    fence_response(peer).await;
    for t in b"BES" {
        frame(peer, *t).await;
    }
    send(peer, b'2', &[]).await;
}

#[tokio::test]
async fn extended_boundaries_distinguish_zero_columns_and_transaction_status() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let mut peer = open(&manager, id, &listener().await).await;
        for (tag, status) in [(b'n', b'I'), (b'T', b'T'), (b'T', b'E')] {
            let mut stream = manager
                .execute(request(id, statement("SELECT WHERE false", vec![])))
                .unwrap();
            prepare_empty(&mut peer, tag).await;
            assert_eq!(manager.transaction_state(id),TransactionState::Unknown);
            assert!(matches!(stream.recv().await.unwrap().kind,Event::Started));
            if tag==b'T' {
                assert!(matches!(stream.recv().await.unwrap().kind,Event::Described{columns:ResultColumns::Statement(cols),..} if cols.is_empty()));
            }
            send(&mut peer, b'C', b"SELECT 0\0").await;
            send(&mut peer, b'Z', &[status]).await;
            frame(&mut peer, b'C').await;
            frame(&mut peer, b'S').await;
            send(&mut peer, b'3', &[]).await;
            send(&mut peer, b'Z', &[status]).await;
            frame(&mut peer, b'S').await;
            send(&mut peer, b'Z', &[status]).await;
            let mut events = vec![];
            while let Some(event) = stream.recv().await {
                events.push(event.kind);
            }
            assert!(matches!(
                events.as_slice(),
                [
                    Event::CommandComplete { .. },
                    Event::Terminal(Outcome::Succeeded)
                ]
            ));
            assert_eq!(
                stream.report().unwrap().transaction,
                TransactionState::from_ready(status)
            );
            assert_eq!(manager.transaction_state(id), TransactionState::from_ready(status));
        }
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn terminal_origin_is_frozen_before_late_reads() {
    install_filter();
    timeout(DEADLINE, async {
        let manager = SessionManager::default();
        let id = manager.create_session(ProfileId::new()).unwrap();
        let _peer = open(&manager, id, &listener().await).await;
        let (mut guard, _) = manager
            .admit_execution(id, Duration::from_millis(100))
            .unwrap();
        let (reusable, origin) = guard.release(true, false, TransactionState::Idle);
        assert!(reusable);
        assert_eq!(manager.cancel(id, guard.query), CancelStatus::NotActive);
        sleep(Duration::from_millis(120)).await;
        // The former post-release lookup would now synthesize Timeout.
        assert_eq!(guard.control.finish(), Some(CancelOrigin::Timeout));
        assert_eq!(origin, None);
        drop(guard);
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

#[test]
fn runtime_loss_preserves_the_pending_batch_and_marks_delivery_incomplete() {
    install_filter();
    let manager = SessionManager::default();
    let id = manager.create_session(ProfileId::new()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut stream, _peer) = runtime.block_on(async {
        timeout(DEADLINE, async {
            let mut peer = open(&manager, id, &listener().await).await;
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
            send(&mut peer, b'C', b"SELECT 1\0").await;
            ready(&mut peer).await;
            frame(&mut peer, b'C').await;
            frame(&mut peer, b'S').await;
            (stream, peer)
        })
        .await
        .unwrap()
    });
    drop(runtime);
    let mut events = vec![];
    while let Some(event) = stream.recv().now_or_never().expect("producer retained") {
        events.push(event.kind);
    }
    assert!(
        matches!(events.as_slice(),[Event::Started,Event::Described{..},Event::Batch{rows,..},Event::Terminal(Outcome::Succeeded)] if rows.rows().len()==1)
    );
    let report = stream.report().unwrap();
    assert!(!report.output_complete);
    assert_eq!(report.session, SessionDisposition::Retired);
    assert_ne!(manager.state(id), SessionState::Connected);
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_audit() {
    install_filter();
    let config = fixture_config();
    timeout(Duration::from_secs(45),async {
        let manager=SessionManager::default();
        let id=manager.create_session(ProfileId::new()).unwrap();
        manager.connect(id,config()).await.unwrap();
        let text="e\u{301}雪";
        let json=format!("\"{text}\"");
        let array=ArrayValue::new(vec![ArrayDimension{length:1,lower_bound:-1}],vec![Value::Text(text.into())]).unwrap();
        let events=success(&manager,id,statement(
            r#"SELECT $1::text[] AS "雪", $2::json, $3::jsonb, '雪'::text"#,
            vec![Value::Array(array),Value::Json(json.clone()),Value::Jsonb(json.clone())])).await;
        let Event::Described{columns:ResultColumns::Statement(columns),..}=&events[1] else {panic!()};
        assert_eq!(columns[0].name.0,"雪".as_bytes());
        let Event::Batch{rows,..}=&events[2] else {panic!()};
        let [Value::Array(items),j,jb,literal]=rows.rows()[0].as_slice() else {panic!()};
        assert_eq!(items.dimensions()[0].lower_bound,-1);
        let raw=|format,s:&str| Value::UnverifiedText{format,bytes:s.as_bytes().to_vec()};
        assert_eq!(items.elements()[0],raw(TextFormat::Text,text));
        assert_eq!(*j,raw(TextFormat::Json,&json));
        assert_eq!(*jb,raw(TextFormat::Jsonb,&json));
        assert_eq!(*literal,raw(TextFormat::Text,"雪"));

        let events=script_ok(&manager,id,r#"SELECT '雪' AS "雪"; SELECT WHERE false"#).await;
        assert!(matches!(&events[1],Event::Described{columns:ResultColumns::Script(cols),..}
            if cols[0].name.0=="雪".as_bytes() && cols[0].oid == 25 && cols[0].builtin_type.as_deref() == Some("text")));
        assert!(matches!(&events[2],Event::Batch{rows,..} if rows.rows()[0][0]==raw(TextFormat::Script,"雪")));
        assert!(matches!(&events[4],Event::Described{columns:ResultColumns::Script(cols),..} if cols.is_empty()));
        let events=success(&manager,id,statement("SELECT WHERE false",vec![])).await;
        assert!(matches!(events.as_slice(),[Event::Started,Event::Described{columns:ResultColumns::Statement(cols),..},Event::CommandComplete{..},Event::Terminal(Outcome::Succeeded)] if cols.is_empty()));

        // The driver exposes binary field bytes before UTF-8 conversion.
        let events=success(&manager,id,statement("SELECT chr(233), set_config('client_encoding','LATIN1',false)",vec![])).await;
        assert!(matches!(&events[2],Event::Batch{rows,..} if rows.rows()[0][0]==Value::UnverifiedText{format:TextFormat::Text,bytes:vec![233]}));
        wait_state(&manager,id,SessionState::Closed).await;

        for sql in [Sql::Script("COPY audit_copy FROM STDIN".into()),statement("COPY (SELECT 1) TO STDOUT",vec![])] {
            let id=manager.create_session(ProfileId::new()).unwrap();
            manager.connect(id,config()).await.unwrap();
            script_ok(&manager,id,"CREATE TEMP TABLE audit_copy(i int)").await;
            let (_,events)=collect(&manager,request(id,sql)).await;
            assert!(matches!(events.last(),Some(Event::Terminal(Outcome::Unknown(_)))));
            wait_state(&manager,id,SessionState::Closed).await;
        }
        manager.shutdown().await.unwrap();
    }).await.unwrap();
}
