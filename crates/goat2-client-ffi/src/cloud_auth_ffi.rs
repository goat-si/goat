//! UniFFI megazord seam for `M1-B` (`CloudAuthManagerHandle`, RFC 9449 DPoP & relay tokens).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/cloud_auth_ffi.rs` and
//! `crates/goat2-client-ffi/src/cloud_auth_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI calls (no async futures).
//! - One authoritative [`CloudAuthSession`] per stable `vault_namespace` (shared across all handles
//!   and independent of UniFFI per-lift foreign proxy allocations).
//! - Never holds internal locks across foreign [`SecretStoreBridge`] or [`DpopSignerBridge`] calls.
//! - Supports a non-secret durable `pending_wipe_marker_path` file (available even while platform
//!   Keychain/Keystore is locked) so failed sign-out/revocation wipes block cold-start restore.
//! - Uses RustCrypto `sha2::Sha256` for `ath`/`jkt` and OS CSPRNG (`getrandom`) for UUIDv4 `jti`.

mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_vault;

pub use goat2_client_core::cloud_auth::CloudAuthError;
pub use types::{
    FfiCloudAuthConfig, FfiCloudAuthError, FfiCloudSessionMeta, FfiCloudSessionState,
    FfiCloudTokensInput, FfiDpopProofResult, FfiOAuthCallbackResult, FfiRefreshStartOutcome,
    FfiRefreshTicket,
};

use crate::dpop_signer_ffi::{DpopSignerBridge, DpopSignerBridgeAdapter};
use crate::secret_store_ffi::{SecretStoreBridge, SecretStoreBridgeAdapter};
use goat2_client_core::cloud_auth::{
    CloudAuthConfig, CloudAuthSession, DpopHashProvider, DpopProofRequest, RefreshTicket,
    TokenVault, compute_jwk_thumbprint, mint_dpop_proof,
};
use goat2_client_core::contracts::DpopSigner;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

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

/// Process-wide authoritative session registry keyed by stable `vault_namespace`.
///
/// Multiple handles (and distinct UniFFI foreign proxy allocations) targeting the same vault
/// namespace share one authoritative session, generation counter, refresh slot, vault-op lease,
/// and teardown/revocation latch.
fn shared_vault_registry() -> &'static Mutex<BTreeMap<String, Arc<Mutex<CloudAuthSession>>>> {
    static REGISTRY: OnceLock<Mutex<BTreeMap<String, Arc<Mutex<CloudAuthSession>>>>> =
        OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn get_or_create_shared_session(
    core_cfg: CloudAuthConfig,
) -> Result<Arc<Mutex<CloudAuthSession>>, FfiCloudAuthError> {
    let mut reg = shared_vault_registry()
        .lock()
        .map_err(|_| FfiCloudAuthError::Poisoned)?;
    if let Some(existing) = reg.get(&core_cfg.vault_namespace) {
        return Ok(Arc::clone(existing));
    }
    let ns = core_cfg.vault_namespace.clone();
    let session = Arc::new(Mutex::new(
        CloudAuthSession::new(core_cfg).map_err(FfiCloudAuthError::from)?,
    ));
    reg.insert(ns, Arc::clone(&session));
    Ok(session)
}

fn validate_marker_path(raw: Option<String>) -> Result<Option<PathBuf>, FfiCloudAuthError> {
    let Some(path) = raw else {
        return Ok(None);
    };
    if path.is_empty() || path.chars().any(|c| c.is_control()) {
        return Err(FfiCloudAuthError::InvalidInput {
            reason: "invalid pending wipe marker path".into(),
        });
    }
    Ok(Some(PathBuf::from(path)))
}

fn write_pending_wipe_marker(path: &Path, revoked: bool) -> Result<(), FfiCloudAuthError> {
    let body = if revoked {
        "{\"v\":1,\"revoked\":true}\n"
    } else {
        "{\"v\":1,\"revoked\":false}\n"
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to prepare pending wipe marker directory".into(),
        })?;
    }
    std::fs::write(path, body).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
        reason: "failed to persist pending wipe marker".into(),
    })
}

fn read_pending_wipe_marker(path: &Path) -> Result<Option<bool>, FfiCloudAuthError> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(Some(content.contains("\"revoked\":true"))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect pending wipe marker".into(),
        }),
    }
}

fn clear_pending_wipe_marker(path: &Path) -> Result<(), FfiCloudAuthError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to clear pending wipe marker".into(),
        }),
    }
}

/// Generate a cryptographically random RFC 4122 UUIDv4 string via OS CSPRNG (`getrandom`).
fn generate_csprng_jti() -> Result<String, FfiCloudAuthError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FfiCloudAuthError::DpopFailed {
        reason: "OS CSPRNG unavailable for DPoP jti".into(),
    })?;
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

/// Thread-safe, synchronous UniFFI facade coordinating Cloud Auth sessions, single-flight token
/// refresh fencing, and RFC 9449 DPoP proof minting over platform Keychain/Keystore and CryptoKit/JCA.
#[derive(uniffi::Object)]
pub struct CloudAuthManagerHandle {
    session: Arc<Mutex<CloudAuthSession>>,
    secret_store: SecretStoreBridgeAdapter,
    dpop_signer: DpopSignerBridgeAdapter,
    pending_wipe_marker: Option<PathBuf>,
}

impl CloudAuthManagerHandle {
    fn with_session<T, F>(&self, op: F) -> Result<T, FfiCloudAuthError>
    where
        F: FnOnce(&mut CloudAuthSession) -> Result<T, FfiCloudAuthError>,
    {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = self
                .session
                .lock()
                .map_err(|_| FfiCloudAuthError::Poisoned)?;
            op(&mut guard)
        }))
        .unwrap_or(Err(FfiCloudAuthError::Poisoned))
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
        let pending_wipe_marker = validate_marker_path(config.pending_wipe_marker_path.clone())?;
        let core_cfg = CloudAuthConfig::try_from(config)?;
        let session = get_or_create_shared_session(core_cfg)?;
        Ok(Arc::new(Self {
            session,
            secret_store: SecretStoreBridgeAdapter::new(secret_store),
            dpop_signer: DpopSignerBridgeAdapter::new(dpop_signer),
            pending_wipe_marker,
        }))
    }

    /// Restore any persisted cloud session from the platform secret store.
    ///
    /// Checks any durable `pending_wipe_marker_path` first (blocking restore after an incomplete
    /// teardown even across cold restarts) and holds an exclusive non-blocking session vault lease
    /// without holding the mutex across foreign callbacks.
    pub fn restore_session(
        &self,
        now_ms: u64,
    ) -> Result<Option<FfiCloudSessionMeta>, FfiCloudAuthError> {
        let lease = self.with_session(|s| s.begin_restore_op().map_err(FfiCloudAuthError::from))?;

        if let Some(marker) = &self.pending_wipe_marker {
            match read_pending_wipe_marker(marker) {
                Ok(Some(revoked)) => {
                    let _ = self.with_session(|s| {
                        s.cancel_vault_op(lease);
                        let _ = s.latch_pending_wipe(revoked);
                        Ok(())
                    });
                    return Err(FfiCloudAuthError::Conflict {
                        reason: "pending credential wipe must complete before restore".into(),
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    let _ = self.with_session(|s| {
                        s.cancel_vault_op(lease);
                        Ok(())
                    });
                    return Err(err);
                }
            }
        }

        let loaded = match Self::catch_io(|| {
            TokenVault::load_session(&self.secret_store).map_err(FfiCloudAuthError::from)
        }) {
            Ok(val) => val,
            Err(err) => {
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    Ok(())
                });
                return Err(err);
            }
        };

        let meta = self.with_session(|s| {
            s.finish_restore_op(lease, loaded, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;
        Ok(meta.map(Into::into))
    }

    /// Persist and activate a newly authenticated cloud session atomically.
    pub fn sign_in(
        &self,
        tokens: Arc<FfiCloudTokensInput>,
        now_ms: u64,
    ) -> Result<FfiCloudSessionMeta, FfiCloudAuthError> {
        let core_tokens = tokens.to_core();
        let lease = self.with_session(|s| {
            s.begin_sign_in_op(&core_tokens)
                .map_err(FfiCloudAuthError::from)
        })?;

        if let Err(err) = Self::catch_io(|| {
            TokenVault::save_session(&self.secret_store, &core_tokens)
                .map_err(FfiCloudAuthError::from)
        }) {
            let _ = self.with_session(|s| {
                s.cancel_vault_op(lease);
                Ok(())
            });
            return Err(err);
        }

        if let Some(marker) = &self.pending_wipe_marker
            && let Err(err) = clear_pending_wipe_marker(marker)
        {
            let _ = self.with_session(|s| {
                s.cancel_vault_op(lease);
                Ok(())
            });
            return Err(err);
        }

        let applied = self.with_session(|s| {
            s.finish_sign_in_op(lease, core_tokens, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;
        Ok(applied.into())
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
    ) -> Result<Arc<FfiOAuthCallbackResult>, FfiCloudAuthError> {
        self.with_session(|s| {
            s.verify_oauth_callback(&callback_url, &expected_redirect_uri, &expected_state)
                .map(|out| Arc::new(FfiOAuthCallbackResult::from(out)))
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
    pub fn commit_refresh(
        &self,
        ticket: FfiRefreshTicket,
        new_tokens: Arc<FfiCloudTokensInput>,
        now_ms: u64,
    ) -> Result<FfiCloudSessionMeta, FfiCloudAuthError> {
        let core_ticket = RefreshTicket::from(ticket);
        let core_tokens = new_tokens.to_core();
        let lease = self.with_session(|s| {
            s.begin_commit_refresh_op(core_ticket, &core_tokens)
                .map_err(FfiCloudAuthError::from)
        })?;

        if let Err(err) = Self::catch_io(|| {
            TokenVault::save_session(&self.secret_store, &core_tokens)
                .map_err(FfiCloudAuthError::from)
        }) {
            let _ = self.with_session(|s| {
                s.cancel_vault_op(lease);
                Ok(())
            });
            return Err(err);
        }

        let committed = self.with_session(|s| {
            s.finish_commit_refresh_op(lease, core_ticket, core_tokens, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;
        Ok(committed.into())
    }

    /// Release the single-flight refresh fence if `ticket` still owns it and is not committing.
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
    pub fn mint_dpop_proof(
        &self,
        http_method: String,
        target_url: String,
        nonce: Option<String>,
        issued_at_secs: u64,
        bind_access_token: bool,
    ) -> Result<Arc<FfiDpopProofResult>, FfiCloudAuthError> {
        let jti = generate_csprng_jti()?;
        let (plan, policy) = self.with_session(|s| {
            let plan = s
                .prepare_dpop_mint(
                    DpopProofRequest {
                        http_method,
                        target_url,
                        nonce,
                    },
                    jti,
                    issued_at_secs,
                    bind_access_token,
                )
                .map_err(FfiCloudAuthError::from)?;
            Ok((plan, s.config().origin_policy))
        })?;

        let minted = Self::catch_io(|| {
            mint_dpop_proof(&plan.input, policy, &self.dpop_signer, &Sha2DpopHasher)
                .map_err(FfiCloudAuthError::from)
        })?;

        self.with_session(|s| {
            s.verify_dpop_mint_fresh(&plan)
                .map_err(FfiCloudAuthError::from)
        })?;

        Ok(Arc::new(FfiDpopProofResult::from(minted)))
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

    /// Immediately latch teardown, drop in-memory tokens, and wipe persisted secrets.
    pub fn sign_out(&self) -> Result<(), FfiCloudAuthError> {
        self.run_teardown(false)
    }

    /// Immediately latch revocation, drop in-memory tokens, and wipe persisted secrets.
    pub fn mark_revoked(&self) -> Result<(), FfiCloudAuthError> {
        self.run_teardown(true)
    }
}

impl CloudAuthManagerHandle {
    fn run_teardown(&self, revoked: bool) -> Result<(), FfiCloudAuthError> {
        let lease = self.with_session(|s| {
            s.begin_teardown_op(revoked)
                .map_err(FfiCloudAuthError::from)
        })?;

        if let Some(marker) = &self.pending_wipe_marker
            && let Err(err) = write_pending_wipe_marker(marker, revoked)
        {
            let _ = self.with_session(|s| {
                s.finish_teardown_op(lease, false);
                Ok(())
            });
            return Err(err);
        }

        let wipe_res = Self::catch_io(|| {
            TokenVault::wipe_session(&self.secret_store).map_err(FfiCloudAuthError::from)
        });

        let final_res = match (wipe_res, &self.pending_wipe_marker) {
            (Ok(()), Some(marker)) => clear_pending_wipe_marker(marker),
            (res, _) => res,
        };

        let _ = self.with_session(|s| {
            s.finish_teardown_op(lease, final_res.is_ok());
            Ok(())
        });
        final_res
    }
}
