//! Mid-turn failure classifier and recovery policy for the Antigravity ACP adapter (P15-PR4).
//!
//! Classifies mid-turn RPC and stderr failures into three actionable categories:
//! - [`AntigravityMidTurnFailure::TransientTransportDrop`]: gRPC/HTTP2/stream drop mid-turn;
//!   restarts the wedged `agy` process so the next turn starts cleanly.
//! - [`AntigravityMidTurnFailure::QuotaExhausted`]: HTTP 429 / `RESOURCE_EXHAUSTED` with optional
//!   `quotaResetTimeStamp` extracted from `error.data` or message text; surfaces a structured
//!   reset time without thrashing process restarts.
//! - [`AntigravityMidTurnFailure::CorruptedThinkingSignature`]: Gemini thinking/thought signature
//!   mismatch on resume or turn continuation; retires the poisoned session so the next turn
//!   opens a fresh session instead of looping on the corrupted signature.

use serde_json::Value;

use crate::flavor::{PromptError, StderrLine};

/// Structured mid-turn failure classes for Antigravity (`agy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntigravityMidTurnFailure {
    /// Transient gRPC / HTTP2 / transport stream drop mid-turn.
    TransientTransportDrop { reason: String },
    /// Rate limit / quota exhaustion carrying an optional `quotaResetTimeStamp`.
    QuotaExhausted {
        reset_timestamp: Option<String>,
        message: String,
    },
    /// Corrupted or mismatched Gemini thought/thinking signature requiring a fresh session.
    CorruptedThinkingSignature { message: String },
}

/// Recovery decision returned by [`classify_prompt_error`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRecoveryPlan {
    pub failure: AntigravityMidTurnFailure,
    /// Whether the ACP session process should be restarted after settling the failed turn.
    pub restart_process: bool,
    /// Optional structured user-facing message overriding the raw RPC error text.
    pub user_message: Option<String>,
}

/// Classifies an Antigravity `session/prompt` JSON-RPC error into a recovery plan.
pub fn classify_prompt_error(error: &PromptError) -> Option<AntigravityRecoveryPlan> {
    let combined = combine_error_text(error);
    let lower = combined.to_ascii_lowercase();

    // 1. Corrupted thinking / thought signature (must retire poisoned session).
    if is_corrupted_thinking_signature(&lower) {
        return Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::CorruptedThinkingSignature {
                message: crate::stderr::sanitize_error_text(&error.message, &[]),
            },
            restart_process: true,
            user_message: Some(
                "Antigravity rejected a corrupted thinking signature; restarting the session so the next turn starts cleanly."
                    .to_owned(),
            ),
        });
    }

    // 2. Quota exhausted with optional `quotaResetTimeStamp`.
    let reset_ts = extract_quota_reset_timestamp(error.data.as_ref(), &error.message);
    if reset_ts.is_some() || is_quota_exhausted(&lower) {
        let user_message = match &reset_ts {
            Some(ts) => format!(
                "Antigravity quota exhausted (resets at {ts}). Wait until the quota resets or switch models."
            ),
            None => {
                "Antigravity quota exhausted. Wait for quota reset or switch models.".to_owned()
            }
        };
        return Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::QuotaExhausted {
                reset_timestamp: reset_ts,
                message: crate::stderr::sanitize_error_text(&error.message, &[]),
            },
            restart_process: false,
            user_message: Some(user_message),
        });
    }

    // 3. Transient transport drop mid-turn (gRPC UNAVAILABLE, HTTP2 stream reset, EOF).
    if is_transient_transport_drop(&lower) {
        let sanitized = crate::stderr::sanitize_error_text(error.message.trim(), &[]);
        return Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::TransientTransportDrop {
                reason: sanitized.clone(),
            },
            restart_process: true,
            user_message: Some(format!(
                "Antigravity connection dropped mid-turn ({sanitized}); restarting the session for the next turn."
            )),
        });
    }

    None
}

/// Classifies a single stderr line from `agy` into a [`StderrLine`] action.
pub fn classify_stderr_line(line: &str) -> StderrLine {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return StderrLine::Ignore;
    }
    let lower = trimmed.to_ascii_lowercase();
    if is_corrupted_thinking_signature(&lower) {
        return StderrLine::Fail(
            "Antigravity rejected a corrupted thinking signature; restarting the session."
                .to_owned(),
        );
    }
    if let Some(ts) = extract_quota_reset_timestamp(None, trimmed) {
        return StderrLine::Fail(format!("Antigravity quota exhausted (resets at {ts})."));
    }
    if is_transient_transport_drop(&lower) {
        let sanitized = crate::stderr::sanitize_error_text(trimmed, &[]);
        return StderrLine::Fail(format!(
            "Antigravity transport dropped mid-turn: {sanitized}"
        ));
    }
    StderrLine::Ignore
}

fn combine_error_text(error: &PromptError) -> String {
    match &error.data {
        Some(data) => format!("{} {}", error.message, data),
        None => error.message.clone(),
    }
}

fn is_corrupted_thinking_signature(lower: &str) -> bool {
    (lower.contains("thought") || lower.contains("thinking"))
        && (lower.contains("signature") || lower.contains("corrupt"))
        && (lower.contains("invalid")
            || lower.contains("mismatch")
            || lower.contains("corrupt")
            || lower.contains("malformed")
            || lower.contains("missing"))
}

fn is_quota_exhausted(lower: &str) -> bool {
    lower.contains("resource_exhausted")
        || lower.contains("quotaresettimestamp")
        || lower.contains("quota_reset_time_stamp")
        || lower.contains("quota exceeded")
        || lower.contains("rate limit exceeded")
        || (lower.contains("429") && (lower.contains("quota") || lower.contains("rate")))
}

fn is_transient_transport_drop(lower: &str) -> bool {
    lower.contains("unexpected eof")
        || lower.contains("stream closed")
        || lower.contains("stream reset")
        || lower.contains("rst_stream")
        || lower.contains("http2 error")
        || lower.contains("goaway")
        || lower.contains("broken pipe")
        || lower.contains("connection reset")
        || lower.contains("transport closing")
        || lower.contains("transport is closing")
        || lower.contains("status::unavailable")
        || lower.contains("code = unavailable")
        || lower.contains("grpc unavailable")
        || lower.contains("error reading a body from connection")
}

/// Extracts `quotaResetTimeStamp` (or `quota_reset_time_stamp`) from structured JSON `data`
/// or inline in an error message string.
pub fn extract_quota_reset_timestamp(data: Option<&Value>, message: &str) -> Option<String> {
    if let Some(val) = data
        && let Some(found) = find_timestamp_in_json(val)
    {
        return Some(found);
    }
    find_timestamp_in_text(message)
}

fn find_timestamp_in_json(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            for key in [
                "quotaResetTimeStamp",
                "quota_reset_time_stamp",
                "quotaResetTimestamp",
                "resetTime",
            ] {
                if let Some(s) = map.get(key).and_then(Value::as_str) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_owned());
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = find_timestamp_in_json(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(find_timestamp_in_json),
        Value::String(s) => find_timestamp_in_text(s),
        _ => None,
    }
}

fn find_timestamp_in_text(text: &str) -> Option<String> {
    for needle in ["quotaResetTimeStamp", "quota_reset_time_stamp"] {
        if let Some(idx) = text.find(needle) {
            let rest = &text[idx + needle.len()..];
            let trimmed = rest.trim_start_matches([' ', ':', '=', '"', '\'']);
            let end = trimmed
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ')' | ']')
                })
                .unwrap_or(trimmed.len());
            let candidate = trimmed[..end].trim();
            if !candidate.is_empty() {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn prompt_err(code: i32, message: &str, data: Option<Value>) -> PromptError {
        PromptError {
            code,
            message: message.to_owned(),
            data,
        }
    }

    #[test]
    fn classifies_transient_transport_drop_and_requests_restart() {
        let err = prompt_err(
            -32603,
            "stream closed: HTTP2 error RST_STREAM before response completed",
            None,
        );
        let plan = classify_prompt_error(&err).expect("should classify transport drop");
        assert!(matches!(
            plan.failure,
            AntigravityMidTurnFailure::TransientTransportDrop { .. }
        ));
        assert!(plan.restart_process);
        assert!(
            plan.user_message
                .as_deref()
                .unwrap_or_default()
                .contains("connection dropped mid-turn")
        );
    }

    #[test]
    fn classifies_quota_exhausted_with_nested_quota_reset_timestamp_without_restart() {
        let err = prompt_err(
            -32000,
            "RESOURCE_EXHAUSTED: model quota reached",
            Some(json!({
                "details": [
                    { "quotaResetTimeStamp": "2026-12-13T04:30:00Z" }
                ]
            })),
        );
        let plan = classify_prompt_error(&err).expect("should classify quota exhausted");
        assert_eq!(
            plan.failure,
            AntigravityMidTurnFailure::QuotaExhausted {
                reset_timestamp: Some("2026-12-13T04:30:00Z".into()),
                message: "RESOURCE_EXHAUSTED: model quota reached".into(),
            }
        );
        assert!(!plan.restart_process);
        assert!(
            plan.user_message
                .as_deref()
                .unwrap_or_default()
                .contains("2026-12-13T04:30:00Z")
        );
    }

    #[test]
    fn extracts_quota_reset_timestamp_from_inline_message_text() {
        let err = prompt_err(
            -32000,
            r#"429 Too Many Requests: {"quotaResetTimeStamp":"2026-12-13T05:00:00Z"}"#,
            None,
        );
        let plan = classify_prompt_error(&err).expect("should classify inline quota timestamp");
        assert!(matches!(
            plan.failure,
            AntigravityMidTurnFailure::QuotaExhausted {
                reset_timestamp: Some(ref ts),
                ..
            } if ts == "2026-12-13T05:00:00Z"
        ));
        assert!(!plan.restart_process);
    }

    #[test]
    fn classifies_corrupted_thinking_signature_and_requests_restart() {
        let err = prompt_err(
            -32603,
            "Invalid thought signature in conversation history (thinking signature mismatch)",
            None,
        );
        let plan = classify_prompt_error(&err).expect("should classify corrupted signature");
        assert!(matches!(
            plan.failure,
            AntigravityMidTurnFailure::CorruptedThinkingSignature { .. }
        ));
        assert!(plan.restart_process);
        assert!(
            plan.user_message
                .as_deref()
                .unwrap_or_default()
                .contains("corrupted thinking signature")
        );
    }

    #[test]
    fn ignores_ordinary_non_recovery_prompt_errors() {
        let err = prompt_err(-32602, "invalid parameter: prompt text was empty", None);
        assert!(classify_prompt_error(&err).is_none());
    }

    #[test]
    fn stderr_classifier_detects_transport_drop_and_quota_and_signature() {
        assert!(matches!(
            classify_stderr_line("ERROR grpc unavailable: transport closing"),
            StderrLine::Fail(_)
        ));
        assert!(matches!(
            classify_stderr_line("quotaResetTimeStamp=2026-12-13T06:00:00Z"),
            StderrLine::Fail(msg) if msg.contains("2026-12-13T06:00:00Z")
        ));
        assert!(matches!(
            classify_stderr_line("invalid thought signature"),
            StderrLine::Fail(_)
        ));
        assert_eq!(classify_stderr_line("INFO ready"), StderrLine::Ignore);
    }

    #[test]
    fn transport_recovery_sanitizes_secrets_in_error_and_stderr() {
        let secret_err = prompt_err(
            -32603,
            "transport is closing Authorization: Bearer sk-live-secret-token-1234567890",
            None,
        );
        let plan = classify_prompt_error(&secret_err).expect("transport drop");
        let msg = plan.user_message.expect("user message");
        assert!(
            !msg.contains("sk-live-secret-token-1234567890"),
            "secret must be redacted from user_message: {msg}"
        );

        let stderr_res = classify_stderr_line(
            "transport is closing Authorization: Bearer sk-live-secret-token-1234567890",
        );
        match stderr_res {
            StderrLine::Fail(msg) => assert!(
                !msg.contains("sk-live-secret-token-1234567890"),
                "secret must be redacted from stderr Fail: {msg}"
            ),
            other => panic!("expected Fail, got {other:?}"),
        }
    }
}
