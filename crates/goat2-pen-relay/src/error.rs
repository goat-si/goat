//! What starting and serving the relay fails with. Protocol refusals are not errors: the lanes answer them with HTTP
//! statuses and close codes. Lane-specific errors with Go's messages (`ErrEntitlement*`, `ErrOwnerSlot*`,
//! `ErrRevocation*`) belong to the lane that ports them (P3-C) and convert into [`Error`] only where start-up meets
//! them.
//!
//! Owner: P3-0, then the P3-A integrator.

/// A relay start-up or serving error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A setting refused at start, with Go's message as written (`relaycmd.go` `parseServe`,
    /// `relaycmd_security.go`), printed by `relay serve` as is.
    #[error("{0}")]
    Config(String),
    /// A listener, certificate, key or state file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
