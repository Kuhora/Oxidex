use super::*;
use crate::TlsPolicy;
use futures_util::FutureExt;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Barrier;
use tokio::task::{JoinSet, yield_now};
use tokio::time::{sleep, timeout};

const DEADLINE: Duration = Duration::from_secs(5);
const READY: &[u8] = b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I";
const SECRET: &str = "private-test-marker";

async fn listener() -> TcpListener {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap()
}

fn config(server: &TcpListener) -> PostgresConfig {
    PostgresConfig::new("127.0.0.1", "test", "test", Some(SECRET.into()))
        .unwrap()
        .with_port(server.local_addr().unwrap().port())
        .unwrap()
        .with_tls_policy(TlsPolicy::Disable)
}

async fn startup(server: &TcpListener) -> TcpStream {
    timeout(DEADLINE, async {
        let (mut socket, _) = server.accept().await.unwrap();
        let size = socket.read_u32().await.unwrap();
        assert!((8..1024).contains(&size));
        let mut bytes = vec![0; size as usize - 4];
        socket.read_exact(&mut bytes).await.unwrap();
        socket
    })
    .await
    .unwrap()
}

async fn open(manager: &SessionManager, id: SessionId, server: &TcpListener) -> TcpStream {
    let backend = async {
        let mut socket = startup(server).await;
        socket.write_all(READY).await.unwrap();
        socket
    };
    let (result, socket) = timeout(DEADLINE, async {
        tokio::join!(manager.connect(id, config(server)), backend)
    })
    .await
    .unwrap();
    result.unwrap();
    assert_eq!(manager.state(id), SessionState::Connected);
    socket
}

async fn wait_state(manager: &SessionManager, id: SessionId, target: SessionState) {
    timeout(DEADLINE, async {
        while manager.state(id) != target {
            yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn released(mut socket: TcpStream, graceful: bool) {
    let mut tail = Vec::new();
    timeout(DEADLINE, socket.read_to_end(&mut tail))
        .await
        .unwrap()
        .unwrap();
    if graceful {
        assert!(tail == b"X\0\0\0\x04");
    } else {
        assert!(tail.is_empty());
    }
}

fn operation(
    manager: &SessionManager,
    id: SessionId,
) -> Result<OwnedMutexGuard<Option<Client>>, SessionError> {
    manager.sessions.lock().unwrap()[&id].try_operation()
}

#[tokio::test]
async fn idle_sessions_are_unique_and_do_not_connect() {
    let server = listener().await;
    let profile = ProfileId::new();
    assert_ne!(profile, ProfileId::new());
    let manager = SessionManager::default();
    assert_eq!((manager.per_profile, manager.global), (5, 20));
    assert!(matches!(
        SessionManager::with_limits(0, 1),
        Err(SessionError::InvalidLimits)
    ));
    assert!(matches!(
        SessionManager::with_limits(1, 0),
        Err(SessionError::InvalidLimits)
    ));
    let a = manager.create_session(profile);
    let b = manager.create_session(profile);
    assert_ne!(a, b);
    assert_ne!(a, SessionManager::default().create_session(profile));
    assert_eq!(manager.state(a), SessionState::Disconnected);
    assert!(manager.sessions.lock().unwrap()[&a].active.is_none());
    assert!(
        timeout(Duration::from_millis(50), server.accept())
            .await
            .is_err()
    );
    manager.close(a).await.unwrap();
    assert_eq!(manager.state(a), SessionState::Closed);
    assert_eq!(
        manager.connect(a, config(&server)).await,
        Err(SessionError::Closed)
    );
    manager.close(b).await.unwrap();
}

#[tokio::test]
async fn same_session_is_exclusive_while_another_can_open_and_close() {
    let manager = SessionManager::default();
    let profile = ProfileId::new();
    let a = manager.create_session(profile);
    let b = manager.create_session(profile);
    let server = listener().await;
    let mut first = Box::pin(manager.connect(a, config(&server)));
    assert!(first.as_mut().now_or_never().is_none());
    let mut socket = startup(&server).await;
    assert_eq!(manager.state(a), SessionState::Connecting);
    assert_eq!(
        manager.connect(a, config(&server)).await,
        Err(SessionError::Busy)
    );
    let other = open(&manager, b, &server).await;
    let guard = operation(&manager, b).unwrap();
    assert!(matches!(operation(&manager, b), Err(SessionError::Busy)));
    socket.write_all(READY).await.unwrap();
    timeout(DEADLINE, first).await.unwrap().unwrap();
    assert_eq!(
        manager.connect(a, config(&server)).await,
        Err(SessionError::AlreadyConnected)
    );
    assert!(operation(&manager, a).unwrap().is_some());
    manager.close(a).await.unwrap();
    released(socket, true).await;
    assert_eq!(manager.state(b), SessionState::Connected);
    assert!(!guard.as_ref().unwrap().is_closed());
    drop(guard);
    manager.close(b).await.unwrap();
    released(other, true).await;
    assert!(
        timeout(Duration::from_millis(50), server.accept())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_reservations_enforce_both_limits() {
    for same_profile in [true, false] {
        let manager = Arc::new(SessionManager::with_limits(2, 3).unwrap());
        let profile = ProfileId::new();
        let server = listener().await;
        let barrier = Arc::new(Barrier::new(8));
        let mut tasks = JoinSet::new();
        let mut ids = Vec::new();
        for _ in 0..8 {
            let id = manager.create_session(if same_profile {
                profile
            } else {
                ProfileId::new()
            });
            ids.push(id);
            let manager = manager.clone();
            let barrier = barrier.clone();
            let config = config(&server);
            tasks.spawn(async move {
                barrier.wait().await;
                manager.connect(id, config).await
            });
        }
        let allowed = if same_profile { 2 } else { 3 };
        for _ in allowed..8 {
            let result = timeout(DEADLINE, tasks.join_next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(
                result,
                Err(if same_profile {
                    SessionError::ProfileLimit
                } else {
                    SessionError::GlobalLimit
                })
            );
        }
        let mut sockets = Vec::new();
        for _ in 0..allowed {
            sockets.push(startup(&server).await);
        }
        assert_eq!(
            ids.iter()
                .filter(|&&id| manager.state(id) == SessionState::Connecting)
                .count(),
            allowed
        );
        for id in ids {
            timeout(DEADLINE, manager.close(id)).await.unwrap().unwrap();
        }
        while let Some(result) = tasks.join_next().await {
            assert_eq!(result.unwrap(), Err(SessionError::Closed));
        }
        for socket in sockets {
            released(socket, false).await;
        }
    }
}

#[tokio::test]
async fn failed_authentication_and_driver_exit_release_capacity_without_retry() {
    let manager = SessionManager::with_limits(1, 1).unwrap();
    let profile = ProfileId::new();
    let a = manager.create_session(profile);
    let b = manager.create_session(profile);
    let server = listener().await;
    let reject = async {
        let mut socket = startup(&server).await;
        let body = format!("SFATAL\0C28P01\0M{SECRET}\0\0");
        socket.write_u8(b'E').await.unwrap();
        socket.write_u32(body.len() as u32 + 4).await.unwrap();
        socket.write_all(body.as_bytes()).await.unwrap();
        released(socket, false).await;
    };
    let (result, ()) = tokio::join!(manager.connect(a, config(&server)), reject);
    let error = result.unwrap_err();
    assert_eq!(
        error,
        SessionError::Connection(ConnectionError::Authentication)
    );
    assert!(!format!("{error:?} {error}").contains(SECRET));
    assert_eq!(manager.state(a), SessionState::Disconnected);
    let socket = open(&manager, b, &server).await;
    assert_eq!(
        manager.connect(a, config(&server)).await,
        Err(SessionError::ProfileLimit)
    );
    drop(socket);
    wait_state(&manager, b, SessionState::Disconnected).await;
    assert!(
        timeout(Duration::from_millis(100), server.accept())
            .await
            .is_err()
    );
    let socket = open(&manager, a, &server).await;
    manager.close(a).await.unwrap();
    released(socket, true).await;
    manager.close(b).await.unwrap();
}

#[tokio::test]
async fn cancelling_open_before_or_after_authentication_reclaims_the_slot() {
    let manager = SessionManager::with_limits(1, 1).unwrap();
    let profile = ProfileId::new();
    let a = manager.create_session(profile);
    let b = manager.create_session(profile);
    let server = listener().await;
    for authenticated in [false, true] {
        let mut opening = Box::pin(manager.connect(a, config(&server)));
        assert!(opening.as_mut().now_or_never().is_none());
        let mut socket = startup(&server).await;
        if authenticated {
            socket.write_all(READY).await.unwrap();
            let slot = manager.sessions.lock().unwrap()[&a].client.clone();
            assert!(timeout(DEADLINE, slot.lock()).await.unwrap().is_some());
        }
        drop(opening);
        // On this single-thread runtime the owner has not run cleanup yet.
        assert_eq!(
            manager.connect(b, config(&server)).await,
            Err(SessionError::ProfileLimit)
        );
        wait_state(&manager, a, SessionState::Disconnected).await;
        released(socket, authenticated).await;
    }
    let socket = open(&manager, b, &server).await;
    manager.close(b).await.unwrap();
    released(socket, true).await;
    manager.close(a).await.unwrap();
}

#[tokio::test]
async fn abandoned_launch_and_timed_out_startup_free_the_reservation() {
    let manager = SessionManager::with_limits(1, 1).unwrap();
    let id = manager.create_session(ProfileId::new());
    let server = listener().await;
    // Drop the request before the newly scheduled worker can start.
    assert!(
        manager
            .connect(id, config(&server))
            .now_or_never()
            .is_none()
    );
    wait_state(&manager, id, SessionState::Disconnected).await;
    assert!(
        timeout(Duration::from_millis(50), server.accept())
            .await
            .is_err()
    );
    let settings = config(&server)
        .with_connect_timeout(Duration::from_millis(300))
        .unwrap();
    let (result, socket) = tokio::join!(manager.connect(id, settings), startup(&server));
    assert_eq!(
        result,
        Err(SessionError::Connection(ConnectionError::Timeout))
    );
    assert_eq!(manager.state(id), SessionState::Disconnected);
    released(socket, false).await;
    let other = open(&manager, id, &server).await;
    manager.close(id).await.unwrap();
    released(other, true).await;
}

#[tokio::test]
async fn close_interrupts_an_unpolled_open_and_cannot_resurrect_the_session() {
    let server = listener().await;
    let manager = SessionManager::with_limits(1, 1).unwrap();
    let a = manager.create_session(ProfileId::new());
    let mut opening = Box::pin(manager.connect(a, config(&server)));
    assert!(opening.as_mut().now_or_never().is_none());
    let socket = startup(&server).await;
    timeout(DEADLINE, manager.close(a)).await.unwrap().unwrap();
    assert_eq!(opening.await, Err(SessionError::Closed));
    assert_eq!(manager.state(a), SessionState::Closed);
    released(socket, false).await;
    manager.close(a).await.unwrap();
}

#[tokio::test]
async fn cancelled_close_keeps_capacity_until_the_client_and_task_are_released() {
    let server = listener().await;
    let manager = SessionManager::with_limits(1, 1).unwrap();
    let a = manager.create_session(ProfileId::new());
    let b = manager.create_session(ProfileId::new());
    let socket = open(&manager, a, &server).await;
    let guard = operation(&manager, a).unwrap();
    assert!(manager.close(a).now_or_never().is_none());
    assert_eq!(manager.state(a), SessionState::Closing);
    assert!(matches!(operation(&manager, a), Err(SessionError::Closed)));
    yield_now().await;
    assert_eq!(
        manager.connect(b, config(&server)).await,
        Err(SessionError::GlobalLimit)
    );
    drop(guard);
    wait_state(&manager, a, SessionState::Closed).await;
    released(socket, true).await;
    let other = open(&manager, b, &server).await;
    let (one, two) = tokio::join!(manager.close(b), manager.close(b));
    one.unwrap();
    two.unwrap();
    released(other, true).await;
}

async fn backend(client: &Client) -> (i32, String) {
    let row = client
        .query_one(
            "SELECT pg_backend_pid(), current_setting('application_name')",
            &[],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1))
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_sessions() {
    let (port, ca, password) = crate::connection::tests::fixture_input();
    let config = || {
        PostgresConfig::new(
            "127.0.0.1",
            "oxidex_probe",
            "oxidex_probe",
            Some(password.to_string()),
        )
        .unwrap()
        .with_port(port)
        .unwrap()
        .with_private_ca_der(&ca)
        .unwrap()
    };
    let manager = SessionManager::with_limits(2, 2).unwrap();
    let profile = ProfileId::new();
    let a = manager.create_session(profile);
    let b = manager.create_session(profile);
    let observer = manager.create_session(profile);
    timeout(Duration::from_secs(40), async {
        let (first, second) =
            tokio::join!(manager.connect(a, config()), manager.connect(b, config()));
        first.unwrap();
        second.unwrap();
        let (pid_a, original_b) = {
            let one = operation(&manager, a).unwrap();
            let two = operation(&manager, b).unwrap();
            let first = one.as_ref().unwrap();
            let second = two.as_ref().unwrap();
            let before = backend(second).await;
            first
                .batch_execute("SET application_name = 'oxidex_session_a'")
                .await
                .unwrap();
            let (pid, name) = backend(first).await;
            assert_ne!(pid, before.0);
            assert_eq!(name, "oxidex_session_a");
            assert_ne!(name, before.1);
            assert_eq!(backend(second).await, before);
            (pid, before)
        };
        manager.close(a).await.unwrap();
        manager.connect(observer, config()).await.unwrap();
        {
            let other = operation(&manager, b).unwrap();
            assert_eq!(backend(other.as_ref().unwrap()).await, original_b);
        }
        manager.close(b).await.unwrap();
        {
            let guard = operation(&manager, observer).unwrap();
            let observer = guard.as_ref().unwrap();
            timeout(DEADLINE, async {
                while observer
                    .query_opt(
                        "SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid IN ($1, $2) LIMIT 1",
                        &[&pid_a, &original_b.0],
                    )
                    .await
                    .unwrap()
                    .is_some()
                {
                    sleep(Duration::from_millis(25)).await;
                }
            })
            .await
            .expect("closed session backends remained visible");
        }
        manager.close(observer).await.unwrap();
    })
    .await
    .expect("PostgreSQL session fixture timed out");
}
