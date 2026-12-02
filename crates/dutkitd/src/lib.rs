//! Daemon runtime building blocks. No listening transport or service installation.
pub mod api;
pub mod auth;
pub mod auth_file;
mod http_auth;
pub mod inventory;
pub mod operator_policy;
#[cfg(target_os = "linux")]
pub mod operator_socket;
pub mod protected_file;
#[cfg(target_os = "linux")]
pub mod runtime_dir;
#[cfg(target_os = "linux")]
pub mod server;
#[cfg(target_os = "linux")]
pub mod startup;
pub mod worker;
