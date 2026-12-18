//! Desktop wire contracts. No command registration or database dispatch.
pub mod ipc;
pub mod protocol;
#[cfg(windows)]
pub mod supervisor;
