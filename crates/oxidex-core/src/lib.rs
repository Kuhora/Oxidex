//! Desktop-independent Rust core for Oxidex.
//!
//! The experimental PostgreSQL workflow lives in the `postgres_poc` example.

mod config;
mod connection;
pub mod driver;
mod error;
pub mod execution;
pub mod mongo;
mod session;

pub use config::{PostgresConfig, TlsPolicy};
pub use connection::PostgresConnection;
pub use error::{ConfigError, ConnectionError, SessionError};
pub use session::{ProfileId, SessionId, SessionManager, SessionState};
