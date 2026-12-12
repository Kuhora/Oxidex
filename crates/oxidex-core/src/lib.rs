//! Desktop-independent Rust core for Oxidex.
//!
//! The experimental PostgreSQL workflow lives in the `postgres_poc` example.

mod config;
mod connection;
mod error;

pub use config::{PostgresConfig, TlsPolicy};
pub use connection::PostgresConnection;
pub use error::{ConfigError, ConnectionError};
