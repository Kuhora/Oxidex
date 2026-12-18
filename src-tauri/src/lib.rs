//! Desktop wire contracts. No command registration or database dispatch.
#[cfg(windows)]
pub mod desktop;
pub mod ipc;
pub mod protocol;
#[cfg(windows)]
pub mod supervisor;
