//! UniFFI opaque objects, non-secret records, and fixed-reason redacted errors for
//! `CloudAuthManagerHandle` (`M1-B`).
//!
//! Security invariant: NO secret-bearing type (`FfiDpopProofResult`, `FfiOAuthCallbackResult`) is
//! exported as a `uniffi::Record` (which generates a Kotlin `data class` with unredacted
//! `toString()`). Secret-bearing results are opaque `uniffi::Object`s with redacted `Display`/`Debug`.

use goat2_client_core::cloud_auth::types::OAuthCallbackErrorCode;
use goat2_client_core::cloud_auth::{
    CloudAuthConfig, CloudAuthError, CloudSessionMeta, CloudSessionState, DpopProofOutput,
    OAuthCallbackOutcome, OriginPolicy, RefreshStartOutcome, RefreshTicket, StoredCloudTokens,
};
use goat2_client_core::contracts::{CoreContractError, DpopSignerError, SecretStoreError};
use std::fmt;
use zeroize::Zeroizing;

const SAFE_INVALID_INPUT: &str = "invalid cloud auth input";
const SAFE_INVALID_CALLBACK: &str = "invalid OAuth callback URL";
const SAFE_INVALID_CALLBACK_INVALID_SESSION_PARAMS: &str =
    "invalid OAuth callback URL: invalid_session_params";
const SAFE_INVALID_CALLBACK_MALFORMED_URL: &str = "invalid OAuth callback URL: malformed_url";
const SAFE_INVALID_CALLBACK_REDIRECT_MISMATCH: &str =
    "invalid OAuth callback URL: redirect_mismatch";
const SAFE_INVALID_CALLBACK_UNEXPECTED_FRAGMENT: &str =
    "invalid OAuth callback URL: unexpected_fragment";
const SAFE_INVALID_CALLBACK_DUPLICATE_PARAM: &str = "invalid OAuth callback URL: duplicate_param";
const SAFE_INVALID_CALLBACK_MISSING_STATE: &str = "invalid OAuth callback URL: missing_state";
const SAFE_INVALID_CALLBACK_STATE_MISMATCH: &str = "invalid OAuth callback URL: state_mismatch";
const SAFE_INVALID_CALLBACK_PROVIDER_DENIED: &str = "invalid OAuth callback URL: provider_denied";
const SAFE_INVALID_CALLBACK_MISSING_CODE: &str = "invalid OAuth callback URL: missing_code";
const SAFE_INVALID_CALLBACK_INVALID_CODE_FORMAT: &str =
    "invalid OAuth callback URL: invalid_code_format";
const SAFE_DPOP_FAILED: &str = "DPoP proof minting failed";
const SAFE_ORIGIN_REJECTED: &str = "origin rejected by security policy";
const SAFE_REFRESH_FAILED: &str = "cloud token refresh failed";
const SAFE_CONFLICT: &str = "cloud auth state conflict";
const SAFE_SECRET_STORE_LOCKED: &str = "platform secret store is locked";
const SAFE_SECRET_STORE_FAILED: &str = "platform secret store operation failed";
const SAFE_DPOP_SIGNER_LOCKED: &str = "platform DPoP signer is locked";
const SAFE_DPOP_SIGNER_FAILED: &str = "platform DPoP signer operation failed";
const SAFE_INTERNAL: &str = "internal cloud auth error";

/// Panic-safe, fixed-reason redacted UniFFI error surface for Cloud Auth & DPoP operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiCloudAuthError {
    #[error("no active cloud session")]
    SignedOut,
    #[error("invalid OAuth callback: {reason}")]
    InvalidCallback { reason: String },
    #[error("DPoP proof minting failed: {reason}")]
    DpopFailed { reason: String },
    #[error("origin rejected: {reason}")]
    OriginRejected { reason: String },
    #[error("token refresh failed: {reason}")]
    TokenRefreshFailed { reason: String },
    #[error("invalid cloud auth input: {reason}")]
    InvalidInput { reason: String },
    #[error("cloud auth state conflict: {reason}")]
    Conflict { reason: String },
    #[error("platform secret store locked: {reason}")]
    SecretStoreLocked { reason: String },
    #[error("platform secret store failed: {reason}")]
    SecretStoreFailed { reason: String },
    #[error("platform DPoP signer locked: {reason}")]
    DpopSignerLocked { reason: String },
    #[error("platform DPoP signer failed: {reason}")]
    DpopSignerFailed { reason: String },
    #[error("internal cloud auth error: {reason}")]
    Internal { reason: String },
    #[error("internal panic poisoned the cloud auth manager; rebuild it")]
    Poisoned,
}

fn safe_invalid_callback_reason(reason: &str) -> &'static str {
    match OAuthCallbackErrorCode::from_reason(reason) {
        Some(OAuthCallbackErrorCode::InvalidSessionParams) => {
            SAFE_INVALID_CALLBACK_INVALID_SESSION_PARAMS
        }
        Some(OAuthCallbackErrorCode::MalformedUrl) => SAFE_INVALID_CALLBACK_MALFORMED_URL,
        Some(OAuthCallbackErrorCode::RedirectMismatch) => SAFE_INVALID_CALLBACK_REDIRECT_MISMATCH,
        Some(OAuthCallbackErrorCode::UnexpectedFragment) => {
            SAFE_INVALID_CALLBACK_UNEXPECTED_FRAGMENT
        }
        Some(OAuthCallbackErrorCode::DuplicateParam) => SAFE_INVALID_CALLBACK_DUPLICATE_PARAM,
        Some(OAuthCallbackErrorCode::MissingState) => SAFE_INVALID_CALLBACK_MISSING_STATE,
        Some(OAuthCallbackErrorCode::StateMismatch) => SAFE_INVALID_CALLBACK_STATE_MISMATCH,
        Some(OAuthCallbackErrorCode::ProviderDenied) => SAFE_INVALID_CALLBACK_PROVIDER_DENIED,
        Some(OAuthCallbackErrorCode::MissingCode) => SAFE_INVALID_CALLBACK_MISSING_CODE,
        Some(OAuthCallbackErrorCode::InvalidCodeFormat) => {
            SAFE_INVALID_CALLBACK_INVALID_CODE_FORMAT
        }
        None => SAFE_INVALID_CALLBACK,
    }
}

impl From<CloudAuthError> for FfiCloudAuthError {
    fn from(error: CloudAuthError) -> Self {
        match error {
            CloudAuthError::SignedOut => Self::SignedOut,
            CloudAuthError::InvalidCallback { reason } => Self::InvalidCallback {
                reason: safe_invalid_callback_reason(&reason).into(),
            },
            CloudAuthError::DpopFailed { .. } => Self::DpopFailed {
                reason: SAFE_DPOP_FAILED.into(),
            },
            CloudAuthError::OriginRejected { .. } => Self::OriginRejected {
                reason: SAFE_ORIGIN_REJECTED.into(),
            },
            CloudAuthError::TokenRefreshFailed { .. } => Self::TokenRefreshFailed {
                reason: SAFE_REFRESH_FAILED.into(),
            },
            CloudAuthError::DpopSigner(err) => match err {
                DpopSignerError::Locked { .. } => Self::DpopSignerLocked {
                    reason: SAFE_DPOP_SIGNER_LOCKED.into(),
                },
                DpopSignerError::Unavailable { .. }
                | DpopSignerError::InvalidPublicKey { .. }
                | DpopSignerError::SigningFailed { .. }
                | DpopSignerError::Bridge { .. } => Self::DpopSignerFailed {
                    reason: SAFE_DPOP_SIGNER_FAILED.into(),
                },
            },
            CloudAuthError::SecretStore(err) => match err {
                SecretStoreError::Locked { .. } => Self::SecretStoreLocked {
                    reason: SAFE_SECRET_STORE_LOCKED.into(),
                },
                SecretStoreError::Unavailable { .. }
                | SecretStoreError::InvalidKey { .. }
                | SecretStoreError::Storage { .. }
                | SecretStoreError::Bridge { .. } => Self::SecretStoreFailed {
                    reason: SAFE_SECRET_STORE_FAILED.into(),
                },
            },
            CloudAuthError::Contract(err) => match err {
                CoreContractError::Conflict { .. } => Self::Conflict {
                    reason: SAFE_CONFLICT.into(),
                },
                CoreContractError::InvalidInput { .. }
                | CoreContractError::InvalidJson { .. }
                | CoreContractError::InvalidUrl { .. } => Self::InvalidInput {
                    reason: SAFE_INVALID_INPUT.into(),
                },
                CoreContractError::SecretStore(SecretStoreError::Locked { .. }) => {
                    Self::SecretStoreLocked {
                        reason: SAFE_SECRET_STORE_LOCKED.into(),
                    }
                }
                CoreContractError::SecretStore(_) => Self::SecretStoreFailed {
                    reason: SAFE_SECRET_STORE_FAILED.into(),
                },
                CoreContractError::NotFound { .. }
                | CoreContractError::Unauthorized { .. }
                | CoreContractError::Revoked { .. }
                | CoreContractError::CapacityExceeded { .. }
                | CoreContractError::Transport { .. }
                | CoreContractError::Internal { .. } => Self::Internal {
                    reason: SAFE_INTERNAL.into(),
                },
            },
        }
    }
}

/// High-level GOAT Cloud account session state across UniFFI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCloudSessionState {
    SignedOut,
    Authenticated,
    RefreshRequired,
    Revoked,
}

impl From<CloudSessionState> for FfiCloudSessionState {
    fn from(state: CloudSessionState) -> Self {
        match state {
            CloudSessionState::SignedOut => Self::SignedOut,
            CloudSessionState::Authenticated => Self::Authenticated,
            CloudSessionState::RefreshRequired => Self::RefreshRequired,
            CloudSessionState::Revoked => Self::Revoked,
        }
    }
}

/// Non-secret metadata describing the active GOAT Cloud account session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCloudSessionMeta {
    pub account_id: String,
    pub state: FfiCloudSessionState,
    pub expires_at_ms: Option<u64>,
}

impl From<CloudSessionMeta> for FfiCloudSessionMeta {
    fn from(meta: CloudSessionMeta) -> Self {
        Self {
            account_id: meta.account_id,
            state: meta.state.into(),
            expires_at_ms: meta.expires_at_ms,
        }
    }
}

/// Non-secret configuration for [`crate::cloud_auth_ffi::CloudAuthManagerHandle`].
///
/// `vault_namespace` identifies the authoritative backing vault shared across handle instances
/// (independent of per-call UniFFI foreign proxy allocations). `state_dir_path` is an optional
/// stable absolute app-private directory available even while platform Keychain/Keystore is locked,
/// used to store isolated per-namespace durable transaction and pending-wipe markers. When `None`,
/// a stable absolute directory is resolved from `GOAT_CLOUD_AUTH_STATE_DIR`, `XDG_STATE_HOME`,
/// `HOME`, or `LOCALAPPDATA`, failing closed if none is available (never falling back to temp dirs).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCloudAuthConfig {
    pub vault_namespace: String,
    pub allow_loopback_http: bool,
    pub refresh_skew_ms: u64,
    pub max_dpop_nonce_origins: u32,
    pub state_dir_path: Option<String>,
}

impl From<CloudAuthConfig> for FfiCloudAuthConfig {
    fn from(cfg: CloudAuthConfig) -> Self {
        Self {
            vault_namespace: cfg.vault_namespace,
            allow_loopback_http: cfg.origin_policy.allow_loopback_http,
            refresh_skew_ms: cfg.refresh_skew_ms,
            max_dpop_nonce_origins: cfg.max_dpop_nonce_origins as u32,
            state_dir_path: None,
        }
    }
}

impl TryFrom<FfiCloudAuthConfig> for CloudAuthConfig {
    type Error = FfiCloudAuthError;

    fn try_from(cfg: FfiCloudAuthConfig) -> Result<Self, Self::Error> {
        let core = Self {
            vault_namespace: cfg.vault_namespace,
            origin_policy: OriginPolicy {
                allow_loopback_http: cfg.allow_loopback_http,
            },
            refresh_skew_ms: cfg.refresh_skew_ms,
            max_dpop_nonce_origins: cfg.max_dpop_nonce_origins as usize,
        };
        core.validate().map_err(FfiCloudAuthError::from)?;
        Ok(core)
    }
}

/// Non-secret fenced refresh ticket returned by `begin_refresh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiRefreshTicket {
    pub session_generation: u64,
    pub refresh_epoch: u64,
}

impl From<FfiRefreshTicket> for RefreshTicket {
    fn from(ticket: FfiRefreshTicket) -> Self {
        Self {
            session_generation: ticket.session_generation,
            refresh_epoch: ticket.refresh_epoch,
        }
    }
}

/// Single-flight token refresh arbitration outcome across UniFFI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRefreshStartOutcome {
    FreshTokenAvailable {
        expires_at_ms: u64,
    },
    Proceed {
        session_generation: u64,
        refresh_epoch: u64,
    },
    InFlight {
        refresh_epoch: u64,
    },
}

impl From<RefreshStartOutcome> for FfiRefreshStartOutcome {
    fn from(outcome: RefreshStartOutcome) -> Self {
        match outcome {
            RefreshStartOutcome::FreshTokenAvailable { expires_at_ms } => {
                Self::FreshTokenAvailable { expires_at_ms }
            }
            RefreshStartOutcome::Proceed {
                session_generation,
                refresh_epoch,
            } => Self::Proceed {
                session_generation,
                refresh_epoch,
            },
            RefreshStartOutcome::InFlight { refresh_epoch } => Self::InFlight { refresh_epoch },
        }
    }
}

/// Opaque UniFFI object carrying credentials into `sign_in` and `commit_refresh`.
///
/// Stored as an opaque `uniffi::Object` (NOT a Kotlin `data class`) with `Zeroizing<String>`
/// buffers and redacted `Display`/`Debug` so tokens never leak via `toString()`.
#[derive(uniffi::Object)]
#[uniffi::export(Display, Debug)]
pub struct FfiCloudTokensInput {
    account_id: String,
    access_token: Zeroizing<String>,
    refresh_token: Option<Zeroizing<String>>,
    expires_at_ms: u64,
    dpop_thumbprint: Option<String>,
}

impl FfiCloudTokensInput {
    pub(crate) fn to_core(&self) -> StoredCloudTokens {
        StoredCloudTokens {
            account_id: self.account_id.clone(),
            access_token: self.access_token.clone(),
            refresh_token: self.refresh_token.clone(),
            expires_at_ms: self.expires_at_ms,
            dpop_thumbprint: self.dpop_thumbprint.clone(),
        }
    }
}

impl fmt::Debug for FfiCloudTokensInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiCloudTokensInput")
            .field("account_id", &self.account_id)
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at_ms", &self.expires_at_ms)
            .field("dpop_thumbprint", &self.dpop_thumbprint)
            .finish()
    }
}

impl fmt::Display for FfiCloudTokensInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FfiCloudTokensInput(account_id={}, access_token=[REDACTED], refresh_token=[REDACTED])",
            self.account_id
        )
    }
}

#[uniffi::export]
impl FfiCloudTokensInput {
    #[uniffi::constructor]
    pub fn new(
        account_id: String,
        access_token: String,
        refresh_token: Option<String>,
        expires_at_ms: u64,
        dpop_thumbprint: Option<String>,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            account_id,
            access_token: Zeroizing::new(access_token),
            refresh_token: refresh_token.map(Zeroizing::new),
            expires_at_ms,
            dpop_thumbprint,
        })
    }
}

/// Opaque UniFFI object holding a minted RFC 9449 DPoP proof JWT with redacted `Display`/`Debug`
/// so Swift/Kotlin `toString()` / string interpolation never prints raw proofs or nonces.
#[derive(uniffi::Object)]
#[uniffi::export(Display, Debug)]
pub struct FfiDpopProofResult {
    proof_jwt: Zeroizing<String>,
    jwk_thumbprint: String,
    htm: String,
    htu: String,
    jti: String,
    issued_at_secs: u64,
    nonce_used: Option<String>,
}

impl From<DpopProofOutput> for FfiDpopProofResult {
    fn from(out: DpopProofOutput) -> Self {
        Self {
            proof_jwt: out.proof_jwt,
            jwk_thumbprint: out.jwk_thumbprint,
            htm: out.htm,
            htu: out.htu,
            jti: out.jti,
            issued_at_secs: out.issued_at_secs,
            nonce_used: out.nonce_used,
        }
    }
}

impl fmt::Debug for FfiDpopProofResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiDpopProofResult")
            .field("proof_jwt", &"[REDACTED]")
            .field("jwk_thumbprint", &self.jwk_thumbprint)
            .field("htm", &self.htm)
            .field("htu", &self.htu)
            .field("jti", &self.jti)
            .field("issued_at_secs", &self.issued_at_secs)
            .field(
                "nonce_used",
                &self.nonce_used.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl fmt::Display for FfiDpopProofResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FfiDpopProofResult(htm={}, htu={}, jkt={}, proof_jwt=[REDACTED])",
            self.htm, self.htu, self.jwk_thumbprint
        )
    }
}

#[uniffi::export]
impl FfiDpopProofResult {
    pub fn proof_jwt(&self) -> String {
        self.proof_jwt.as_str().to_owned()
    }

    pub fn jwk_thumbprint(&self) -> String {
        self.jwk_thumbprint.clone()
    }

    pub fn htm(&self) -> String {
        self.htm.clone()
    }

    pub fn htu(&self) -> String {
        self.htu.clone()
    }

    pub fn jti(&self) -> String {
        self.jti.clone()
    }

    pub fn issued_at_secs(&self) -> u64 {
        self.issued_at_secs
    }

    pub fn nonce_used(&self) -> Option<String> {
        self.nonce_used.clone()
    }
}

/// Opaque UniFFI object holding a verified OAuth callback code and state with redacted
/// `Display`/`Debug` so Swift/Kotlin `toString()` never prints raw authorization codes or state.
#[derive(uniffi::Object)]
#[uniffi::export(Display, Debug)]
pub struct FfiOAuthCallbackResult {
    code: Zeroizing<String>,
    state: Zeroizing<String>,
}

impl From<OAuthCallbackOutcome> for FfiOAuthCallbackResult {
    fn from(outcome: OAuthCallbackOutcome) -> Self {
        Self {
            code: outcome.code,
            state: outcome.state,
        }
    }
}

impl fmt::Debug for FfiOAuthCallbackResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiOAuthCallbackResult")
            .field("code", &"[REDACTED]")
            .field("state", &"[REDACTED]")
            .finish()
    }
}

impl fmt::Display for FfiOAuthCallbackResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FfiOAuthCallbackResult(code=[REDACTED], state=[REDACTED])")
    }
}

#[uniffi::export]
impl FfiOAuthCallbackResult {
    pub fn code(&self) -> String {
        self.code.as_str().to_owned()
    }

    pub fn state(&self) -> String {
        self.state.as_str().to_owned()
    }
}
