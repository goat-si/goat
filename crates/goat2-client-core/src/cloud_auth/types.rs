//! Shared data types, limits, and error taxonomy for GOAT Cloud Auth & RFC 9449 DPoP (`M1-B`).

use crate::contracts::{CoreContractError, DpopSignerError, SecretStoreError};
use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;
use url::Url;

/// RFC 9449 DPoP JWT `typ` header value.
pub const DPOP_JWT_TYP: &str = "dpop+jwt";

/// RFC 9449 / RFC 7515 ES256 algorithm identifier.
pub const DPOP_JWT_ALG: &str = "ES256";

/// Raw byte length of each P-256 public key coordinate (`x` and `y`).
pub const P256_COORDINATE_BYTES: usize = 32;

/// Default expiry skew window (60 seconds) before which an authenticated session requests refresh.
pub const DEFAULT_REFRESH_SKEW_MS: u64 = 60_000;

/// Maximum UTF-8 byte length of a server-issued `DPoP-Nonce` value.
pub const MAX_DPOP_NONCE_BYTES: usize = 512;

/// Maximum number of distinct origins cached in the in-memory `DPoP-Nonce` map.
pub const DEFAULT_MAX_DPOP_NONCE_ORIGINS: usize = 32;

/// Maximum accepted raw token material length in bytes.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;

/// Logical `SecretStore` key holding the atomic versioned cloud session bundle.
pub const CLOUD_TOKENS_SECRET_KEY: &str = "goat.cloud.session.tokens.v1";

/// Legacy secondary metadata key cleaned up during session wipe for backward compatibility.
pub const CLOUD_META_SECRET_KEY: &str = "goat.cloud.session.meta.v1";

/// Default logical vault namespace coordinating shared Cloud Auth session ownership.
pub const DEFAULT_VAULT_NAMESPACE: &str = "goat.cloud.default";

/// Allowlisted custom mobile OAuth callback schemes.
///
/// Must stay identical to `goat2_contracts::CONNECTOR_MOBILE_SCHEMES` (pinned by
/// `tests/oauth_scheme_parity.rs` so `goat2-client-core` keeps `goat2-contracts` out of runtime
/// dependencies).
pub const ALLOWED_OAUTH_SCHEMES: &[&str] = &[
    "goat2",
    "goat2-dev",
    "goat2-preview",
    "goat2-native",
    "goat2-native-dev",
];

/// High-level GOAT Cloud account session state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudSessionState {
    SignedOut,
    Authenticated,
    RefreshRequired,
    Revoked,
}

/// Non-secret metadata describing the active GOAT Cloud account session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSessionMeta {
    pub account_id: String,
    pub state: CloudSessionState,
    pub expires_at_ms: Option<u64>,
}

/// Input parameters for minting a DPoP proof JWT bound to an HTTP request.
///
/// `Debug` redacts URL query/fragment/userinfo and `nonce` so URL query tokens and server nonces
/// never leak into diagnostic logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DpopProofRequest {
    pub http_method: String,
    pub target_url: String,
    pub nonce: Option<String>,
}

impl fmt::Debug for DpopProofRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let safe_url = redact_url_for_debug(&self.target_url);
        f.debug_struct("DpopProofRequest")
            .field("http_method", &self.http_method)
            .field("target_url", &safe_url)
            .field("nonce", &self.nonce.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Strip userinfo, query parameters, and fragments from a URL before diagnostic display.
pub(crate) fn redact_url_for_debug(raw: &str) -> String {
    match Url::parse(raw.trim()) {
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.to_string()
        }
        Err(_) => "[REDACTED_URL]".to_owned(),
    }
}

/// Origin validation policy enforced for cloud auth and DPoP target URLs.
///
/// Defaults to strict HTTPS-only (`allow_loopback_http = false`). Plaintext HTTP to loopback
/// (`localhost`, `127.0.0.1`, `[::1]`) is permitted ONLY when explicitly enabled for local dev.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginPolicy {
    pub allow_loopback_http: bool,
}

/// Configuration for [`crate::cloud_auth::CloudAuthSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAuthConfig {
    pub vault_namespace: String,
    pub origin_policy: OriginPolicy,
    pub refresh_skew_ms: u64,
    pub max_dpop_nonce_origins: usize,
}

impl Default for CloudAuthConfig {
    fn default() -> Self {
        Self {
            vault_namespace: DEFAULT_VAULT_NAMESPACE.to_owned(),
            origin_policy: OriginPolicy::default(),
            refresh_skew_ms: DEFAULT_REFRESH_SKEW_MS,
            max_dpop_nonce_origins: DEFAULT_MAX_DPOP_NONCE_ORIGINS,
        }
    }
}

/// Validate a logical vault namespace (`1..=128` ASCII `[A-Za-z0-9._-]`, no `".."` segments).
pub(crate) fn validate_vault_namespace(vault_namespace: &str) -> Result<(), CloudAuthError> {
    if vault_namespace.is_empty()
        || vault_namespace.len() > 128
        || vault_namespace.contains("..")
        || !vault_namespace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
            field: "vault_namespace".into(),
            reason: "must be 1..=128 ASCII [A-Za-z0-9._-] characters without '..'".into(),
        }));
    }
    Ok(())
}

impl CloudAuthConfig {
    /// Validate configuration bounds, failing closed on invalid namespace or zero capacity.
    pub fn validate(&self) -> Result<(), CloudAuthError> {
        validate_vault_namespace(&self.vault_namespace)?;
        if self.max_dpop_nonce_origins == 0 || self.max_dpop_nonce_origins > 256 {
            return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
                field: "max_dpop_nonce_origins".into(),
                reason: "must be in 1..=256".into(),
            }));
        }
        Ok(())
    }
}

/// Closed, non-secret diagnostic categories for OAuth callback verification failures.
///
/// Invariant: every [`Self::as_str`] value is a compile-time static ASCII token containing zero
/// user input, URLs, query parameters, authorization codes, or OAuth `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OAuthCallbackErrorCode {
    InvalidSessionParams,
    MalformedUrl,
    RedirectMismatch,
    UnexpectedFragment,
    DuplicateParam,
    MissingState,
    StateMismatch,
    ProviderDenied,
    MissingCode,
    InvalidCodeFormat,
}

impl OAuthCallbackErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSessionParams => "invalid_session_params",
            Self::MalformedUrl => "malformed_url",
            Self::RedirectMismatch => "redirect_mismatch",
            Self::UnexpectedFragment => "unexpected_fragment",
            Self::DuplicateParam => "duplicate_param",
            Self::MissingState => "missing_state",
            Self::StateMismatch => "state_mismatch",
            Self::ProviderDenied => "provider_denied",
            Self::MissingCode => "missing_code",
            Self::InvalidCodeFormat => "invalid_code_format",
        }
    }

    pub fn from_reason(reason: &str) -> Option<Self> {
        match reason {
            "invalid_session_params" => Some(Self::InvalidSessionParams),
            "malformed_url" => Some(Self::MalformedUrl),
            "redirect_mismatch" => Some(Self::RedirectMismatch),
            "unexpected_fragment" => Some(Self::UnexpectedFragment),
            "duplicate_param" => Some(Self::DuplicateParam),
            "missing_state" => Some(Self::MissingState),
            "state_mismatch" => Some(Self::StateMismatch),
            "provider_denied" => Some(Self::ProviderDenied),
            "missing_code" => Some(Self::MissingCode),
            "invalid_code_format" => Some(Self::InvalidCodeFormat),
            _ => None,
        }
    }
}

/// Typed error surface for `M1-B` cloud authentication operations.
///
/// Invariant: error reason strings must never carry raw tokens, secrets, proofs, or private keys.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CloudAuthError {
    #[error("no active cloud session")]
    SignedOut,
    #[error("invalid OAuth callback URL: {reason}")]
    InvalidCallback { reason: String },
    #[error("DPoP proof minting failed: {reason}")]
    DpopFailed { reason: String },
    #[error("relay token refresh failed: {reason}")]
    TokenRefreshFailed { reason: String },
    #[error("origin rejected by security policy: {reason}")]
    OriginRejected { reason: String },
    #[error(transparent)]
    DpopSigner(#[from] DpopSignerError),
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}

impl CloudAuthError {
    pub(crate) fn invalid_callback(code: OAuthCallbackErrorCode) -> Self {
        Self::InvalidCallback {
            reason: code.as_str().into(),
        }
    }
}
