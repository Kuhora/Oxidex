//! Desktop-independent Rust core for Oxidex.
//!
//! The experimental PostgreSQL workflow lives in the `postgres_poc` example.

mod config;
mod connection;
mod error;
pub mod execution;
mod session;

pub use config::{PostgresConfig, TlsPolicy};
pub use connection::PostgresConnection;
pub use error::{ConfigError, ConnectionError, SessionError};
pub use session::{ProfileId, SessionId, SessionManager, SessionState};
