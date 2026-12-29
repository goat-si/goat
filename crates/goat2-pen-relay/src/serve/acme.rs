//! `relay serve --autocert <host> --cache <dir>` follows `pen/internal/cli/relaycmd.go:409-427`,
//! `relaycmd.go:429-436`, `relaycmd.go:544-552,564-566` and x/crypto v0.58.0. Prepare the cache before
//! constructing the manager. Serve TLS 1.2+ with HTTP/1.1 and acme-tls/1. Run issuance in the background
//! until shutdown. Handshakes fail until a certificate is available.
//!
//! Only ECDSA P-256 is supported because ring cannot generate RSA keys (`autocert.go:327-371`). Leave Go's
//! `+rsa` and `+token` files alone and keep challenges in memory.
//!
//! Unreadable cache files fail startup. Malformed files are logged and replaced on issuance. A failed renewal
//! cache write is logged without discarding the new certificate. Never log keys, tokens or PEM.

mod cache;
mod challenge;
mod der;
mod http;
mod issue;
mod manager;
mod prepare;
mod schedule;
#[cfg(test)]
mod testdata;

pub use challenge::ACME_TLS_ALPN;
pub use http::{AcmeHttpClient, MAX_RESPONSE_BODY, REQUEST_TIMEOUT};
pub use manager::{AutocertManager, AutocertOptions, RetryTimings};
pub use prepare::prepare_cache;

/// Let's Encrypt's production directory (autocert.DefaultACMEDirectory, autocert.go:39).
pub const LETS_ENCRYPT_DIRECTORY: &str = "https://acme-v02.api.letsencrypt.org/directory";
