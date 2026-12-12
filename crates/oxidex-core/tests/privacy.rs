//! A separate test process keeps its global trace logger out of the other fixtures.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use log::{LevelFilter, Log, Metadata, Record};
use oxidex_core::execution::{DriverLogFilter, ExecutionError, ExecutionRequest, RequestId, Sql};
use oxidex_core::{PostgresConfig, ProfileId, SessionManager, SessionState, TlsPolicy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const MARKER: &str = "oxidex-sensitive-marker";
static DRIVER_LOGGED: AtomicBool = AtomicBool::new(false);
static LEAK: AtomicBool = AtomicBool::new(false);

struct Probe;

impl Log for Probe {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if record.target().starts_with("tokio_postgres") {
            DRIVER_LOGGED.store(true, Ordering::Relaxed);
        }
        if record.args().to_string().contains(MARKER) {
            LEAK.store(true, Ordering::Relaxed);
        }
    }

    fn flush(&self) {}
}

#[tokio::test]
async fn startup_password_and_server_notice_stay_out_of_driver_logs() {
    log::set_logger(&Probe).unwrap();
    log::set_max_level(LevelFilter::Trace);
    let server = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let manager = SessionManager::default();
    let id = manager.create_session(ProfileId::new()).unwrap();
    // An existing, unfiltered logger cannot be silently replaced or trusted.
    assert_eq!(
        DriverLogFilter(None).install(),
        Err(ExecutionError::LoggingPolicy)
    );
    let request = ExecutionRequest {
        request_id: RequestId(std::num::NonZeroU64::MIN),
        session_id: id,
        sql: Sql::Script(MARKER.into()),
        options: Default::default(),
    };
    assert_eq!(
        manager
            .execute(request, |_| panic!("unexpected admission"))
            .await,
        Err(ExecutionError::LoggingPolicy)
    );
    let config = PostgresConfig::new("127.0.0.1", MARKER, MARKER, Some(MARKER.into()))
        .unwrap()
        .with_port(server.local_addr().unwrap().port())
        .unwrap()
        .with_tls_policy(TlsPolicy::Disable);

    let backend = async {
        let (mut socket, _) = server.accept().await.unwrap();
        let size = socket.read_u32().await.unwrap();
        assert!((8..1024).contains(&size));
        socket
            .read_exact(&mut vec![0; size as usize - 4])
            .await
            .unwrap();
        socket.write_all(b"R\0\0\0\x08\0\0\0\x03").await.unwrap();
        let mut password = vec![0; MARKER.len() + 6];
        socket.read_exact(&mut password).await.unwrap();
        assert!(password[0] == b'p' && password[5..].starts_with(MARKER.as_bytes()));
        socket
            .write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I")
            .await
            .unwrap();
        socket
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (opened, mut peer) = tokio::join!(manager.connect(id, config), backend);
        opened.unwrap();
        let body = format!("SNOTICE\0C00000\0M{MARKER}\0\0");
        peer.write_u8(b'N').await.unwrap();
        peer.write_u32(body.len() as u32 + 4).await.unwrap();
        peer.write_all(body.as_bytes()).await.unwrap();
        peer.shutdown().await.unwrap();
        while manager.state(id) != SessionState::Disconnected {
            tokio::task::yield_now().await;
        }
        manager.shutdown().await.unwrap();
    })
    .await
    .unwrap();
    assert!(
        DRIVER_LOGGED.load(Ordering::Relaxed),
        "driver logging was inactive"
    );
    assert!(!LEAK.load(Ordering::Relaxed));
}
