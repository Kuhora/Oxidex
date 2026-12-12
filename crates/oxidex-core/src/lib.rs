//! Desktop-independent Rust core for Oxidex.
//!
//! The experimental PostgreSQL workflow lives in the `postgres_poc` example.

mod config;
mod error;

pub use config::{PostgresConfig, TlsPolicy};
pub use error::ConfigError;
