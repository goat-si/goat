//! Error classification and token redaction for `aside-acp`.

use goat2_secret_redaction::redact_diagnostic;
use serde_json::{Value, json};
use thiserror::Error;

/// ACP JSON-RPC error codes aligned with GOAT 2 `crates/goat2-engine-acp`.
pub const ERR_AUTH_REQUIRED: i64 = -32000;
pub const ERR_RATE_LIMITED: i64 = -32002;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;

#[derive(Debug, Error)]
pub enum AsideError {
    #[error("{message}")]
    Auth { message: String },
    #[error("{message}")]
    RateLimit { message: String },
    #[error("{message}")]
    InvalidSelection { message: String },
    #[error("{message}")]
    Offline { message: String },
    #[error("{message}")]
    RemoteUnavailable { code: String, message: String },
    #[error("{message}")]
    Cancelled { message: String },
    #[error("{message}")]
    Internal { message: String },
}

impl AsideError {
    pub fn auth(msg: impl Into<String>) -> Self {
        Self::Auth {
            message: sanitize_error_text(&msg.into()),
        }
    }

    pub fn rate_limit(msg: impl Into<String>) -> Self {
        Self::RateLimit {
            message: sanitize_error_text(&msg.into()),
        }
    }

    pub fn invalid_selection(msg: impl Into<String>) -> Self {
        Self::InvalidSelection {
            message: sanitize_error_text(&msg.into()),
        }
    }

    pub fn offline(msg: impl Into<String>) -> Self {
        Self::Offline {
            message: sanitize_error_text(&msg.into()),
        }
    }

    pub fn remote_unavailable(code: impl Into<String>, msg: impl Into<String>) -> Self {
        Self::RemoteUnavailable {
            code: code.into(),
            message: sanitize_error_text(&msg.into()),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::Internal {
            message: sanitize_error_text(&msg.into()),
        }
    }

    /// Classify raw CLI or API error text into a structured `AsideError`.
    pub fn classify(raw: &str) -> Self {
        let cleaned = sanitize_error_text(raw);
        let lower = cleaned.to_lowercase();
        if lower.contains("sign in first")
            || lower.contains("account not found")
            || lower.contains("sign-in has expired")
            || lower.contains("unauthorized")
            || lower.contains("401")
            || lower.contains("auth-expired")
            || lower.contains("invalid token")
        {
            return Self::Auth { message: cleaned };
        }
        if lower.contains("rate limit")
            || lower.contains("too_many_requests")
            || lower.contains("429")
            || lower.contains("insufficient-credits")
            || lower.contains("weekly credits")
            || lower.contains("fast mode requires usage credits")
            || lower.contains("quota")
        {
            return Self::RateLimit { message: cleaned };
        }
        if lower.contains("is not available for this account")
            || lower.contains("does not support thinkinglevel")
            || lower.contains("unknown model")
            || lower.contains("invalid_params")
        {
            return Self::InvalidSelection {
                message: format!(
                    "{cleaned} (Switch to 'default' or connect the provider in Aside settings.)"
                ),
            };
        }
        if lower.contains("aside isn't running")
            || lower.contains("host_offline")
            || lower.contains("remote host is offline")
            || lower.contains("connection refused")
        {
            return Self::Offline { message: cleaned };
        }
        Self::Internal { message: cleaned }
    }

    /// Convert to a JSON-RPC error object.
    pub fn to_rpc_error(&self) -> Value {
        let (code, kind) = match self {
            Self::Auth { .. } => (ERR_AUTH_REQUIRED, "auth_required"),
            Self::RateLimit { .. } => (ERR_RATE_LIMITED, "rate_limited"),
            Self::InvalidSelection { .. } => (ERR_INVALID_PARAMS, "invalid_selection"),
            Self::Offline { .. } => (ERR_INTERNAL, "aside_offline"),
            Self::RemoteUnavailable { .. } => (ERR_INTERNAL, "remote_unavailable"),
            Self::Cancelled { .. } => (ERR_INTERNAL, "cancelled"),
            Self::Internal { .. } => (ERR_INTERNAL, "internal"),
        };
        json!({
            "code": code,
            "message": self.to_string(),
            "data": { "kind": kind }
        })
    }

    /// True when Remote Control failed in a way that should cleanly fall back to local CLI.
    pub fn should_fallback_to_cli(&self) -> bool {
        match self {
            Self::RemoteUnavailable { code, .. } => matches!(
                code.as_str(),
                "PAYMENT_REQUIRED"
                    | "HOST_DISABLED"
                    | "HOST_OFFLINE"
                    | "HOST_FORBIDDEN"
                    | "NO_ONLINE_HOST"
                    | "UNAUTHORIZED"
            ),
            _ => false,
        }
    }
}

/// Scrub secrets and `?token=...` query strings from error strings before returning over RPC.
pub fn sanitize_error_text(raw: &str) -> String {
    let redacted = redact_diagnostic(raw);
    let mut out = String::with_capacity(redacted.len());
    let mut rest = redacted.as_str();
    while let Some(idx) = rest.find("token=") {
        out.push_str(&rest[..idx + 6]);
        let after = &rest[idx + 6..];
        let end = after
            .find(['&', ' ', '\n', '\r', '"', '\'', ')'])
            .unwrap_or(after.len());
        out.push_str("[REDACTED]");
        rest = &after[end..];
    }
    out.push_str(rest);
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_query_tokens_in_errors() {
        let err = sanitize_error_text("ws failed: wss://api.aside.com/x?token=tok_live_12345&a=1");
        assert!(!err.contains("tok_live_12345"));
        assert!(err.contains("token=[REDACTED]&a=1"));
    }

    #[test]
    fn classifies_auth_quota_model_and_offline_errors() {
        assert_eq!(
            AsideError::classify("The openai-codex sign-in has expired.")
                .to_rpc_error()
                .get("code")
                .and_then(Value::as_i64),
            Some(ERR_AUTH_REQUIRED)
        );
        assert_eq!(
            AsideError::classify("Fast mode requires usage credits")
                .to_rpc_error()
                .get("code")
                .and_then(Value::as_i64),
            Some(ERR_RATE_LIMITED)
        );
        assert_eq!(
            AsideError::classify("Model foo/bar is not available for this account.")
                .to_rpc_error()
                .get("code")
                .and_then(Value::as_i64),
            Some(ERR_INVALID_PARAMS)
        );
        assert!(
            AsideError::remote_unavailable("PAYMENT_REQUIRED", "Pro plan required")
                .should_fallback_to_cli()
        );
    }
}
