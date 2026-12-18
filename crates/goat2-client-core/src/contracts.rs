//! Shared cross-lane M1 contracts for GOAT 2 Native (`M1-0`).
//!
//! These traits, envelopes, and error types sit at the crate root so parallel M1 lanes (`M1-A..H2`)
//! share one vocabulary without editing `lib.rs` or creating circular dependencies.

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

/// Default pull-drain batch byte budget (`64 KiB`) shared by wake-signal FFI surfaces:
/// 1 lock-free wake callback -> serial caller drain until `!has_more`.
pub const DEFAULT_DRAIN_BATCH_BYTES: u64 = 64 * 1024;

/// Errors returned by platform-backed secret stores (iOS Keychain / Android EncryptedSharedPreferences).
///
/// Implementations must never include raw secret values in error `reason` strings.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretStoreError {
    /// Device protected data is currently unavailable (e.g. iOS locked background launch before first unlock).
    #[error("secret store is locked: {reason}")]
    Locked { reason: String },
    /// Secret store backend is unavailable or failed to initialize.
    #[error("secret store unavailable: {reason}")]
    Unavailable { reason: String },
    /// The requested secret key is empty or violates platform key constraints.
    #[error("invalid secret key: {reason}")]
    InvalidKey { reason: String },
    /// Underlying platform storage read/write/delete failed.
    #[error("secret store operation failed: {reason}")]
    Storage { reason: String },
    /// An unexpected callback error or panic occurred across the FFI boundary.
    #[error("secret store bridge error: {reason}")]
    Bridge { reason: String },
}

/// Platform secret store seam owned by `M1-0` and shared by `M1-A` (`supervisor`), `M1-B` (`cloud_auth`),
/// and `M1-H1` (`preferences`/`links`).
///
/// Backed on iOS by Keychain (`whenProtectedDataAvailable`-gated) and on Android by
/// `EncryptedSharedPreferences`. Returned secret strings are wrapped in [`Zeroizing`] so copies in
/// Rust memory are scrubbed on drop.
pub trait SecretStore: Send + Sync {
    /// Read a secret by logical key, returning `Ok(None)` when no entry exists.
    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, SecretStoreError>;

    /// Persist or overwrite a secret under `key`.
    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretStoreError>;

    /// Delete the secret stored under `key` (idempotent when absent).
    fn delete_secret(&self, key: &str) -> Result<(), SecretStoreError>;
}

/// Fixed length in bytes of a compact raw IEEE P1363 P-256 (`r || s`) ES256 signature (RFC 7515).
pub const ES256_COMPACT_SIGNATURE_LEN: usize = 64;

/// Public P-256 JSON Web Key (`kty = "EC"`, `crv = "P-256"`) embedded in DPoP proof headers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DpopPublicKeyJwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
}

/// Errors returned by platform or Rust ES256 DPoP signers.
///
/// Implementations must never include raw key material or signing inputs in error descriptions.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DpopSignerError {
    /// Device protected data or key material is currently locked.
    #[error("DPoP signer is locked: {reason}")]
    Locked { reason: String },
    /// Signer backend is unavailable or key generation failed.
    #[error("DPoP signer unavailable: {reason}")]
    Unavailable { reason: String },
    /// Public JWK failed EC P-256 contract validation.
    #[error("invalid DPoP public key: {reason}")]
    InvalidPublicKey { reason: String },
    /// ES256 signature failed or did not produce a 64-byte compact raw IEEE P1363 signature.
    #[error("DPoP signing failed: {reason}")]
    SigningFailed { reason: String },
    /// Unexpected callback error or panic across the FFI boundary.
    #[error("DPoP signer bridge error: {reason}")]
    Bridge { reason: String },
}

/// P-256 ES256 DPoP signing seam owned by `M1-0` and consumed by `M1-B` (`cloud_auth`).
///
/// Backed on iOS by `CryptoKit` (`P256.Signing.PrivateKey`) and on Android by `java.security`
/// (`SHA256withECDSA` over `secp256r1` converted to compact 64-byte `r || s`) so `M1-B` can mint
/// RFC 9449 DPoP proofs without introducing new external Rust crypto crates into `Cargo.lock`.
pub trait DpopSigner: Send + Sync {
    /// Return the active P-256 public JWK (`kty = "EC"`, `crv = "P-256"`, base64url `x`/`y`).
    fn public_key_jwk(&self) -> Result<DpopPublicKeyJwk, DpopSignerError>;

    /// Sign the UTF-8 JWS signing input (`<b64url(header)>.<b64url(payload)>`) with ES256
    /// (SHA-256 + ECDSA P-256) and return the 64-byte compact raw `r || s` signature.
    fn sign_es256(&self, signing_input: &[u8]) -> Result<Vec<u8>, DpopSignerError>;
}

/// Mobile app lifecycle state mirrored from OS delegates (`UIApplication` / `ProcessLifecycleOwner`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLifecyclePhase {
    Active,
    Resigning,
    Background,
    Foregrounding,
}

/// Currently visible native UI surface driving 1-hop socket demand (`M1-A`) and offscreen backpressure (`M1-E`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClientSurface {
    Workspace,
    Thread {
        environment_id: String,
        thread_id: String,
    },
    Bot {
        environment_id: String,
        bot_id: String,
    },
    Terminal {
        environment_id: String,
        thread_id: String,
        session_id: String,
    },
    Review {
        environment_id: String,
        thread_id: String,
    },
    Background,
}

/// Typed host JSON-RPC request descriptor shared between `M1-B` (`rpc`) and domain facades (`M1-G1`/`M1-G2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcRequestSpec {
    pub environment_id: String,
    pub method: String,
    pub params_json: String,
    pub timeout_ms: Option<u64>,
}

/// Structured host JSON-RPC error payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcErrorPayload {
    pub code: i64,
    pub message: String,
    pub data_json: Option<String>,
}

/// Typed host JSON-RPC response envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcResponseEnvelope {
    pub request_id: String,
    pub result_json: Option<String>,
    pub error: Option<RpcErrorPayload>,
}

/// Common error taxonomy shared across M1 client-core modules.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreContractError {
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid JSON in {context}: {reason}")]
    InvalidJson { context: String, reason: String },
    #[error("invalid URL: {reason}")]
    InvalidUrl { reason: String },
    #[error("{entity} `{id}` was not found")]
    NotFound { entity: String, id: String },
    #[error("state conflict: {reason}")]
    Conflict { reason: String },
    #[error("unauthorized: {reason}")]
    Unauthorized { reason: String },
    #[error("environment `{environment_id}` was revoked: {reason}")]
    Revoked {
        environment_id: String,
        reason: String,
    },
    #[error("capacity exceeded for {resource} (limit {limit})")]
    CapacityExceeded { resource: String, limit: u64 },
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    #[error("transport failure (code {code:?}): {reason}")]
    Transport { code: Option<u16>, reason: String },
    #[error("internal error: {reason}")]
    Internal { reason: String },
}
