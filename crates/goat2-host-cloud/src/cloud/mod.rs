//! What every provider shares: accounts, repository access, sessions, addresses and redaction.

mod dispatch;
pub mod lifecycle;
pub mod net;
pub mod preflight;
pub mod record;
mod redact;
pub mod repos;
pub mod sessions;
mod timeline;
pub mod turns;
pub mod urls;

pub use crate::drivers;
pub use dispatch::CloudRuntimeDispatch;

#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod preflight_tests;
