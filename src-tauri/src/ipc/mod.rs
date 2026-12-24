mod input;
pub mod output;
mod preflight;

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Serialize;
use tauri::ipc::InvokeBody;

pub const MAX_REQUEST: usize = preflight::MESSAGE;

pub fn check_native_config(bytes: &[u8]) -> Result<(), PublicError> {
    preflight::check(bytes)
}

pub(crate) fn check_native_document(bytes: &[u8]) -> Result<(), PublicError> {
    preflight::check_document(bytes)
}

pub fn native_config(
    bytes: &[u8],
    profile: u64,
) -> Result<oxidex_core::PostgresConfig, PublicError> {
    check_native_config(bytes)?;
    match input::connect_config(bytes, profile)? {
        NativeConfig::Postgres(config) => Ok(config),
        NativeConfig::Mysql(_) => Err(PublicError::InvalidInput),
    }
}

pub enum NativeConfig {
    Postgres(oxidex_core::PostgresConfig),
    Mysql(oxidex_core::execution::MysqlConfig),
}

impl NativeConfig {
    pub fn read_only(&self) -> bool {
        match self {
            Self::Postgres(config) => config.read_only(),
            Self::Mysql(config) => config.endpoint.read_only(),
        }
    }

    pub fn mysql(&self) -> bool {
        matches!(self, Self::Mysql(_))
    }
}

pub fn native_driver_config(bytes: &[u8], profile: u64) -> Result<NativeConfig, PublicError> {
    check_native_config(bytes)?;
    input::connect_config(bytes, profile)
}

pub fn native_execution(
    bytes: &[u8],
    session: u64,
    core: oxidex_core::SessionId,
) -> Result<oxidex_core::execution::ExecutionRequest, PublicError> {
    preflight::check(bytes)?;
    input::execution(bytes, session, core)
}

/// A single synthetic fixture. The ID has no corresponding live session.
pub fn validate_probe(bytes: &[u8]) -> Result<(), PublicError> {
    preflight::check(bytes)?;
    if bytes.trim_ascii() != br#"{"close":{"sessionId":"2"}}"# {
        return Err(PublicError::Unauthorized);
    }
    input::validate(
        bytes,
        &Target::Session {
            session: NonZeroU64::new(2).unwrap(),
            active_query: None,
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PublicError {
    Unauthorized,
    RawRequired,
    LimitExceeded,
    InvalidInput,
    Busy,
    Unavailable,
    Authentication,
    ReadOnlyRoleRequired,
    CleanupUnconfirmed,
    Tls,
    Transport,
    Timeout,
    Shutdown,
    InvalidParameters,
    InvalidSql,
    Unsupported,
    Protocol,
    ServerRejected,
}

// Native evidence only. The renderer never supplies an owner, grant or ACL decision.
pub struct Caller<'a> {
    pub window: &'a str,
    pub webview: &'a str,
    pub origin: &'a tauri::Url,
    pub document: NonZeroU64,
    pub acl_allowed: bool,
}

pub struct Grant {
    pub owner: NonZeroU64,
    pub target: Target,
}

pub enum Target {
    Profile(NonZeroU64),
    Session {
        session: NonZeroU64,
        active_query: Option<NonZeroU64>,
    },
}

const CONCURRENT: usize = 4;

#[derive(Default)]
pub struct Ingress {
    active: AtomicUsize,
}

struct Permit<'a>(&'a AtomicUsize);

impl<'a> Permit<'a> {
    fn acquire(active: &'a AtomicUsize) -> Result<Self, PublicError> {
        let mut count = active.load(Ordering::Relaxed);
        loop {
            let next = count
                .checked_add(1)
                .filter(|&n| n <= CONCURRENT)
                .ok_or(PublicError::Busy)?;
            match active.compare_exchange_weak(count, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Ok(Self(active)),
                Err(actual) => count = actual,
            }
        }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Ingress {
    /// Validate only. No SessionManager handle, command handler or dispatch callback.
    pub fn inspect(
        &self,
        caller: &Caller<'_>,
        grant: Option<&Grant>,
        body: &InvokeBody,
    ) -> Result<(), PublicError> {
        let grant = grant.ok_or(PublicError::Unauthorized)?;
        let origin = if tauri::is_dev() {
            "http://127.0.0.1:5173"
        } else {
            "http://tauri.localhost"
        };
        if !caller.acl_allowed
            || caller.window != "main"
            || caller.webview != "main"
            || caller.origin.origin().ascii_serialization() != origin
            || caller.origin.scheme() != "http"
            || grant.owner != caller.document
        {
            return Err(PublicError::Unauthorized);
        }
        let InvokeBody::Raw(bytes) = body else {
            return Err(PublicError::RawRequired);
        };
        let _permit = Permit::acquire(&self.active)?;
        preflight::check(bytes)?;
        input::validate(bytes, &grant.target)
    }
}

#[cfg(test)]
mod tests;
