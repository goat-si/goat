//! Error taxonomy for media generation and editing. Never embeds raw secrets.

use thiserror::Error;

/// Structured error returned by the Layer 2 media generation engine.
#[derive(Debug, Error)]
pub enum MediaGenError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    UnsupportedCapability(String),
    #[error("{0}")]
    ParamConflict(String),
    #[error("{0}")]
    DeprecatedOrShutdown(String),
    #[error("{0}")]
    AuthMissing(String),
    #[error("{0}")]
    SafetyBlocked(String),
    #[error("{0}")]
    QuotaExceeded(String),
    #[error("{0}")]
    PathDenied(String),
    #[error("{0}")]
    SsrfBlocked(String),
    #[error("{0}")]
    IdempotencyConflict(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Cancelled(String),
    #[error("{0}")]
    Provider(String),
    #[error("{0}")]
    Storage(String),
}

impl MediaGenError {
    /// Stable low-cardinality machine error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_params",
            Self::UnsupportedCapability(_) => "capability_unsupported",
            Self::ParamConflict(_) => "param_conflict",
            Self::DeprecatedOrShutdown(_) => "model_shutdown",
            Self::AuthMissing(_) => "auth_missing",
            Self::SafetyBlocked(_) => "content_policy_refused",
            Self::QuotaExceeded(_) => "quota_exceeded",
            Self::PathDenied(_) => "path_denied",
            Self::SsrfBlocked(_) => "ssrf_blocked",
            Self::IdempotencyConflict(_) => "idempotency_conflict",
            Self::Timeout(_) => "upstream_timeout",
            Self::Cancelled(_) => "cancelled",
            Self::Provider(_) => "provider_error",
            Self::Storage(_) => "storage_error",
        }
    }

    /// Whether retrying the same request later may succeed.
    pub fn retryable(&self) -> bool {
        matches!(self, Self::Timeout(_) | Self::Provider(_))
    }

    /// Sanitized message with all known secret patterns scrubbed.
    pub fn safe_message(&self) -> String {
        goat2_secret_redaction::redact_text(&self.to_string())
    }
}
