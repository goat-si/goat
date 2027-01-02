//! Error taxonomy for media generation and editing. Never embeds raw secrets.

use thiserror::Error;

use crate::circuit_breaker::ByokCircuitOpen;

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
    CircuitOpen(Box<ByokCircuitOpen>),
    #[error("{0}")]
    Provider(String),
    #[error("{0}")]
    Storage(String),
    #[error("This chat holds Google Workspace data that this media provider may not receive.")]
    WorkspaceData,
}

impl From<goat2_host_kit::save_path::SavePathError> for MediaGenError {
    fn from(err: goat2_host_kit::save_path::SavePathError) -> Self {
        match err {
            goat2_host_kit::save_path::SavePathError::PathDenied(msg) => Self::PathDenied(msg),
            goat2_host_kit::save_path::SavePathError::Storage(msg) => Self::Storage(msg),
        }
    }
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
            Self::CircuitOpen(_) => "circuit_open",
            Self::Provider(_) => "provider_error",
            Self::Storage(_) => "storage_error",
            Self::WorkspaceData => goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
        }
    }

    /// Whether retrying the same request later may succeed.
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Timeout(_) | Self::Provider(_) | Self::CircuitOpen(_)
        )
    }

    /// Count upstream failures only. Client, content, cancellation and storage errors stay neutral.
    pub fn trips_byok_circuit(&self) -> bool {
        matches!(
            self,
            Self::Provider(_) | Self::Timeout(_) | Self::QuotaExceeded(_) | Self::AuthMissing(_)
        )
    }

    /// Optional retry-after delay in seconds for circuit-open fail-fast responses.
    pub fn retry_after_secs(&self) -> Option<u64> {
        match self {
            Self::CircuitOpen(open) => Some(open.retry_after_secs_ceil()),
            _ => None,
        }
    }

    /// Sanitized message with all known secret patterns scrubbed.
    pub fn safe_message(&self) -> String {
        goat2_secret_redaction::redact_text(&self.to_string())
    }
}
