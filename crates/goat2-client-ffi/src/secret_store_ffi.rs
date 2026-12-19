//! Shared cross-lane UniFFI secret store seam (`M1-0`).
//!
//! Implemented by Swift (`Security.framework` Keychain, `whenProtectedDataAvailable`-gated) and
//! Kotlin (`EncryptedSharedPreferences`) and passed into `M1-A` (`ConnectionSupervisorHandle`) and
//! `M1-B` (`CloudAuthManagerHandle`).
//!
//! Invariants:
//! - Strictly synchronous foreign trait methods (no UniFFI async futures).
//! - Every foreign callback is isolated with `catch_unwind` and holds no locks.
//! - Secret values returned across FFI are immediately wrapped in `Zeroizing<String>`.
//! - Foreign exception descriptions are NEVER forwarded into displayable Rust/core errors; every
//!   error variant maps to a fixed safe reason string so foreign exceptions cannot leak secrets.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use goat2_client_core::{SecretStore, SecretStoreError};
use zeroize::Zeroizing;

const SAFE_LOCKED_REASON: &str = "platform secret store is locked";
const SAFE_UNAVAILABLE_REASON: &str = "platform secret store is unavailable";
const SAFE_INVALID_KEY_REASON: &str = "platform secret store rejected key";
const SAFE_STORAGE_REASON: &str = "platform secret store operation failed";
const SAFE_UNEXPECTED_REASON: &str = "unexpected secret store callback failure";

/// Errors returned by the platform secret store implementation across UniFFI.
///
/// Foreign implementations must never place raw secret values inside `reason`. As defense in depth,
/// [`SecretStoreBridgeAdapter`] discards foreign `reason` payloads and maps every variant to a
/// fixed safe reason string before surfacing [`SecretStoreError`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiSecretStoreError {
    /// Device protected data is locked (e.g., iOS locked background launch before unlock).
    #[error("secret store is locked: {reason}")]
    Locked { reason: String },
    /// Secret store backend is unavailable or failed initialization.
    #[error("secret store unavailable: {reason}")]
    Unavailable { reason: String },
    /// Key is empty or rejected by platform key validation.
    #[error("invalid secret key: {reason}")]
    InvalidKey { reason: String },
    /// Platform Keychain / Keystore read, write, or delete failed.
    #[error("secret store operation failed: {reason}")]
    Storage { reason: String },
    /// Unexpected foreign callback failure.
    #[error("unexpected secret store bridge failure: {reason}")]
    Unexpected { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiSecretStoreError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        // Never forward arbitrary foreign exception descriptions into displayable Rust errors.
        Self::Unexpected {
            reason: SAFE_UNEXPECTED_REASON.into(),
        }
    }
}

impl From<FfiSecretStoreError> for SecretStoreError {
    fn from(error: FfiSecretStoreError) -> Self {
        // Defense in depth: discard arbitrary foreign reason strings so secret-bearing exception
        // text from Swift/Kotlin can never propagate into Rust error messages or logs.
        match error {
            FfiSecretStoreError::Locked { .. } => Self::Locked {
                reason: SAFE_LOCKED_REASON.into(),
            },
            FfiSecretStoreError::Unavailable { .. } => Self::Unavailable {
                reason: SAFE_UNAVAILABLE_REASON.into(),
            },
            FfiSecretStoreError::InvalidKey { .. } => Self::InvalidKey {
                reason: SAFE_INVALID_KEY_REASON.into(),
            },
            FfiSecretStoreError::Storage { .. } => Self::Storage {
                reason: SAFE_STORAGE_REASON.into(),
            },
            FfiSecretStoreError::Unexpected { .. } => Self::Bridge {
                reason: SAFE_UNEXPECTED_REASON.into(),
            },
        }
    }
}

/// Platform-backed secret store implemented by Swift and Kotlin (and Rust test doubles).
#[uniffi::export(with_foreign)]
pub trait SecretStoreBridge: Send + Sync {
    /// Read the secret stored at `key`, returning `Ok(None)` when absent.
    fn get_secret(&self, key: String) -> Result<Option<String>, FfiSecretStoreError>;

    /// Persist or replace the secret stored at `key`.
    ///
    /// Note: UniFFI 0.33 foreign trait arguments require owned `String`, so `value` crosses FFI as
    /// a temporary `String` lowered into a `RustBuffer` rather than a `Zeroizing<String>`.
    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError>;

    /// Remove the secret stored at `key` (idempotent when absent).
    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError>;
}

/// Panic-safe adapter exposing a UniFFI [`SecretStoreBridge`] as a `goat2_client_core::SecretStore`.
#[derive(Clone)]
pub struct SecretStoreBridgeAdapter {
    bridge: Arc<dyn SecretStoreBridge>,
}

impl SecretStoreBridgeAdapter {
    pub fn new(bridge: Arc<dyn SecretStoreBridge>) -> Self {
        Self { bridge }
    }

    pub fn bridge(&self) -> &Arc<dyn SecretStoreBridge> {
        &self.bridge
    }
}

fn validate_key(key: &str) -> Result<(), SecretStoreError> {
    if key.is_empty() {
        return Err(SecretStoreError::InvalidKey {
            reason: "secret key cannot be empty".into(),
        });
    }
    Ok(())
}

impl SecretStore for SecretStoreBridgeAdapter {
    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, SecretStoreError> {
        validate_key(key)?;
        let result =
            std::panic::catch_unwind(AssertUnwindSafe(|| self.bridge.get_secret(key.to_owned())))
                .map_err(|_| SecretStoreError::Bridge {
                reason: "secret store get_secret callback panicked".into(),
            })?;
        match result {
            Ok(opt) => Ok(opt.map(Zeroizing::new)),
            Err(err) => Err(err.into()),
        }
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        validate_key(key)?;
        // Validate key before allocating the owned FFI transfer buffer for `value`.
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.bridge.set_secret(key.to_owned(), value.to_owned())
        }))
        .map_err(|_| SecretStoreError::Bridge {
            reason: "secret store set_secret callback panicked".into(),
        })?;
        result.map_err(Into::into)
    }

    fn delete_secret(&self, key: &str) -> Result<(), SecretStoreError> {
        validate_key(key)?;
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.bridge.delete_secret(key.to_owned())
        }))
        .map_err(|_| SecretStoreError::Bridge {
            reason: "secret store delete_secret callback panicked".into(),
        })?;
        result.map_err(Into::into)
    }
}
