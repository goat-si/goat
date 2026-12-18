//! UniFFI megazord seam for `M1-B` (`CloudAuthManagerHandle`, RFC 9449 DPoP & relay tokens).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/cloud_auth_ffi.rs` and
//! `crates/goat2-client-ffi/src/cloud_auth_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI calls (no async futures).
//! - Delegates token storage strictly to M1-0's [`SecretStoreBridge`] and ES256 signing strictly
//!   to [`DpopSignerBridge`], NEVER holding internal locks across foreign callbacks.
//! - Uses RustCrypto `sha2::Sha256` for `ath`/`jkt` and OS CSPRNG (`getrandom`) for UUIDv4 `jti`.
//! - Panic-contained, zero `unwrap()` in production paths, fixed-reason redacted error mapping.

mod types;

#[cfg(test)]
mod tests;

pub use goat2_client_core::cloud_auth::CloudAuthError;
pub use types::{
    FfiCloudAuthConfig, FfiCloudAuthError, FfiCloudSessionMeta, FfiCloudSessionState,
    FfiCloudTokensInput, FfiDpopProofRequest, FfiDpopProofResult, FfiOAuthCallbackResult,
    FfiRefreshStartOutcome, FfiRefreshTicket,
};

use crate::dpop_signer_ffi::{DpopSignerBridge, DpopSignerBridgeAdapter};
use crate::secret_store_ffi::{SecretStoreBridge, SecretStoreBridgeAdapter};
use goat2_client_core::cloud_auth::{
    CloudAuthConfig, CloudAuthSession, DpopHashProvider, RefreshTicket, StoredCloudTokens,
    TokenVault, compute_jwk_thumbprint, mint_dpop_proof,
};
use goat2_client_core::contracts::DpopSigner;
use sha2::{Digest, Sha256};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

/// RustCrypto `sha2::Sha256`-backed hash provider injected into `goat2-client-core::cloud_auth`.
struct Sha2DpopHasher;

impl DpopHashProvider for Sha2DpopHasher {
    fn sha256(&self, data: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }
}

/// Generate a cryptographically random RFC 4122 UUIDv4 string via OS CSPRNG (`getrandom`).
fn generate_csprng_jti() -> Result<String, FfiCloudAuthError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FfiCloudAuthError::DpopFailed {
        reason: "OS CSPRNG unavailable for DPoP jti".into(),
    })?;
    // RFC 4122 version 4 and variant 10xx bits.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}

/// Default strict HTTPS-only Cloud Auth configuration exported to Swift and Kotlin.
#[uniffi::export]
pub fn default_cloud_auth_config() -> FfiCloudAuthConfig {
    CloudAuthConfig::default().into()
}

/// Thread-safe, synchronous UniFFI facade coordinating Cloud Auth sessions, token refresh fencing,
/// and RFC 9449 DPoP proof minting over platform Keychain/Keystore and CryptoKit/JCA bridges.
#[derive(uniffi::Object)]
pub struct CloudAuthManagerHandle {
    session: Mutex<CloudAuthSession>,
    secret_store: SecretStoreBridgeAdapter,
    dpop_signer: DpopSignerBridgeAdapter,
}

impl CloudAuthManagerHandle {
    fn with_session<T, F>(&self, op: F) -> Result<T, FfiCloudAuthError>
    where
        F: FnOnce(&mut CloudAuthSession) -> Result<T, FfiCloudAuthError>,
    {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| FfiCloudAuthError::Poisoned)?;
        std::panic::catch_unwind(AssertUnwindSafe(|| op(&mut guard))).unwrap_or(Err(
            FfiCloudAuthError::Internal {
                reason: "unexpected cloud auth operation panic".into(),
            },
        ))
    }

    fn catch_io<T, F>(op: F) -> Result<T, FfiCloudAuthError>
    where
        F: FnOnce() -> Result<T, FfiCloudAuthError>,
    {
        std::panic::catch_unwind(AssertUnwindSafe(op)).unwrap_or(Err(FfiCloudAuthError::Internal {
            reason: "unexpected cloud auth bridge panic".into(),
        }))
    }
}

#[uniffi::export]
impl CloudAuthManagerHandle {
    /// Construct a manager bound to platform [`SecretStoreBridge`] and [`DpopSignerBridge`].
    #[uniffi::constructor]
    pub fn new(
        secret_store: Arc<dyn SecretStoreBridge>,
        dpop_signer: Arc<dyn DpopSignerBridge>,
        config: FfiCloudAuthConfig,
    ) -> Result<Arc<Self>, FfiCloudAuthError> {
        let core_cfg = CloudAuthConfig::try_from(config)?;
        let session = CloudAuthSession::new(core_cfg).map_err(FfiCloudAuthError::from)?;
        Ok(Arc::new(Self {
            session: Mutex::new(session),
            secret_store: SecretStoreBridgeAdapter::new(secret_store),
            dpop_signer: DpopSignerBridgeAdapter::new(dpop_signer),
        }))
    }

    /// Restore any persisted cloud session from the platform secret store.
    ///
    /// Releases the internal lock before calling `SecretStoreBridge` and verifies generation
    /// fencing on commit so a concurrent sign-in or sign-out is never clobbered.
    pub fn restore_session(
        &self,
        now_ms: u64,
    ) -> Result<Option<FfiCloudSessionMeta>, FfiCloudAuthError> {
        let expected_generation = self.with_session(|s| Ok(s.session_generation()))?;
        let loaded = Self::catch_io(|| {
            TokenVault::load_session(&self.secret_store).map_err(FfiCloudAuthError::from)
        })?;
        let Some((tokens, _stored_meta)) = loaded else {
            return Ok(None);
        };
        let meta = self.with_session(|s| {
            s.apply_restored(expected_generation, tokens, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;
        Ok(Some(meta.into()))
    }

    /// Persist and activate a newly authenticated cloud session.
    pub fn sign_in(
        &self,
        tokens: FfiCloudTokensInput,
        now_ms: u64,
    ) -> Result<FfiCloudSessionMeta, FfiCloudAuthError> {
        let core_tokens = StoredCloudTokens::from(tokens);
        core_tokens.validate().map_err(FfiCloudAuthError::from)?;

        let (pre_gen, meta) = self.with_session(|s| {
            let meta = core_tokens.to_meta(now_ms, s.config().refresh_skew_ms);
            Ok((s.session_generation(), meta))
        })?;

        Self::catch_io(|| {
            TokenVault::save_session(&self.secret_store, &core_tokens, &meta)
                .map_err(FfiCloudAuthError::from)
        })?;

        let commit_result = self.with_session(|s| {
            if s.session_generation() != pre_gen {
                let needs_wipe = s.current_access_token().is_none();
                return Ok(Err(needs_wipe));
            }
            let applied = s
                .apply_sign_in(core_tokens, now_ms)
                .map_err(FfiCloudAuthError::from)?;
            Ok(Ok(applied))
        })?;

        match commit_result {
            Ok(applied) => Ok(applied.into()),
            Err(needs_wipe) => {
                if needs_wipe {
                    let _ = Self::catch_io(|| {
                        TokenVault::wipe_session(&self.secret_store)
                            .map_err(FfiCloudAuthError::from)
                    });
                }
                Err(FfiCloudAuthError::Conflict {
                    reason: "cloud auth session changed during sign-in persistence".into(),
                })
            }
        }
    }

    /// Read non-secret metadata for the current session at `now_ms`.
    pub fn session_meta(
        &self,
        now_ms: u64,
    ) -> Result<Option<FfiCloudSessionMeta>, FfiCloudAuthError> {
        self.with_session(|s| Ok(s.metadata_at(now_ms).map(Into::into)))
    }

    /// Read the current high-level session state at `now_ms`.
    pub fn session_state(&self, now_ms: u64) -> Result<FfiCloudSessionState, FfiCloudAuthError> {
        self.with_session(|s| Ok(s.state_at(now_ms).into()))
    }

    /// Strictly validate an incoming mobile OAuth callback URL and constant-time `state`.
    pub fn verify_oauth_callback(
        &self,
        callback_url: String,
        expected_redirect_uri: String,
        expected_state: String,
    ) -> Result<FfiOAuthCallbackResult, FfiCloudAuthError> {
        self.with_session(|s| {
            s.verify_oauth_callback(&callback_url, &expected_redirect_uri, &expected_state)
                .map(Into::into)
                .map_err(FfiCloudAuthError::from)
        })
    }

    /// Enter the single-flight token refresh fence.
    pub fn begin_refresh(
        &self,
        now_ms: u64,
        force: bool,
    ) -> Result<FfiRefreshStartOutcome, FfiCloudAuthError> {
        self.with_session(|s| {
            s.begin_refresh(now_ms, force)
                .map(Into::into)
                .map_err(FfiCloudAuthError::from)
        })
    }

    /// Atomically persist and commit rotated tokens for a winning `ticket`.
    ///
    /// Rejects stale/superseded tickets before touching `SecretStore`, and cleans up if a
    /// concurrent `sign_out`/`mark_revoked` ran while `SecretStore` was being written.
    pub fn commit_refresh(
        &self,
        ticket: FfiRefreshTicket,
        new_tokens: FfiCloudTokensInput,
        now_ms: u64,
    ) -> Result<FfiCloudSessionMeta, FfiCloudAuthError> {
        let core_ticket = RefreshTicket::from(ticket);
        let core_tokens = StoredCloudTokens::from(new_tokens);

        let meta = self.with_session(|s| {
            s.validate_refresh_commit(core_ticket, &core_tokens, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;

        Self::catch_io(|| {
            TokenVault::save_session(&self.secret_store, &core_tokens, &meta)
                .map_err(FfiCloudAuthError::from)
        })?;

        let applied = self.with_session(|s| {
            match s.apply_refresh_commit(core_ticket, core_tokens, now_ms) {
                Ok(committed) => Ok(Ok(committed)),
                Err(_) => Ok(Err(s.current_access_token().is_none())),
            }
        })?;

        match applied {
            Ok(committed) => Ok(committed.into()),
            Err(needs_wipe) => {
                if needs_wipe {
                    let _ = Self::catch_io(|| {
                        TokenVault::wipe_session(&self.secret_store)
                            .map_err(FfiCloudAuthError::from)
                    });
                }
                Err(FfiCloudAuthError::Conflict {
                    reason: "cloud auth refresh ticket was superseded".into(),
                })
            }
        }
    }

    /// Release the single-flight refresh fence if `ticket` still owns it (e.g. after HTTP error).
    pub fn abort_refresh(&self, ticket: FfiRefreshTicket) -> Result<bool, FfiCloudAuthError> {
        let core_ticket = RefreshTicket::from(ticket);
        self.with_session(|s| Ok(s.abort_refresh(core_ticket)))
    }

    /// Record a server-supplied `DPoP-Nonce` header for the normalized origin of `target_url`.
    pub fn record_dpop_nonce(
        &self,
        target_url: String,
        nonce: String,
    ) -> Result<String, FfiCloudAuthError> {
        self.with_session(|s| {
            s.record_dpop_nonce(&target_url, &nonce)
                .map_err(FfiCloudAuthError::from)
        })
    }

    /// Mint an RFC 9449 DPoP proof JWT signed by the platform [`DpopSignerBridge`].
    ///
    /// Generates a fresh CSPRNG UUIDv4 `jti`, uses RustCrypto `sha2::Sha256` for `ath`/`jkt`, and
    /// drops the internal lock before invoking the platform signer callback.
    pub fn mint_dpop_proof(
        &self,
        request: FfiDpopProofRequest,
        issued_at_secs: u64,
        bind_access_token: bool,
    ) -> Result<FfiDpopProofResult, FfiCloudAuthError> {
        let jti = generate_csprng_jti()?;
        let (input, policy) = self.with_session(|s| {
            let input = s
                .prepare_dpop_input(request.into(), jti, issued_at_secs, bind_access_token)
                .map_err(FfiCloudAuthError::from)?;
            Ok((input, s.config().origin_policy))
        })?;

        Self::catch_io(|| {
            mint_dpop_proof(&input, policy, &self.dpop_signer, &Sha2DpopHasher)
                .map(Into::into)
                .map_err(FfiCloudAuthError::from)
        })
    }

    /// Compute the RFC 7638 SHA-256 thumbprint (`jkt`) of the active platform DPoP public key.
    pub fn public_key_thumbprint(&self) -> Result<String, FfiCloudAuthError> {
        Self::catch_io(|| {
            let jwk = self
                .dpop_signer
                .public_key_jwk()
                .map_err(CloudAuthError::from)
                .map_err(FfiCloudAuthError::from)?;
            compute_jwk_thumbprint(&jwk, &Sha2DpopHasher).map_err(FfiCloudAuthError::from)
        })
    }

    /// Immediately fence in-flight refreshes, drop in-memory tokens, and wipe persisted secrets.
    pub fn sign_out(&self) -> Result<(), FfiCloudAuthError> {
        let _ = self.with_session(|s| s.apply_sign_out().map_err(FfiCloudAuthError::from))?;
        Self::catch_io(|| {
            TokenVault::wipe_session(&self.secret_store).map_err(FfiCloudAuthError::from)
        })
    }

    /// Mark the session revoked, drop in-memory tokens, and wipe persisted secrets.
    pub fn mark_revoked(&self) -> Result<(), FfiCloudAuthError> {
        let _ = self.with_session(|s| s.apply_revoked().map_err(FfiCloudAuthError::from))?;
        Self::catch_io(|| {
            TokenVault::wipe_session(&self.secret_store).map_err(FfiCloudAuthError::from)
        })
    }
}
