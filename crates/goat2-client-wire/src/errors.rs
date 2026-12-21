//! Canonical RPC and transport error classifier (`MIG-20` + live `IMG_3524` lesson).
//!
//! Turns raw internal Rust/transport errors into structured retryability and clean localization
//! keys — never exposing raw enum/stack text to mobile UI surfaces.

use serde::{Deserialize, Serialize};

/// Structured client-facing category for an RPC or transport failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcErrorKind {
    OutboundQueueFull,
    LocalUiOnly,
    NotAvailable,
    Timeout,
    Unauthorized,
    Forbidden,
    PreconditionFailed,
    RateLimited,
    OfflineOrDisconnected,
    PayloadTooLarge,
    InvalidRequest,
    ServerError,
    Cancelled,
    Unknown,
}

/// Structured recovery policy for a classified error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcErrorRetryability {
    Immediate,
    Backoff,
    AfterReconnect,
    ReauthRequired,
    RefreshAndRetry,
    NonRetryable,
}

/// Optional structured inputs passed to [`classify_rpc_error`].
#[derive(Debug, Clone, Default)]
pub struct RpcErrorInput<'a> {
    pub raw_message: &'a str,
    pub code: Option<&'a str>,
    pub subsystem: Option<&'a str>,
    pub http_status: Option<u16>,
    pub json_rpc_code: Option<i64>,
}

/// Sanitized classification returned to mobile UI & retry layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifiedRpcError {
    pub kind: RpcErrorKind,
    pub retryability: RpcErrorRetryability,
    pub retryable: bool,
    pub localization_key: &'static str,
    pub http_status: Option<u16>,
    pub suggested_backoff_ms: Option<u32>,
}

/// Classifies a structured or raw RPC/transport failure into a clean localization key and
/// retry policy. Raw internal stack/enum text is never copied into the output.
pub fn classify_rpc_error(input: &RpcErrorInput<'_>) -> ClassifiedRpcError {
    let raw = input.raw_message.to_ascii_lowercase();
    let code = input.code.unwrap_or("").to_ascii_lowercase();
    let subsystem = input.subsystem.unwrap_or("").to_ascii_lowercase();
    let http = input.http_status.or_else(|| extract_http_status(&raw));

    let has = |needle: &str| raw.contains(needle) || code.contains(needle);

    if has("outbound queue full")
        || has("queue_full")
        || has("outbound_queue_full")
        || (has("capacity_exceeded") && (subsystem.contains("pen_transport") || has("outbound")))
    {
        return build(
            RpcErrorKind::OutboundQueueFull,
            RpcErrorRetryability::Backoff,
            "error.transport.queue_full",
            http,
            Some(1_000),
        );
    }

    if has("local_ui_only") || has("localuionly") || has("requires desktop") || has("desktop only")
    {
        return build(
            RpcErrorKind::LocalUiOnly,
            RpcErrorRetryability::NonRetryable,
            "error.policy.local_ui_only",
            http,
            None,
        );
    }

    if http == Some(401)
        || has("unauthorized")
        || has("unauthenticated")
        || has("session_revoked")
        || has("was revoked")
        || code == "revoked"
        || has("dpop_invalid")
    {
        return build(
            RpcErrorKind::Unauthorized,
            RpcErrorRetryability::ReauthRequired,
            "error.auth.unauthorized",
            http,
            None,
        );
    }

    if http == Some(403) || has("forbidden") || has("permission_denied") || has("access denied") {
        return build(
            RpcErrorKind::Forbidden,
            RpcErrorRetryability::NonRetryable,
            "error.auth.forbidden",
            http,
            None,
        );
    }

    if http == Some(412)
        || has("precondition_failed")
        || has("version_conflict")
        || has("etag_mismatch")
        || has("stale_epoch")
        || code == "conflict"
    {
        return build(
            RpcErrorKind::PreconditionFailed,
            RpcErrorRetryability::RefreshAndRetry,
            "error.rpc.precondition_failed",
            http,
            Some(250),
        );
    }

    if http == Some(501)
        || input.json_rpc_code == Some(-32601)
        || has("not_available")
        || has("notavailable")
        || has("method_not_found")
        || has("method not supported")
        || has("not implemented")
    {
        return build(
            RpcErrorKind::NotAvailable,
            RpcErrorRetryability::NonRetryable,
            "error.rpc.not_available",
            http,
            None,
        );
    }

    if matches!(http, Some(408 | 504))
        || has("timed out")
        || has("timeout")
        || has("deadline_exceeded")
        || has("deadline elapsed")
    {
        return build(
            RpcErrorKind::Timeout,
            RpcErrorRetryability::Backoff,
            "error.rpc.timeout",
            http,
            Some(1_500),
        );
    }

    if http == Some(429)
        || has("rate_limit")
        || has("rate limit")
        || has("too many requests")
        || has("usage_limit")
        || has("quota_exceeded")
    {
        return build(
            RpcErrorKind::RateLimited,
            RpcErrorRetryability::Backoff,
            "error.rpc.rate_limited",
            http,
            Some(5_000),
        );
    }

    if http == Some(413)
        || has("payload_too_large")
        || has("payloadtoolarge")
        || has("exceeds limit")
        || has("entity too large")
    {
        return build(
            RpcErrorKind::PayloadTooLarge,
            RpcErrorRetryability::NonRetryable,
            "error.rpc.payload_too_large",
            http,
            None,
        );
    }

    if matches!(http, Some(502 | 503))
        || has("socket_not_attached")
        || has("socketnotattached")
        || has("no active matching socket")
        || has("disconnected")
        || has("connection aborted")
        || has("econnaborted")
        || has("connection reset")
        || has("connection refused")
        || has("broken pipe")
        || has("unexpected eof")
        || has("transport closed")
        || has("host offline")
        || has("unreachable")
    {
        return build(
            RpcErrorKind::OfflineOrDisconnected,
            RpcErrorRetryability::AfterReconnect,
            "error.transport.disconnected",
            http,
            Some(1_000),
        );
    }

    if has("cancelled") || has("canceled") || has("aborted") {
        return build(
            RpcErrorKind::Cancelled,
            RpcErrorRetryability::NonRetryable,
            "error.rpc.cancelled",
            http,
            None,
        );
    }

    if matches!(http, Some(400 | 422))
        || matches!(input.json_rpc_code, Some(-32600 | -32602))
        || has("invalid_request")
        || has("invalidrequest")
        || has("invalid_input")
        || has("invalidinput")
        || has("malformed_frame")
        || has("malformedframe")
    {
        return build(
            RpcErrorKind::InvalidRequest,
            RpcErrorRetryability::NonRetryable,
            "error.rpc.invalid_request",
            http,
            None,
        );
    }

    if http.is_some_and(|s| s >= 500)
        || input.json_rpc_code == Some(-32603)
        || has("subsystemfailed")
        || has("subsystem_failed")
        || has("internal_error")
        || has("poisoned")
    {
        return build(
            RpcErrorKind::ServerError,
            RpcErrorRetryability::Backoff,
            "error.rpc.server_error",
            http,
            Some(2_000),
        );
    }

    build(
        RpcErrorKind::Unknown,
        RpcErrorRetryability::NonRetryable,
        "error.rpc.unknown",
        http,
        None,
    )
}

/// Convenience wrapper for classifying a raw error message and optional HTTP status code.
pub fn classify_raw_error(raw_message: &str, http_status: Option<u16>) -> ClassifiedRpcError {
    classify_rpc_error(&RpcErrorInput {
        raw_message,
        http_status,
        ..Default::default()
    })
}

fn build(
    kind: RpcErrorKind,
    retryability: RpcErrorRetryability,
    localization_key: &'static str,
    http_status: Option<u16>,
    suggested_backoff_ms: Option<u32>,
) -> ClassifiedRpcError {
    let retryable = matches!(
        retryability,
        RpcErrorRetryability::Immediate
            | RpcErrorRetryability::Backoff
            | RpcErrorRetryability::AfterReconnect
            | RpcErrorRetryability::RefreshAndRetry
    );
    ClassifiedRpcError {
        kind,
        retryability,
        retryable,
        localization_key,
        http_status,
        suggested_backoff_ms,
    }
}

/// Extracts an explicit `http <code>` or `status [code] <code>` 3-digit HTTP error status.
fn extract_http_status(lower: &str) -> Option<u16> {
    for prefix in [
        "http status code: ",
        "http status code ",
        "status code: ",
        "status code ",
        "http ",
        "http/",
        "status ",
        "status: ",
        "status=",
    ] {
        let mut rest = lower;
        while let Some(idx) = rest.find(prefix) {
            let after = &rest[idx + prefix.len()..];
            // Skip version token for `http/1.1 401`
            let candidate = if prefix == "http/" {
                after.split_whitespace().nth(1).unwrap_or("")
            } else {
                after.split_whitespace().next().unwrap_or("")
            };
            let bytes = candidate.as_bytes();
            let digit_len = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            let boundary_ok =
                digit_len == 3 && !bytes.get(3).is_some_and(u8::is_ascii_alphanumeric);
            if boundary_ok
                && let Ok(code) = candidate[..3].parse::<u16>()
                && (400..=599).contains(&code)
            {
                return Some(code);
            }
            rest = after;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_outbound_queue_full_from_img_3524_without_leaking_internals() {
        let classified = classify_raw_error(
            "SubsystemFailed(pen_transport, outbound queue full: 64 pending frames)",
            None,
        );
        assert_eq!(classified.kind, RpcErrorKind::OutboundQueueFull);
        assert_eq!(classified.retryability, RpcErrorRetryability::Backoff);
        assert!(classified.retryable);
        assert_eq!(classified.localization_key, "error.transport.queue_full");
        assert!(classified.suggested_backoff_ms.is_some());
        assert!(!classified.localization_key.contains("SubsystemFailed"));
        assert!(!classified.localization_key.contains("pen_transport"));
    }

    #[test]
    fn classifies_local_ui_only_and_not_available_as_non_retryable() {
        let local_only = classify_raw_error(
            "PhoneFramePolicy::LocalUiOnly: operation requires desktop UI",
            None,
        );
        assert_eq!(local_only.kind, RpcErrorKind::LocalUiOnly);
        assert_eq!(local_only.retryability, RpcErrorRetryability::NonRetryable);
        assert!(!local_only.retryable);
        assert_eq!(local_only.localization_key, "error.policy.local_ui_only");

        let not_avail = classify_rpc_error(&RpcErrorInput {
            raw_message: "NotAvailable: method not supported by host",
            code: Some("not_available"),
            ..Default::default()
        });
        assert_eq!(not_avail.kind, RpcErrorKind::NotAvailable);
        assert!(!not_avail.retryable);
        assert_eq!(not_avail.localization_key, "error.rpc.not_available");
    }

    #[test]
    fn classifies_timeout_and_http_401_403_412() {
        let timeout = classify_raw_error("RPC request req_9 timed out after 15000 ms", None);
        assert_eq!(timeout.kind, RpcErrorKind::Timeout);
        assert!(timeout.retryable);
        assert_eq!(timeout.localization_key, "error.rpc.timeout");

        let unauth = classify_raw_error("HTTP 401 unauthorized", Some(401));
        assert_eq!(unauth.kind, RpcErrorKind::Unauthorized);
        assert_eq!(unauth.retryability, RpcErrorRetryability::ReauthRequired);
        assert!(!unauth.retryable);
        assert_eq!(unauth.localization_key, "error.auth.unauthorized");

        // Extracts HTTP 412 even when caller omitted structured `http_status`.
        let inferred_412 = classify_raw_error("HTTP 412 failed", None);
        assert_eq!(inferred_412.kind, RpcErrorKind::PreconditionFailed);
        assert_eq!(inferred_412.http_status, Some(412));

        let forbidden = classify_raw_error("access denied", Some(403));
        assert_eq!(forbidden.kind, RpcErrorKind::Forbidden);
        assert!(!forbidden.retryable);
        assert_eq!(forbidden.localization_key, "error.auth.forbidden");

        let precond = classify_raw_error("version_conflict", Some(412));
        assert_eq!(precond.kind, RpcErrorKind::PreconditionFailed);
        assert_eq!(precond.retryability, RpcErrorRetryability::RefreshAndRetry);
        assert!(precond.retryable);
        assert_eq!(precond.localization_key, "error.rpc.precondition_failed");
    }

    #[test]
    fn classifies_disconnect_rate_limit_and_payload_limits() {
        let offline = classify_raw_error("no active matching socket attached for env-1", None);
        assert_eq!(offline.kind, RpcErrorKind::OfflineOrDisconnected);
        assert_eq!(offline.retryability, RpcErrorRetryability::AfterReconnect);
        assert!(offline.retryable);

        let limited = classify_raw_error("usage_limit reached", Some(429));
        assert_eq!(limited.kind, RpcErrorKind::RateLimited);
        assert!(limited.retryable);

        let too_large = classify_raw_error("PayloadTooLarge", Some(413));
        assert_eq!(too_large.kind, RpcErrorKind::PayloadTooLarge);
        assert!(!too_large.retryable);

        // Connection aborted / timeout aborted must NOT misclassify as Cancelled.
        let conn_aborted = classify_raw_error("connection aborted by peer", None);
        assert_eq!(conn_aborted.kind, RpcErrorKind::OfflineOrDisconnected);
        assert!(conn_aborted.retryable);

        let timeout_aborted = classify_raw_error("request aborted due to timeout", None);
        assert_eq!(timeout_aborted.kind, RpcErrorKind::Timeout);
        assert!(timeout_aborted.retryable);

        // `status 500ms` is a duration, not HTTP 500; `HTTP status code: 403` is HTTP 403.
        let duration_msg = classify_raw_error("status 500ms elapsed", None);
        assert_eq!(duration_msg.http_status, None);
        let status_code = classify_raw_error("HTTP status code: 403", None);
        assert_eq!(status_code.kind, RpcErrorKind::Forbidden);
        assert_eq!(status_code.http_status, Some(403));
    }
}
