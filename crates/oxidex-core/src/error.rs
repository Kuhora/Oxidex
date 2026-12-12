use thiserror::Error;

/// Validation errors for PostgreSQL connection settings.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("host must be a hostname or an IP address")]
    InvalidHost,
    #[error("port must be greater than zero")]
    InvalidPort,
    #[error("database must be nonempty and contain no NUL characters")]
    InvalidDatabase,
    #[error("username must be nonempty and contain no NUL characters")]
    InvalidUsername,
    #[error("password must contain no NUL characters")]
    InvalidPassword,
    #[error("invalid private trust anchor")]
    InvalidCa,
    #[error("connection timeout must be positive and representable")]
    InvalidConnectTimeout,
}

/// Connection failures never retain the server response or the driver error.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConnectionError {
    #[error("PostgreSQL authentication failed")]
    Authentication,
    #[error("PostgreSQL TLS negotiation or verification failed")]
    Tls,
    #[error("PostgreSQL connection timed out")]
    Timeout,
    #[error("PostgreSQL transport failed")]
    Transport,
    #[error("PostgreSQL connection failed")]
    Connection,
    #[error("PostgreSQL connection did not shut down cleanly")]
    Shutdown,
}
