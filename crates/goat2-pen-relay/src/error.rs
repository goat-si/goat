//! Startup and serving errors. Protocol refusals use HTTP statuses and close codes. Policy errors convert to
//! [`Error`] at startup.

/// A relay start-up or serving error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `relay serve` prints the original Go configuration error (`relaycmd.go`, `relaycmd_security.go`).
    #[error("{0}")]
    Config(String),
    /// A listener, certificate, key or state file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
