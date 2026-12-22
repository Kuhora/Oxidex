use thiserror::Error;

/// Validation errors for PostgreSQL connection settings.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("backend frame limit must be between 64 KiB and 4 MiB")]
    InvalidFrameLimit,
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
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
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
    #[error("PostgreSQL read-only mode requires a restricted login")]
    ReadOnlyRole,
    #[error("PostgreSQL connection did not shut down cleanly")]
    Shutdown,
}

/// Failures at the logical session boundary. No credentials or driver details.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SessionError {
    #[error("session manager is shutting down")]
    ShuttingDown,
    #[error("session connection requires a running Tokio runtime")]
    RuntimeUnavailable,
    #[error("connection limits must be positive")]
    InvalidLimits,
    #[error("profile connection limit reached")]
    ProfileLimit,
    #[error("global connection limit reached")]
    GlobalLimit,
    #[error("session is closing or closed")]
    Closed,
    #[error("session is busy")]
    Busy,
    #[error("session is already connected")]
    AlreadyConnected,
    #[error(transparent)]
    Connection(#[from] ConnectionError),
}
