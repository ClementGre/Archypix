pub mod hash;
pub mod job;
pub mod jpeg;
pub mod mime;
pub mod secrets;
pub mod serde_utils;
pub mod transfer;
pub mod version;

// ── Feature 23 shared modules (feature-gated so lean consumers like the worker opt in) ──────────
#[cfg(feature = "auth")]
pub mod auth;
#[cfg(feature = "backend-key")]
pub mod backend_key;
#[cfg(feature = "client-ip")]
pub mod client_ip;
#[cfg(feature = "error")]
pub mod error;
#[cfg(feature = "ip-net")]
mod ip_net;
#[cfg(feature = "net-guard")]
pub mod net_guard;
#[cfg(feature = "password")]
pub mod password;
#[cfg(feature = "registration")]
pub mod registration;
#[cfg(feature = "routine")]
pub mod routine;
#[cfg(feature = "settings")]
pub mod settings;
