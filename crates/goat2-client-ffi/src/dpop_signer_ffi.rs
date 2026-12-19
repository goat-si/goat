//! Shared UniFFI P-256 ES256 DPoP signing seam (`M1-0`) consumed by `M1-B` (`cloud_auth`).
//!
//! Backed on iOS by `CryptoKit` (`P256.Signing.PrivateKey`) and on Android by `java.security`
//! (`SHA256withECDSA` over `secp256r1` normalized to 64-byte compact IEEE P1363 `r || s`),
//! avoiding new external Rust ECDSA crates in `Cargo.lock` while keeping `check-apple-deps.sh`
//! free of `ring` / `aws-lc`.
//!
//! Invariants:
//! - Strictly synchronous foreign trait methods (no UniFFI async futures).
//! - Every foreign callback is isolated with `catch_unwind` and holds no locks.
//! - Foreign exception descriptions are NEVER forwarded into displayable Rust/core errors.
//! - Returned JWKs are validated (`kty == "EC"`, `crv == "P-256"`, non-empty `x`/`y`) and returned
//!   signatures are fail-closed verified to be exactly 64 bytes (`ES256_COMPACT_SIGNATURE_LEN`).

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_client_core::{
    DpopPublicKeyJwk, DpopSigner, DpopSignerError, ES256_COMPACT_SIGNATURE_LEN,
};

const P256_COORDINATE_LEN: usize = 32;

const SAFE_LOCKED_REASON: &str = "platform DPoP signer is locked";
const SAFE_UNAVAILABLE_REASON: &str = "platform DPoP signer is unavailable";
const SAFE_INVALID_KEY_REASON: &str = "platform DPoP public key is invalid";
const SAFE_SIGNING_FAILED_REASON: &str = "platform DPoP ES256 signing failed";
const SAFE_UNEXPECTED_REASON: &str = "unexpected DPoP signer callback failure";

/// Public P-256 JWK returned by the platform ES256 DPoP signer across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDpopPublicJwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
}

/// Errors returned by the platform ES256 DPoP signer across UniFFI.
///
/// As defense in depth, [`DpopSignerBridgeAdapter`] discards foreign `reason` payloads and maps
/// every variant to a fixed safe reason string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiDpopSignerError {
    #[error("DPoP signer is locked: {reason}")]
    Locked { reason: String },
    #[error("DPoP signer unavailable: {reason}")]
    Unavailable { reason: String },
    #[error("invalid DPoP public key: {reason}")]
    InvalidPublicKey { reason: String },
    #[error("DPoP signing failed: {reason}")]
    SigningFailed { reason: String },
    #[error("unexpected DPoP signer failure: {reason}")]
    Unexpected { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiDpopSignerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Unexpected {
            reason: SAFE_UNEXPECTED_REASON.into(),
        }
    }
}

impl From<FfiDpopSignerError> for DpopSignerError {
    fn from(error: FfiDpopSignerError) -> Self {
        match error {
            FfiDpopSignerError::Locked { .. } => Self::Locked {
                reason: SAFE_LOCKED_REASON.into(),
            },
            FfiDpopSignerError::Unavailable { .. } => Self::Unavailable {
                reason: SAFE_UNAVAILABLE_REASON.into(),
            },
            FfiDpopSignerError::InvalidPublicKey { .. } => Self::InvalidPublicKey {
                reason: SAFE_INVALID_KEY_REASON.into(),
            },
            FfiDpopSignerError::SigningFailed { .. } => Self::SigningFailed {
                reason: SAFE_SIGNING_FAILED_REASON.into(),
            },
            FfiDpopSignerError::Unexpected { .. } => Self::Bridge {
                reason: SAFE_UNEXPECTED_REASON.into(),
            },
        }
    }
}

/// Platform-backed P-256 ES256 signer implemented by Swift and Kotlin (and Rust test doubles).
#[uniffi::export(with_foreign)]
pub trait DpopSignerBridge: Send + Sync {
    /// Return the active P-256 public JWK (`kty = "EC"`, `crv = "P-256"`, base64url `x`/`y`).
    fn public_key_jwk(&self) -> Result<FfiDpopPublicJwk, FfiDpopSignerError>;

    /// Sign the JWS signing input bytes with ES256 and return a 64-byte compact raw `r || s`.
    fn sign_es256(&self, signing_input: Vec<u8>) -> Result<Vec<u8>, FfiDpopSignerError>;
}

/// Panic-safe, fail-closed adapter exposing [`DpopSignerBridge`] as `goat2_client_core::DpopSigner`.
#[derive(Clone)]
pub struct DpopSignerBridgeAdapter {
    bridge: Arc<dyn DpopSignerBridge>,
}

impl DpopSignerBridgeAdapter {
    pub fn new(bridge: Arc<dyn DpopSignerBridge>) -> Self {
        Self { bridge }
    }

    pub fn bridge(&self) -> &Arc<dyn DpopSignerBridge> {
        &self.bridge
    }
}

fn is_valid_p256_coordinate(value: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(value.as_bytes())
        .is_ok_and(|decoded| decoded.len() == P256_COORDINATE_LEN)
}

impl DpopSigner for DpopSignerBridgeAdapter {
    fn public_key_jwk(&self) -> Result<DpopPublicKeyJwk, DpopSignerError> {
        let jwk = std::panic::catch_unwind(AssertUnwindSafe(|| self.bridge.public_key_jwk()))
            .map_err(|_| DpopSignerError::Bridge {
                reason: "DPoP signer public_key_jwk callback panicked".into(),
            })?
            .map_err(DpopSignerError::from)?;
        if jwk.kty != "EC"
            || jwk.crv != "P-256"
            || !is_valid_p256_coordinate(&jwk.x)
            || !is_valid_p256_coordinate(&jwk.y)
        {
            return Err(DpopSignerError::InvalidPublicKey {
                reason: "DPoP public JWK must be EC P-256 with 32-byte base64url x and y".into(),
            });
        }
        Ok(DpopPublicKeyJwk {
            kty: jwk.kty,
            crv: jwk.crv,
            x: jwk.x,
            y: jwk.y,
        })
    }

    fn sign_es256(&self, signing_input: &[u8]) -> Result<Vec<u8>, DpopSignerError> {
        if signing_input.is_empty() {
            return Err(DpopSignerError::SigningFailed {
                reason: "DPoP signing input cannot be empty".into(),
            });
        }
        let signature = std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.bridge.sign_es256(signing_input.to_vec())
        }))
        .map_err(|_| DpopSignerError::Bridge {
            reason: "DPoP signer sign_es256 callback panicked".into(),
        })?
        .map_err(DpopSignerError::from)?;
        if signature.len() != ES256_COMPACT_SIGNATURE_LEN {
            return Err(DpopSignerError::SigningFailed {
                reason: format!(
                    "ES256 signature must be {ES256_COMPACT_SIGNATURE_LEN} bytes (got {})",
                    signature.len()
                ),
            });
        }
        Ok(signature)
    }
}
