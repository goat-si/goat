//! GOAT Cloud account session, Apple Sign-In / OAuth completion, DPoP proofs, and relay tokens (`M1-B`).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-core/src/cloud_auth/**` and
//! `crates/goat2-client-ffi/src/cloud_auth_ffi.rs`.

use crate::contracts::{CoreContractError, SecretStoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DpopProofRequest {
    pub http_method: String,
    pub target_url: String,
    pub nonce: Option<String>,
}

/// Typed error surface for `M1-B` cloud authentication operations.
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
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
