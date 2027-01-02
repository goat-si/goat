//! Outbound HTTP/TLS hardening helpers shared across host crates:
//! explicit TLS 1.2+ minimum version, structured handshake failure classification with per-key
//! rate-limited logging, and persistent per-endpoint HTTP/2 -> HTTP/1.1 fallback.

pub mod h2_fallback;
pub mod tls;

pub use h2_fallback::{
    DEFAULT_H2_FALLBACK_MAX_ENTRIES, DEFAULT_H2_FALLBACK_TTL, H2FallbackEntry, H2FallbackStore,
    classify_h2_error, classify_h2_reason_label, classify_h2_reqwest_error,
    default_h2_fallback_path, is_h2_error_message, is_h2_protocol_error, send_with_h2_fallback,
    shared_h2_fallback_store,
};
pub use tls::{
    DEFAULT_TLS_LOG_MAX_KEYS, DEFAULT_TLS_LOG_WINDOW, LogDecision, MIN_TLS_VERSION, NowFn,
    TlsFailureLogLimiter, TlsHandshakeFailureKind, apply_tls_floor, classify_error_chain,
    classify_reqwest_tls_error, endpoint_key_from_url, shared_tls_log_limiter,
};

use url::Url;

/// Returns a `reqwest::ClientBuilder` with the explicit TLS 1.2+ floor enforced.
pub fn hardened_client_builder() -> reqwest::ClientBuilder {
    apply_tls_floor(reqwest::Client::builder())
}

/// Returns a `reqwest::ClientBuilder` with TLS 1.2+ enforced and `.http1_only()` when `url`
/// has persistently fallen back to HTTP/1.1 in `store` (or the process-wide fallback store).
pub fn hardened_client_builder_for(
    url: &Url,
    store: Option<&H2FallbackStore>,
) -> reqwest::ClientBuilder {
    let active: &H2FallbackStore = match store {
        Some(s) => s,
        None => shared_h2_fallback_store(),
    };
    active.configure_builder(url, reqwest::Client::builder())
}

/// Records any HTTP/2 protocol error into the fallback store and rate-limit-logs TLS failures.
pub fn observe_reqwest_error(
    url: &Url,
    err: &reqwest::Error,
    store: Option<&H2FallbackStore>,
) -> Option<TlsHandshakeFailureKind> {
    let active: &H2FallbackStore = match store {
        Some(s) => s,
        None => shared_h2_fallback_store(),
    };
    let _ = active.record_if_h2_error(url, err);
    shared_tls_log_limiter().log_reqwest_error(url, err)
}
