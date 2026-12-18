//! UniFFI record, enum, and fixed-reason redacted error types for `CloudAuthManagerHandle` (`M1-B`).

use goat2_client_core::cloud_auth::{
    CloudAuthConfig, CloudAuthError, CloudSessionMeta, CloudSessionState, DpopProofOutput,
    DpopProofRequest, OAuthCallbackOutcome, OriginPolicy, RefreshStartOutcome, RefreshTicket,
    StoredCloudTokens,
};
use goat2_client_core::contracts::{CoreContractError, DpopSignerError, SecretStoreError};
use std::fmt;
use zeroize::Zeroizing;

const SAFE_INVALID_INPUT: &str = "invalid cloud auth input";
const SAFE_INVALID_CALLBACK: &str = "invalid OAuth callback URL";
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
///
/// Every variant uses fixed safe reason text so raw tokens, proofs, callback codes, or foreign
/// exception messages can never propagate across FFI or into crash logs.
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

impl From<CloudAuthError> for FfiCloudAuthError {
    fn from(error: CloudAuthError) -> Self {
        match error {
            CloudAuthError::SignedOut => Self::SignedOut,
            CloudAuthError::InvalidCallback { .. } => Self::InvalidCallback {
                reason: SAFE_INVALID_CALLBACK.into(),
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

/// Configuration for [`crate::cloud_auth_ffi::CloudAuthManagerHandle`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCloudAuthConfig {
    pub allow_loopback_http: bool,
    pub refresh_skew_ms: u64,
    pub max_dpop_nonce_origins: u32,
}

impl From<CloudAuthConfig> for FfiCloudAuthConfig {
    fn from(cfg: CloudAuthConfig) -> Self {
        Self {
            allow_loopback_http: cfg.origin_policy.allow_loopback_http,
            refresh_skew_ms: cfg.refresh_skew_ms,
            max_dpop_nonce_origins: cfg.max_dpop_nonce_origins as u32,
        }
    }
}

impl TryFrom<FfiCloudAuthConfig> for CloudAuthConfig {
    type Error = FfiCloudAuthError;

    fn try_from(cfg: FfiCloudAuthConfig) -> Result<Self, Self::Error> {
        let core = Self {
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

/// Token bundle passed into `sign_in` or `commit_refresh`.
///
/// Implements redacted `Debug` so raw access/refresh tokens never leak into logs.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCloudTokensInput {
    pub account_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: u64,
    pub dpop_thumbprint: Option<String>,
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

impl From<FfiCloudTokensInput> for StoredCloudTokens {
    fn from(input: FfiCloudTokensInput) -> Self {
        Self {
            account_id: input.account_id,
            access_token: Zeroizing::new(input.access_token),
            refresh_token: input.refresh_token.map(Zeroizing::new),
            expires_at_ms: input.expires_at_ms,
            dpop_thumbprint: input.dpop_thumbprint,
        }
    }
}

/// Input parameters for minting an RFC 9449 DPoP proof JWT across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDpopProofRequest {
    pub http_method: String,
    pub target_url: String,
    pub nonce: Option<String>,
}

impl From<FfiDpopProofRequest> for DpopProofRequest {
    fn from(req: FfiDpopProofRequest) -> Self {
        Self {
            http_method: req.http_method,
            target_url: req.target_url,
            nonce: req.nonce,
        }
    }
}

/// Minted RFC 9449 DPoP proof JWT returned across UniFFI (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDpopProofResult {
    pub proof_jwt: String,
    pub jwk_thumbprint: String,
    pub htm: String,
    pub htu: String,
    pub jti: String,
    pub issued_at_secs: u64,
    pub nonce_used: Option<String>,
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
            .field("nonce_used", &self.nonce_used.as_ref().map(|_| "[PRESENT]"))
            .finish()
    }
}

impl From<DpopProofOutput> for FfiDpopProofResult {
    fn from(out: DpopProofOutput) -> Self {
        Self {
            proof_jwt: out.proof_jwt.as_str().to_owned(),
            jwk_thumbprint: out.jwk_thumbprint,
            htm: out.htm,
            htu: out.htu,
            jti: out.jti,
            issued_at_secs: out.issued_at_secs,
            nonce_used: out.nonce_used,
        }
    }
}

/// Fenced refresh ticket returned by `begin_refresh` and passed to `commit_refresh`/`abort_refresh`.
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

/// Verified OAuth callback code/state returned across UniFFI (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOAuthCallbackResult {
    pub code: String,
    pub state: String,
}

impl fmt::Debug for FfiOAuthCallbackResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiOAuthCallbackResult")
            .field("code", &"[REDACTED]")
            .field("state", &"[REDACTED]")
            .finish()
    }
}

impl From<OAuthCallbackOutcome> for FfiOAuthCallbackResult {
    fn from(outcome: OAuthCallbackOutcome) -> Self {
        Self {
            code: outcome.code.as_str().to_owned(),
            state: outcome.state.as_str().to_owned(),
        }
    }
}
