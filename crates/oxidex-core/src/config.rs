use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::time::{Duration, Instant};

use rustls::{RootCertStore, pki_types::ServerName};
use zeroize::Zeroizing;

use crate::error::ConfigError;

/// TLS policy for a PostgreSQL connection.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TlsPolicy {
    /// Require encryption and verify the certificate chain and server identity.
    #[default]
    VerifyFull,
    /// Explicitly allow a plaintext connection.
    Disable,
}

/// Validated PostgreSQL endpoint and authentication settings.
pub struct PostgresConfig {
    host: String,
    port: u16,
    database: String,
    username: String,
    password: Option<Zeroizing<String>>,
    private_roots: Option<RootCertStore>,
    tls_policy: TlsPolicy,
    connect_timeout: Duration,
    backend_frame_limit: usize,
    read_only: bool,
    catalog_session: bool,
}

impl PostgresConfig {
    /// Maximum size of a single decrypted backend message, tag and length included.
    pub const MAX_BACKEND_FRAME: usize = 4 * 1024 * 1024;

    /// Lower the frame ceiling for this connection, including startup and authentication.
    pub fn with_backend_frame_limit(mut self, bytes: usize) -> Result<Self, ConfigError> {
        if !(64 * 1024..=Self::MAX_BACKEND_FRAME).contains(&bytes) {
            return Err(ConfigError::InvalidFrameLimit);
        }
        self.backend_frame_limit = bytes;
        Ok(self)
    }

    pub fn backend_frame_limit(&self) -> usize {
        self.backend_frame_limit
    }

    /// Takes ownership of the settings and optional password.
    ///
    /// Hostnames use ASCII DNS form, including A-labels for international names.
    /// IPv6 may be bare or bracketed. Brackets are removed from IPv6 hosts.
    /// Database, username, and password bytes are preserved.
    pub fn new(
        host: impl Into<String>,
        database: impl Into<String>,
        username: impl Into<String>,
        password: Option<String>,
    ) -> Result<Self, ConfigError> {
        let password = password.map(Zeroizing::new);
        let mut host = host.into();
        if let Some(addr) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if addr.parse::<Ipv6Addr>().is_err() {
                return Err(ConfigError::InvalidHost);
            }
            host = addr.to_owned();
        } else if host.parse::<IpAddr>().is_err()
            && (!is_hostname(&host) || ServerName::try_from(host.as_str()).is_err())
        {
            return Err(ConfigError::InvalidHost);
        }

        let database = database.into();
        if database.is_empty() || database.contains('\0') {
            return Err(ConfigError::InvalidDatabase);
        }
        let username = username.into();
        if username.is_empty() || username.contains('\0') {
            return Err(ConfigError::InvalidUsername);
        }
        if password.as_ref().is_some_and(|value| value.contains('\0')) {
            return Err(ConfigError::InvalidPassword);
        }

        Ok(Self {
            host,
            port: 5432,
            database,
            username,
            password,
            private_roots: None,
            tls_policy: TlsPolicy::default(),
            connect_timeout: Duration::from_secs(10),
            backend_frame_limit: Self::MAX_BACKEND_FRAME,
            read_only: false,
            catalog_session: false,
        })
    }

    pub fn with_port(mut self, port: u16) -> Result<Self, ConfigError> {
        if port == 0 {
            return Err(ConfigError::InvalidPort);
        }
        self.port = port;
        Ok(self)
    }

    pub fn with_connect_timeout(mut self, timeout: Duration) -> Result<Self, ConfigError> {
        if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
            return Err(ConfigError::InvalidConnectTimeout);
        }
        self.connect_timeout = timeout;
        Ok(self)
    }

    pub fn with_tls_policy(mut self, policy: TlsPolicy) -> Self {
        self.tls_policy = policy;
        self
    }

    /// Opt in to a restricted login and PostgreSQL's read-only transaction default.
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn for_catalog(mut self) -> Self {
        self.catalog_session = true;
        self
    }

    pub(crate) fn read_only_transactions(&self) -> bool {
        self.read_only || self.catalog_session
    }

    /// Trust only this DER-encoded authority for this connection.
    /// A private trust anchor cannot be combined with plaintext.
    pub fn with_private_ca_der(mut self, certificate: &[u8]) -> Result<Self, ConfigError> {
        let mut roots = RootCertStore::empty();
        roots
            .add(certificate.into())
            .map_err(|_| ConfigError::InvalidCa)?;
        self.private_roots = Some(roots);
        Ok(self)
    }

    pub(crate) fn take_private_roots(&mut self) -> Option<RootCertStore> {
        self.private_roots.take()
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    /// Borrows the password for authentication. Keep it out of logs and storage.
    pub(crate) fn expose_password(&self) -> Option<&str> {
        self.password.as_deref().map(String::as_str)
    }

    pub fn tls_policy(&self) -> TlsPolicy {
        self.tls_policy
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }
}

impl fmt::Debug for PostgresConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresConfig")
            .field("port", &self.port)
            .field("tls_policy", &self.tls_policy)
            .field("connect_timeout", &self.connect_timeout)
            .finish_non_exhaustive()
    }
}

fn is_hostname(host: &str) -> bool {
    let hostname = host.strip_suffix('.').unwrap_or(host);
    hostname.len() <= 253
        && hostname.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_postgresql_port_ten_seconds_and_full_tls_verification() {
        let config = PostgresConfig::new("localhost", "app", "user", None).unwrap();
        assert_eq!(config.port(), 5432);
        assert_eq!(config.connect_timeout(), Duration::from_secs(10));
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        assert_eq!(config.expose_password(), None);
    }

    #[test]
    fn accepts_network_hosts_and_preserves_postgres_values() {
        for host in [
            "localhost",
            "db.example.",
            "127.0.0.1",
            "2001:db8::1",
            "[::1]",
        ] {
            let config = PostgresConfig::new(
                host,
                " Db = 測試 ",
                " User' / 名 ",
                Some(" Pä$;=/\\\n ".into()),
            )
            .unwrap();
            assert_eq!(config.host(), host.trim_matches(['[', ']']));
            assert_eq!(config.database(), " Db = 測試 ");
            assert_eq!(config.username(), " User' / 名 ");
            assert!(config.expose_password() == Some(" Pä$;=/\\\n "));
        }
        let config = PostgresConfig::new("localhost", " ", " ", Some(String::new())).unwrap();
        assert_eq!(config.expose_password(), Some(""));
    }

    #[test]
    fn preserves_distinct_unicode_sequences_and_tls_identities() {
        let db = " \u{00e9} ";
        let user = " e\u{301} ";
        let secret = " \u{1f510}e\u{301}\t ";
        let config = PostgresConfig::new("db.example.", db, user, Some(secret.into())).unwrap();
        assert_eq!(config.database(), db);
        assert_eq!(config.username(), user);
        assert!(config.expose_password() == Some(secret));
        assert_eq!(
            ServerName::try_from(config.host()).unwrap().to_str(),
            "db.example"
        );
        for host in ["127.0.0.1", "[::1]", "2001:db8::1"] {
            let config = PostgresConfig::new(host, db, user, None).unwrap();
            assert!(matches!(
                ServerName::try_from(config.host()),
                Ok(ServerName::IpAddress(_))
            ));
        }
    }

    #[test]
    fn validates_endpoints_and_startup_fields_without_echoing_input() {
        for host in [
            "",
            " db",
            "postgres://db",
            "db:5432",
            "a..b",
            "127.0.0.999",
            "db.123.",
            "[localhost]",
            "db\0",
        ] {
            let error = PostgresConfig::new(host, "app", "user", None).unwrap_err();
            assert_eq!(error, ConfigError::InvalidHost);
        }
        for database in ["", "app\0"] {
            assert_eq!(
                PostgresConfig::new("db", database, "user", None).unwrap_err(),
                ConfigError::InvalidDatabase
            );
        }
        for username in ["", "user\0"] {
            assert_eq!(
                PostgresConfig::new("db", "app", username, None).unwrap_err(),
                ConfigError::InvalidUsername
            );
        }
        let error =
            PostgresConfig::new("db", "app", "user", Some("secret-marker\0".into())).unwrap_err();
        assert_eq!(error, ConfigError::InvalidPassword);
        assert!(!format!("{error:?} {error}").contains("secret-marker"));
        assert!(std::error::Error::source(&error).is_none());
    }

    #[test]
    fn validates_overrides_and_keeps_credentials_out_of_debug_and_errors() {
        let create =
            || PostgresConfig::new("db", "app", "user", Some("secret-marker".into())).unwrap();
        let config = create()
            .with_port(5433)
            .unwrap()
            .with_connect_timeout(Duration::from_millis(500))
            .unwrap()
            .with_tls_policy(TlsPolicy::Disable);
        assert_eq!(config.port(), 5433);
        assert_eq!(config.connect_timeout(), Duration::from_millis(500));
        assert_eq!(config.tls_policy(), TlsPolicy::Disable);
        assert!(!format!("{config:?} {config:#?}").contains("secret-marker"));
        let invalid_port = create().with_port(0).unwrap_err();
        let invalid_timeout = create().with_connect_timeout(Duration::ZERO).unwrap_err();
        assert_eq!(invalid_port, ConfigError::InvalidPort);
        assert_eq!(invalid_timeout, ConfigError::InvalidConnectTimeout);
        assert_eq!(
            create().with_connect_timeout(Duration::MAX).unwrap_err(),
            ConfigError::InvalidConnectTimeout
        );
        assert_eq!(
            create().with_private_ca_der(b"secret-marker").unwrap_err(),
            ConfigError::InvalidCa
        );
        assert!(
            !format!("{invalid_port:?} {invalid_port} {invalid_timeout:?} {invalid_timeout}")
                .contains("secret-marker")
        );
    }
}
