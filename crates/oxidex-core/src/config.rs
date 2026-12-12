use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;

use crate::error::ConfigError;

/// TLS policy for a future PostgreSQL connection.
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
    password: Option<String>,
    tls_policy: TlsPolicy,
    connect_timeout: Duration,
}

impl PostgresConfig {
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
        let mut host = host.into();
        if let Some(addr) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if addr.parse::<Ipv6Addr>().is_err() {
                return Err(ConfigError::InvalidHost);
            }
            host = addr.to_owned();
        } else if host.parse::<IpAddr>().is_err() && !is_hostname(&host) {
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
            tls_policy: TlsPolicy::default(),
            connect_timeout: Duration::from_secs(10),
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
        if timeout.is_zero() {
            return Err(ConfigError::InvalidConnectTimeout);
        }
        self.connect_timeout = timeout;
        Ok(self)
    }

    pub fn with_tls_policy(mut self, policy: TlsPolicy) -> Self {
        self.tls_policy = policy;
        self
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
    pub fn expose_password(&self) -> Option<&str> {
        self.password.as_deref()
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
    fn validates_endpoints_and_startup_fields_without_echoing_input() {
        for host in [
            "",
            " db",
            "postgres://db",
            "db:5432",
            "a..b",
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
        assert!(
            !format!("{invalid_port:?} {invalid_port} {invalid_timeout:?} {invalid_timeout}")
                .contains("secret-marker")
        );
    }
}
