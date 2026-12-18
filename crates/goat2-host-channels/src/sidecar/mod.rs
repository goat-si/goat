//! Pluggable loopback HTTP+SSE external bot sidecar slot.
//!
//! Security and resilience properties:
//! - Loopback-only endpoints (`127.0.0.1`, `::1`, `localhost`), verified both at config
//!   validation time and on every resolved TCP `SocketAddr` at connect time.
//! - Bearer authentication on every HTTP request and SSE stream with secret redaction
//!   in `Debug`, `Display`, diagnostics, and `SidecarSlotSummary::last_error`.
//! - Fail-closed HTTP/1.1 framing (no redirects, strict header/body size bounds, smuggling
//!   rejection) and bounded incremental SSE decoding.
//! - Bounded inbound event delivery with explicit backpressure policies (`DropNewest` or
//!   `BlockWithTimeout`), bounded outbound concurrency, health/heartbeat supervision,
//!   reconnection with `Last-Event-ID`, and idempotent graceful shutdown.

pub mod client;
pub mod config;
pub mod registry;
pub mod slot;
pub mod sse;

#[cfg(test)]
mod tests;

pub use client::{SidecarHttpClient, SidecarOutboundAck, SseStream, SseStreamItem};
pub use config::{
    SidecarBackpressure, SidecarSecret, SidecarSlotConfig, ValidatedLoopbackEndpoint,
    ValidatedSidecarConfig,
};
pub use goat2_contracts::sidecar::{
    SidecarBackpressurePolicy, SidecarEventEnvelope, SidecarHealthPayload, SidecarOutboundMessage,
    SidecarSlotState, SidecarSlotSummary,
};
pub use registry::{MAX_SIDECAR_SLOTS, SidecarRegistry};
pub use slot::{ExternalBotSidecar, SidecarCursorProvider, SidecarSlot};
pub use sse::{MAX_SSE_RETRY_MS, MIN_SSE_RETRY_MS, SseDecoder, SseEvent};

/// Alias for an inbound external bot sidecar event envelope.
pub type SidecarEvent = SidecarEventEnvelope;

const MAX_REDACTED_ERROR_BYTES: usize = 512;

/// Typed errors returned by the pluggable HTTP+SSE bot sidecar subsystem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SidecarError {
    #[error("invalid sidecar configuration: {0}")]
    InvalidConfig(String),
    #[error("sidecar endpoint must be loopback-only: {0}")]
    NonLoopbackEndpoint(String),
    #[error("failed to connect to sidecar: {0}")]
    Connect(String),
    #[error("sidecar operation timed out: {0}")]
    Timeout(&'static str),
    #[error("sidecar rejected credentials with HTTP {status}")]
    Unauthorized { status: u16 },
    #[error("sidecar HTTP redirect {status} rejected fail-closed")]
    RedirectRejected { status: u16 },
    #[error("sidecar returned unexpected HTTP {status}: {detail}")]
    UnexpectedStatus { status: u16, detail: String },
    #[error("sidecar HTTP response headers exceeded limit of {limit} bytes")]
    ResponseHeadersTooLarge { limit: usize },
    #[error("sidecar HTTP response body exceeded limit of {limit} bytes")]
    BodyTooLarge { limit: usize },
    /// Our own outbound request is larger than the configured body limit (never sent).
    #[error("sidecar HTTP request body exceeded limit of {limit} bytes")]
    RequestTooLarge { limit: usize },
    #[error("sidecar SSE {kind} exceeded limit of {limit} bytes")]
    FrameTooLarge { kind: &'static str, limit: usize },
    #[error("sidecar protocol error: {0}")]
    Protocol(String),
    #[error("sidecar JSON serialization error: {0}")]
    Serialization(String),
    #[error("sidecar I/O error: {0}")]
    Io(String),
    #[error("sidecar slot is stopped")]
    SlotStopped,
    #[error("sidecar slot '{0}' is already registered")]
    DuplicateSlot(String),
    #[error("sidecar registry is full (max {max_slots} slots)")]
    RegistryFull { max_slots: usize },
}

/// Scrubs any occurrence of the slot's bearer token and any general secret patterns
/// from an error or diagnostic message before storing or logging it.
pub fn redact_sidecar_message(raw: &str, secret: Option<&SidecarSecret>) -> String {
    let without_token = match secret {
        Some(secret) => {
            goat2_secret_redaction::redact_exact_needles(raw, &[secret.expose()], "[REDACTED]")
        }
        None => raw.to_owned(),
    };
    let redacted =
        goat2_secret_redaction::redact_diagnostic_with_replacement(&without_token, "[REDACTED]");
    truncate_utf8(&redacted, MAX_REDACTED_ERROR_BYTES)
}

/// Whether an SSE id can be sent back as `Last-Event-ID` (the client skips any other): only such
/// an id may become a committed resume cursor.
pub fn is_resumable_event_id(id: &str) -> bool {
    config::validate_header_value_safe(id)
}

/// Replaces every exact occurrence of the slot's bearer token in `raw` (no truncation): applied
/// to everything a sidecar sends back before it is logged, stored or shown, so a sidecar that
/// echoes the token never moves it into host state.
pub fn strip_bearer_echo(raw: &str, secret: &SidecarSecret) -> String {
    if raw.contains(secret.expose()) {
        goat2_secret_redaction::redact_exact_needles(raw, &[secret.expose()], "[REDACTED]")
    } else {
        raw.to_owned()
    }
}

/// [strip_bearer_echo] over every string (keys included) of a JSON value.
pub fn strip_bearer_echo_json(
    value: serde_json::Value,
    secret: &SidecarSecret,
) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(strip_bearer_echo(&s, secret)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|v| strip_bearer_echo_json(v, secret))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| {
                    (
                        strip_bearer_echo(&k, secret),
                        strip_bearer_echo_json(v, secret),
                    )
                })
                .collect(),
        ),
        other => other,
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = input[..end].to_owned();
    out.push_str("...");
    out
}
