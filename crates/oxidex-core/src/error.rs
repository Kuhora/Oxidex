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
    #[error("connection timeout must be greater than zero")]
    InvalidConnectTimeout,
}
