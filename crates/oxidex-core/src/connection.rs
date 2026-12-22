use std::error::Error;
use std::future::poll_fn;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;
use std::{fmt, io};

use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::lookup_host;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_postgres::{Client, Config, Connection, NoTls, Socket, config::SslMode};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::{ConnectionError, PostgresConfig, TlsPolicy};

// In 0.7.19 CancelToken owns the connected IP, port, original hostname
// and SSL mode. Keep the exact verifier (including any private roots).
pub(crate) enum CancelTransport {
    Verified(MakeRustlsConnect),
    Plaintext,
}

impl CancelTransport {
    pub(crate) async fn send(&self, client: &Client) -> Result<(), ()> {
        let token = client.cancel_token();
        match self {
            Self::Verified(tls) => token.cancel_query(tls.clone()).await,
            Self::Plaintext => token.cancel_query(NoTls).await,
        }
        .map_err(|_| ())
    }
}

/// Managed sessions poll the I/O future directly so it cannot outlive the owner.
pub(crate) struct ConnectionParts {
    pub(crate) encoding_changed: Arc<AtomicBool>,
    pub(crate) client: Client,
    pub(crate) transport: CancelTransport,
    pub(crate) io: Pin<Box<dyn Future<Output = Result<(), ConnectionError>> + Send>>,
}

/// Owns one authenticated client and its I/O task. Prefer explicit shutdown.
#[must_use = "dropping the connection aborts its I/O task"]
pub struct PostgresConnection {
    client: Option<Client>,
    task: JoinHandle<Result<(), ConnectionError>>,
}

impl ConnectionParts {
    pub(crate) async fn connect(config: PostgresConfig) -> Result<Self, ConnectionError> {
        let deadline = Instant::now()
            .checked_add(config.connect_timeout())
            .ok_or(ConnectionError::Timeout)?;
        let attempt = async move {
            // The driver's host loop would retry even after authentication or TLS failure.
            let address = lookup_host((config.host(), config.port()))
                .await
                .map_err(|_| ConnectionError::Transport)?
                .next()
                .ok_or(ConnectionError::Transport)?;
            Self::connect_at(config, address.ip(), deadline).await
        };
        timeout_at(deadline, attempt)
            .await
            .map_err(|_| ConnectionError::Timeout)?
    }

    async fn connect_at(
        mut config: PostgresConfig,
        address: IpAddr,
        deadline: Instant,
    ) -> Result<Self, ConnectionError> {
        let policy = config.tls_policy();
        let read_only = config.read_only();
        let roots = config.take_private_roots();
        let mut driver = Config::new();
        driver
            .backend_frame_limit(config.backend_frame_limit())
            .host(config.host())
            .hostaddr(address)
            .port(config.port())
            .dbname(config.database())
            .user(config.username());
        if let Some(password) = config.expose_password() {
            driver.password(password);
        }
        if config.read_only_transactions() {
            driver.options("-c default_transaction_read_only=on -c search_path=pg_catalog,public");
        }
        let missing_password = driver.get_password().is_none();
        // Config::password copied the bytes. Release our copy before the first await.
        drop(config);
        let mut parts = match policy {
            TlsPolicy::VerifyFull => {
                let tls = tls_connector(roots)?;
                let (client, io) = driver
                    .ssl_mode(SslMode::Require)
                    .connect(tls.clone())
                    .await
                    .map_err(|error| classify(error, missing_password))?;
                Self::start(client, io, deadline, CancelTransport::Verified(tls))
            }
            TlsPolicy::Disable => {
                if roots.is_some() {
                    return Err(ConnectionError::Tls);
                }
                let (client, io) = driver
                    .ssl_mode(SslMode::Disable)
                    .connect(NoTls)
                    .await
                    .map_err(|error| classify(error, missing_password))?;
                Self::start(client, io, deadline, CancelTransport::Plaintext)
            }
        }?;
        if read_only {
            parts.verify_read_only_role().await?;
        }
        Ok(parts)
    }

    async fn verify_read_only_role(&mut self) -> Result<(), ConnectionError> {
        let query = self
            .client
            .query_one(include_str!("connection/read_only_role.sql"), &[]);
        let row = tokio::select! {
            result = query => result.map_err(|_| ConnectionError::ReadOnlyRole)?,
            result = &mut self.io => return result.and(Err(ConnectionError::Transport)),
        };
        if row.len() == 9
            && (0..row.len()).all(|index| matches!(row.try_get::<_, bool>(index), Ok(true)))
        {
            Ok(())
        } else {
            Err(ConnectionError::ReadOnlyRole)
        }
    }

    fn start<S>(
        client: Client,
        mut connection: Connection<Socket, S>,
        deadline: Instant,
        transport: CancelTransport,
    ) -> Result<Self, ConnectionError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        // A synchronous startup poll can overrun the deadline.
        if Instant::now() >= deadline {
            return Err(ConnectionError::Timeout);
        }
        if connection.parameter("client_encoding") != Some("UTF8") {
            return Err(ConnectionError::Connection);
        }
        let encoding_changed = connection.non_utf8_seen();
        let io = Box::pin(async move {
            // The driver's Future implementation logs server notices verbatim.
            while let Some(message) = poll_fn(|cx| connection.poll_message(cx)).await {
                message.map_err(|error| classify(error, false))?;
            }
            Ok(())
        });
        Ok(Self {
            client,
            io,
            transport,
            encoding_changed,
        })
    }
}

impl PostgresConnection {
    /// Attempt one address under one deadline on a Tokio runtime with I/O and time enabled.
    pub async fn connect(config: PostgresConfig) -> Result<Self, ConnectionError> {
        ConnectionParts::connect(config).await.map(Self::spawn)
    }

    fn spawn(parts: ConnectionParts) -> Self {
        Self {
            client: Some(parts.client),
            task: tokio::spawn(parts.io),
        }
    }

    /// Release the client and join its task, aborting it if graceful shutdown stalls.
    pub async fn close(mut self) -> Result<(), ConnectionError> {
        drop(self.client.take());
        match timeout(Duration::from_secs(5), &mut self.task).await {
            Ok(result) => result.map_err(|_| ConnectionError::Shutdown)?,
            Err(_) => {
                self.task.abort();
                let _ = (&mut self.task).await;
                Err(ConnectionError::Shutdown)
            }
        }
    }
}

impl Drop for PostgresConnection {
    fn drop(&mut self) {
        // Includes cancellation of close() while it is waiting for the task.
        self.task.abort();
    }
}

impl fmt::Debug for PostgresConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresConnection").finish_non_exhaustive()
    }
}

fn crypto_provider() -> rustls::crypto::CryptoProvider {
    #[expect(
        deprecated,
        reason = "Validated ring provider lacks post-quantum key exchange"
    )]
    rustls::crypto::ring::default_provider()
}

fn tls_connector(roots: Option<RootCertStore>) -> Result<MakeRustlsConnect, ConnectionError> {
    let roots = roots.unwrap_or_else(|| RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    });
    let tls = ClientConfig::builder_with_provider(crypto_provider().into())
        .with_safe_default_protocol_versions()
        .map_err(|_| ConnectionError::Tls)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(MakeRustlsConnect::new(tls))
}

fn classify(error: tokio_postgres::Error, missing_password: bool) -> ConnectionError {
    if let Some(code) = error.code() {
        return if code.code().starts_with("28") {
            ConnectionError::Authentication
        } else {
            ConnectionError::Connection
        };
    }
    if error.is_closed() {
        return ConnectionError::Transport;
    }
    if let Some(io) = error
        .source()
        .and_then(|cause| cause.downcast_ref::<io::Error>())
    {
        if io
            .get_ref()
            .is_some_and(|cause| cause.is::<rustls::Error>())
        {
            return ConnectionError::Tls;
        }
        return match io.kind() {
            io::ErrorKind::TimedOut => ConnectionError::Timeout,
            _ => ConnectionError::Transport,
        };
    }
    // 0.7.19 keeps Kind private. These fixed outer labels cover SSL refusal,
    // unsupported auth and a missing password during startup. Never forward the cause.
    match error.to_string().as_str() {
        "error performing TLS handshake" => ConnectionError::Tls,
        "authentication error" => ConnectionError::Authentication,
        "invalid configuration" if missing_password => ConnectionError::Authentication,
        _ => ConnectionError::Connection,
    }
}

#[cfg(test)]
pub(crate) mod tests;
