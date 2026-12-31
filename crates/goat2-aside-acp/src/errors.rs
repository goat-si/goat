//! Error classification and token redaction for `aside-acp`.

use goat2_secret_redaction::redact_diagnostic;
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;

/// ACP JSON-RPC error codes aligned with GOAT 2 `crates/goat2-engine-acp`.
pub const ERR_AUTH_REQUIRED: i64 = -32000;
pub const ERR_RATE_LIMITED: i64 = -32002;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;
pub const ERR_REQUEST_CANCELLED: i64 = -32800;

/// An error's kind and text as the model option's metadata carries them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AsideDiagnostic {
    pub kind: &'static str,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum AsideError {
    /// The Aside browser on this machine is not running; says nothing about the sign-in.
    #[error("{message}")]
    BrowserClosed { message: String },
    /// No Aside account is signed in.
    #[error("{message}")]
    SignedOut { message: String },
    /// The account of local turns is signed out. Only Aside's own models need it: the CLI still runs a
    /// turn on a connected provider.
    #[error("This Aside account is signed out.")]
    AccountSignedOut { another: bool },
    /// The CLI lacks commands GOAT needs; says nothing about the sign-in.
    #[error("{message}")]
    CliOutdated { message: String },
    /// A sign-in was refused: Aside's own, or that of a provider connected to it.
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

    /// The error of a CLI that does not know what GOAT asks it.
    pub(crate) fn outdated(line: &str) -> Option<Self> {
        let line = line.trim_start().to_lowercase();
        let old = ["error: unknown option", "error: unknown command"];
        old.iter().any(|start| line.starts_with(start)).then(|| Self::CliOutdated {
            message: "The Aside CLI does not know a command that GOAT needs. Update the CLI in Aside under Settings > Developers, then check again.".to_owned(),
        })
    }

    /// Classify raw CLI or API error text into a structured `AsideError`.
    pub fn classify(raw: &str) -> Self {
        let cleaned = sanitize_error_text(raw);
        let lower = cleaned.to_lowercase().replace('\u{2019}', "'");
        // First: an old CLI prints its whole help after this.
        if let Some(outdated) = Self::outdated(&cleaned) {
            return outdated;
        }
        // Before the sign-in: the closed browser's text also tells the person to sign in.
        if lower.contains("aside isn't running")
            || lower.contains("aside is not running")
            || lower.contains("aside browser isn't running")
            || lower.contains("aside browser is not running")
            || lower.contains("aside is closed")
            || lower.contains("aside browser is closed")
        {
            return Self::BrowserClosed { message: cleaned };
        }
        if lower.contains("sign in first")
            || lower.contains("not signed in")
            || lower.contains("aside login")
            || lower.contains("signed out of aside")
            || (lower.contains("account u") && lower.contains(" is signed out"))
        {
            return Self::SignedOut { message: cleaned };
        }
        if lower.contains("account not found")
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
        if lower.contains("host_offline")
            || lower.contains("remote host is offline")
            || lower.contains("connection refused")
        {
            return Self::Offline { message: cleaned };
        }
        Self::Internal { message: cleaned }
    }

    pub fn diagnostic(&self) -> AsideDiagnostic {
        AsideDiagnostic {
            kind: self.code_and_kind().1,
            message: self.to_string(),
        }
    }

    fn code_and_kind(&self) -> (i64, &'static str) {
        match self {
            Self::BrowserClosed { .. } => (ERR_INTERNAL, "browser_closed"),
            Self::SignedOut { .. } => (ERR_AUTH_REQUIRED, "signed_out"),
            Self::AccountSignedOut { another: false } => (ERR_AUTH_REQUIRED, "account_signed_out"),
            Self::AccountSignedOut { another: true } => {
                (ERR_AUTH_REQUIRED, "other_account_signed_in")
            }
            Self::CliOutdated { .. } => (ERR_INTERNAL, "cli_outdated"),
            Self::Auth { .. } => (ERR_AUTH_REQUIRED, "auth_required"),
            Self::RateLimit { .. } => (ERR_RATE_LIMITED, "rate_limited"),
            Self::InvalidSelection { .. } => (ERR_INVALID_PARAMS, "invalid_selection"),
            Self::Offline { .. } => (ERR_INTERNAL, "aside_offline"),
            Self::RemoteUnavailable { .. } => (ERR_INTERNAL, "remote_unavailable"),
            Self::Cancelled { .. } => (ERR_INTERNAL, "cancelled"),
            Self::Internal { .. } => (ERR_INTERNAL, "internal"),
        }
    }

    /// Convert to a JSON-RPC error object.
    pub fn to_rpc_error(&self) -> Value {
        let (code, kind) = self.code_and_kind();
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

/// Scrub secrets (including `?token=...`, `&token=...`, and bare `token=...`) from error strings
/// before returning over RPC.
pub fn sanitize_error_text(raw: &str) -> String {
    redact_diagnostic(raw).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_query_tokens_in_errors() {
        for (input, expected) in [
            (
                "ws failed: wss://api.aside.com/x?token=tok_live_12345&a=1",
                "ws failed: wss://api.aside.com/x?token=[REDACTED]&a=1",
            ),
            (
                "ws failed: wss://api.aside.com/x?a=1&token=tok_live_12345&b=2",
                "ws failed: wss://api.aside.com/x?a=1&token=[REDACTED]&b=2",
            ),
            (
                "ws failed: wss://api.aside.com/x?token=short&a=1",
                "ws failed: wss://api.aside.com/x?token=[REDACTED]&a=1",
            ),
            (
                "ws failed: wss://api.aside.com/x?a=1&token=short",
                "ws failed: wss://api.aside.com/x?a=1&token=[REDACTED]",
            ),
            (
                "  rejected token=tok_live_12345 on wire  ",
                "rejected token=[REDACTED] on wire",
            ),
            (
                "rejected token=abc on wire",
                "rejected token=[REDACTED] on wire",
            ),
        ] {
            let err = sanitize_error_text(input);
            assert_eq!(err, expected, "{input}");
            assert_eq!(sanitize_error_text(&err), err, "idempotent: {err}");
        }
    }

    #[test]
    fn a_closed_browser_a_signed_out_account_and_a_refused_provider_differ() {
        for (text, code, kind) in [
            (
                "Aside isn\u{2019}t running. Open Aside and sign in first.",
                ERR_INTERNAL,
                "browser_closed",
            ),
            ("Sign in first", ERR_AUTH_REQUIRED, "signed_out"),
            (
                "error: unknown option '--json'\n  login  Sign in (aside login)",
                ERR_INTERNAL,
                "cli_outdated",
            ),
            (
                "The openai-codex sign-in has expired.",
                ERR_AUTH_REQUIRED,
                "auth_required",
            ),
            ("The remote host is offline", ERR_INTERNAL, "aside_offline"),
        ] {
            let error = AsideError::classify(text).to_rpc_error();
            assert_eq!(error["code"], code, "{text}");
            assert_eq!(error["data"]["kind"], kind, "{text}");
        }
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
