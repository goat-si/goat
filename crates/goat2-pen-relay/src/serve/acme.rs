//! ACME certificates for relay serve --autocert <host> --cache <dir>: the --autocert path of
//! pen/internal/cli/relaycmd.go, prepareCache (relaycmd.go:409-427) and autocertManager (relaycmd.go:429-436,
//! golang.org/x/crypto/acme/autocert's Manager with AcceptTOS, HostWhitelist(host) and DirCache(dir), served as
//! srv.TLSConfig = m.TLSConfig(), relaycmd.go:544-552,564-566). Behaviour is checked against
//! golang.org/x/crypto v0.58.0 (pen/go.mod), whose files the docs cite.
//!
//! What serve/ does with it, in Go's order:
//!
//! 1. prepare_cache(dir) (Go's messages);
//! 2. AutocertManager::new(host, dir, log) loads a valid cached certificate and builds the TLS configuration;
//! 3. the public listener is wrapped with manager.server_config() (TLS 1.2+, ALPN http/1.1 and acme-tls/1);
//! 4. tokio::spawn(manager.clone().run()) keeps the certificate (first order, renewal, retries); the server aborts
//!    that task at shutdown.
//!
//! The pieces: prepare (prepare_cache), cache (the DirCache files and validCert), der (SEC1, PKCS#8 and certificate
//! fields), challenge (the TLS-ALPN-01 certificate and the certificate resolver), schedule (renewal time and
//! backoff), http (the ACME HTTP client), issue (one order) and manager (AutocertManager and its loop).
//!
//! Differences from Go, all deliberate:
//!
//! - Only ECDSA P-256 certificates. Go also issues an RSA certificate, cached as "<host>+rsa", for ClientHellos
//!   that cannot verify ECDSA (supportsECDSA, autocert.go:327-371); ring cannot generate RSA keys. Every client of
//!   a Pen relay (Go, rustls, browsers) supports ECDSA P-256. A "<host>+rsa" file a Go relay wrote is left alone.
//! - The first certificate is obtained in the background at start instead of inside the first ClientHello (see
//!   manager); until then handshakes for the host fail, as they do in Go while its order fails.
//! - ALPN offers http/1.1 and acme-tls/1, without autocert's "h2": the relay's listener serves HTTP/1.1.
//! - The challenge certificate lives in memory only; Go also caches it as "<host>+token" for Managers sharing a
//!   cache, which a single relay does not need. A leftover "<host>+token" file is never read.
//! - A cached file that cannot be parsed is a cache miss (logged, then replaced by the next certificate); Go returns
//!   the parse error from GetCertificate for every handshake and never replaces the file. A cache file that exists
//!   but cannot be read at all fails AutocertManager::new.
//! - After a renewal, a failure to write the cache is logged and the new certificate is still served; Go's renewal
//!   drops the new certificate and tries again in 30 to 60 minutes.
//! - Logging: autocert logs nothing; the loop writes one line per event through the LogSink
//!   ("autocert <host>: ..."), with times and errors but never keys, tokens or PEM.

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
