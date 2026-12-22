use super::*;
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::io::BufRead;
use std::net::Ipv4Addr;
use std::process::Command;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

const SECRET: &str = " test-only-e\u{301}🔑 ";
const DEADLINE: Duration = Duration::from_secs(5);
const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 4, 210, 22, 47];
const READY: &[u8] = b"R\0\0\0\x08\0\0\0\0S\0\0\0\x19client_encoding\0UTF8\0Z\0\0\0\x05I";
const TERMINATE: &[u8] = b"X\0\0\0\x04";

async fn endpoint() -> (TcpListener, PostgresConfig) {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let config = settings("127.0.0.1", server.local_addr().unwrap().port());
    (server, config)
}

fn settings(host: &str, port: u16) -> PostgresConfig {
    PostgresConfig::new(host, " Db 測試 ", " User 名 ", Some(SECRET.into()))
        .unwrap()
        .with_port(port)
        .unwrap()
}

pub(crate) async fn ssl_request(server: &TcpListener) -> TcpStream {
    let (mut socket, _) = server.accept().await.unwrap();
    let mut bytes = [0; 8];
    socket.read_exact(&mut bytes).await.unwrap();
    assert!(bytes == SSL_REQUEST);
    socket
}

async fn startup(socket: &mut (impl AsyncRead + Unpin)) {
    let size = socket.read_u32().await.unwrap();
    assert!((8..1024).contains(&size));
    let mut bytes = vec![0; size as usize - 4];
    socket.read_exact(&mut bytes).await.unwrap();
    let packet = std::str::from_utf8(&bytes).unwrap();
    assert!(packet.contains("\0user\0 User 名 \0"));
    assert!(packet.contains("\0database\0 Db 測試 \0"));
    assert!(!packet.contains(SECRET));
}

async fn no_retry(server: &TcpListener) {
    assert!(
        timeout(Duration::from_millis(100), server.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn tls_refusal_sends_only_ssl_request_and_closes() {
    let (server, config) = endpoint().await;
    let refuse = async {
        let mut socket = ssl_request(&server).await;
        socket.write_all(b"N").await.unwrap();
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    };
    let (result, ()) = timeout(DEADLINE, async {
        tokio::join!(PostgresConnection::connect(config), refuse)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), ConnectionError::Tls);
    no_retry(&server).await;
}

#[tokio::test]
async fn stalled_tls_and_authentication_time_out_and_release_socket() {
    for plaintext in [false, true] {
        let (server, mut config) = endpoint().await;
        config = config
            .with_connect_timeout(Duration::from_millis(300))
            .unwrap();
        if plaintext {
            config = config.with_tls_policy(TlsPolicy::Disable);
        }
        let stall = async {
            let mut socket = if plaintext {
                let (mut socket, _) = server.accept().await.unwrap();
                startup(&mut socket).await;
                socket
            } else {
                ssl_request(&server).await
            };
            assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
        };
        let (result, ()) = timeout(DEADLINE, async {
            tokio::join!(PostgresConnection::connect(config), stall)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err(), ConnectionError::Timeout);
        no_retry(&server).await;
    }
}

#[tokio::test]
async fn explicit_plaintext_authenticates_then_closes_or_aborts_on_drop() {
    for graceful in [true, false] {
        let (server, config) = endpoint().await;
        let client = async {
            let connection =
                PostgresConnection::connect(config.with_tls_policy(TlsPolicy::Disable))
                    .await
                    .unwrap();
            assert!(!format!("{connection:?}").contains(SECRET));
            let task = connection.task.abort_handle();
            if graceful {
                connection.close().await.unwrap();
                assert!(task.is_finished());
            } else {
                drop(connection);
                while !task.is_finished() {
                    tokio::task::yield_now().await;
                }
            }
        };
        let backend = async {
            let (mut socket, _) = server.accept().await.unwrap();
            startup(&mut socket).await;
            socket.write_all(b"R\0\0\0\x08\0\0\0\x03").await.unwrap();
            assert_eq!(socket.read_u8().await.unwrap(), b'p');
            assert_eq!(socket.read_u32().await.unwrap() as usize, SECRET.len() + 5);
            let mut password = vec![0; SECRET.len() + 1];
            socket.read_exact(&mut password).await.unwrap();
            assert!(password.strip_suffix(&[0]) == Some(SECRET.as_bytes()));
            socket.write_all(READY).await.unwrap();
            let mut trailing = Vec::new();
            socket.read_to_end(&mut trailing).await.unwrap();
            if graceful {
                assert!(trailing == TERMINATE);
            }
        };
        timeout(DEADLINE, async { tokio::join!(client, backend) })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn missing_password_does_not_send_an_empty_password() {
    let (server, _) = endpoint().await;
    let config = PostgresConfig::new("127.0.0.1", " Db 測試 ", " User 名 ", None)
        .unwrap()
        .with_port(server.local_addr().unwrap().port())
        .unwrap()
        .with_tls_policy(TlsPolicy::Disable);
    let challenge = async {
        let (mut socket, _) = server.accept().await.unwrap();
        startup(&mut socket).await;
        socket.write_all(b"R\0\0\0\x08\0\0\0\x03").await.unwrap();
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    };
    let (result, ()) = timeout(DEADLINE, async {
        tokio::join!(PostgresConnection::connect(config), challenge)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), ConnectionError::Authentication);
}

#[tokio::test]
async fn sqlstate_and_transport_errors_discard_server_input() {
    for (code, expected) in [
        ("28P01", ConnectionError::Authentication),
        ("3D000", ConnectionError::Connection),
        ("", ConnectionError::Transport),
    ] {
        let (server, config) = endpoint().await;
        let reject = async {
            let (mut socket, _) = server.accept().await.unwrap();
            startup(&mut socket).await;
            if !code.is_empty() {
                let body = format!("SFATAL\0C{code}\0M{SECRET}\0\0");
                socket.write_u8(b'E').await.unwrap();
                socket.write_u32(body.len() as u32 + 4).await.unwrap();
                socket.write_all(body.as_bytes()).await.unwrap();
                assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
            }
        };
        let (result, ()) = timeout(DEADLINE, async {
            tokio::join!(
                PostgresConnection::connect(config.with_tls_policy(TlsPolicy::Disable)),
                reject
            )
        })
        .await
        .unwrap();
        let error = result.unwrap_err();
        assert_eq!(error, expected);
        assert!(error.source().is_none());
        assert!(!format!("{error:?} {error}").contains(SECRET));
        no_retry(&server).await;
    }
}

pub(crate) fn ephemeral_server() -> (TlsAcceptor, CertificateDer<'static>) {
    // A fresh self-signed endpoint acts as its own explicit anchor in this wire test.
    let output = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-days",
            "1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1",
            "-keyout",
            "-",
            "-out",
            "-",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let cert = CertificateDer::from_pem_slice(&output.stdout).unwrap();
    let key = PrivateKeyDer::from_pem_slice(&output.stdout).unwrap();
    let tls = ServerConfig::builder_with_provider(crypto_provider().into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(std::sync::Arc::new(tls));
    (acceptor, cert)
}

#[tokio::test]
#[ignore = "requires OpenSSL 3 on PATH"]
async fn ephemeral_tls_identity_and_trust() {
    let (acceptor, cert) = ephemeral_server();
    let (_, unrelated) = ephemeral_server();
    for (host, trust, valid) in [
        ("127.0.0.1", true, true),
        ("[::1]", true, true),
        ("localhost.", true, true),
        ("localhost", false, false),
        ("localhost", true, false),
        ("wrong.invalid", true, false),
        ("127.0.0.2", true, false),
    ] {
        let (server, _) = endpoint().await;
        let mut config = settings(host, server.local_addr().unwrap().port());
        if trust {
            let root = if host == "localhost" {
                &unrelated
            } else {
                &cert
            };
            config = config.with_private_ca_der(root).unwrap();
        }
        let client = async {
            // Pin the test endpoint independently of the identity under test.
            let result = ConnectionParts::connect_at(
                config,
                Ipv4Addr::LOCALHOST.into(),
                Instant::now() + DEADLINE,
            )
            .await
            .map(PostgresConnection::spawn);
            if valid {
                result.unwrap().close().await.unwrap();
            } else {
                assert_eq!(result.unwrap_err(), ConnectionError::Tls);
            }
        };
        let backend = async {
            let mut socket = ssl_request(&server).await;
            socket.write_all(b"S").await.unwrap();
            let handshake = acceptor.accept(socket).await;
            if valid {
                let mut tls = handshake.unwrap();
                startup(&mut tls).await;
                tls.write_all(READY).await.unwrap();
                tls.flush().await.unwrap();
                let mut bytes = [0; 5];
                tls.read_exact(&mut bytes).await.unwrap();
                assert!(bytes == TERMINATE);
            } else {
                assert!(handshake.is_err());
            }
        };
        timeout(DEADLINE, async { tokio::join!(client, backend) })
            .await
            .unwrap();
        no_retry(&server).await;
    }
    let (_, config) = endpoint().await;
    let conflict = config
        .with_private_ca_der(&cert)
        .unwrap()
        .with_tls_policy(TlsPolicy::Disable);
    assert_eq!(
        PostgresConnection::connect(conflict).await.unwrap_err(),
        ConnectionError::Tls
    );
}

pub(crate) fn fixture_input() -> (u16, Vec<u8>, zeroize::Zeroizing<String>) {
    let mut input = io::stdin().lock().lines();
    let port: u16 = input.next().unwrap().unwrap().parse().unwrap();
    assert_ne!(port, 5433);
    let ca = std::fs::read(input.next().unwrap().unwrap()).unwrap();
    let password = zeroize::Zeroizing::new(input.next().unwrap().unwrap());
    assert!(!password.is_empty());
    (port, ca, password)
}

// Observe session shutdown independently of the manager under test.
pub(crate) fn observer_client(connection: &PostgresConnection) -> &Client {
    connection.client.as_ref().unwrap()
}

#[tokio::test]
#[ignore = "run via experiments/postgres-validation.ps1 -Core"]
async fn postgres_17_fixture() {
    let (port, ca, password) = fixture_input();
    let config = |host: &str, password: String| {
        PostgresConfig::new(host, "oxidex_probe", "oxidex_probe", Some(password))
            .unwrap()
            .with_port(port)
            .unwrap()
    };
    let tls =
        |host: &str, password: String| config(host, password).with_private_ca_der(&ca).unwrap();
    let connection = PostgresConnection::connect(tls("127.0.0.1", password.to_string()))
        .await
        .unwrap();
    connection.close().await.unwrap();
    let invalid = tls("127.0.0.1", format!("{}-invalid", password.as_str()));
    assert_eq!(
        PostgresConnection::connect(invalid).await.unwrap_err(),
        ConnectionError::Authentication
    );
    let unknown = config("127.0.0.1", password.to_string());
    assert_eq!(
        PostgresConnection::connect(unknown).await.unwrap_err(),
        ConnectionError::Tls
    );
    let wrong = tls("wrong.invalid", password.to_string());
    let result = timeout(
        DEADLINE,
        ConnectionParts::connect_at(wrong, Ipv4Addr::LOCALHOST.into(), Instant::now() + DEADLINE),
    )
    .await
    .unwrap()
    .map(PostgresConnection::spawn);
    assert_eq!(result.unwrap_err(), ConnectionError::Tls);
    let plaintext = config("127.0.0.1", password.to_string()).with_tls_policy(TlsPolicy::Disable);
    PostgresConnection::connect(plaintext)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
}
