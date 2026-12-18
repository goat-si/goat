//! UniFFI megazord seam for `M1-B` (`CloudAuthManagerHandle`, RFC 9449 DPoP & relay tokens).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/cloud_auth_ffi.rs` and
//! `crates/goat2-client-ffi/src/cloud_auth_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI calls (no async futures).
//! - One authoritative [`CloudAuthSession`], [`SecretStoreBridgeAdapter`], [`DpopSignerBridgeAdapter`],
//!   immutable security policy, and stable state directory per `vault_namespace` (conflicting
//!   constructors fail closed with `Conflict`; forwarding proxies coordinate seamlessly).
//! - Disjoint `SecretStore` keys derived per `vault_namespace` (default namespace preserves legacy
//!   keys; non-default namespaces are isolated even when sharing one `SecretStore`).
//! - Namespace-isolated, case-safe durable transaction & pending-wipe markers inside a required
//!   stable absolute state directory (never falling back to ephemeral temp dirs); `sign_in` stages
//!   writes behind a durable `PendingSignIn` marker and surfaces rollback failures explicitly.
//! - Never holds internal locks across foreign [`SecretStoreBridge`] or [`DpopSignerBridge`] calls.

mod marker;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_restart;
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
use marker::{
    StateMarkerKind, clear_state_marker, marker_path_for, read_state_marker, resolve_state_dir,
    write_state_marker,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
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

struct SharedVaultEntry {
    session: Arc<Mutex<CloudAuthSession>>,
    bound_config: CloudAuthConfig,
    bound_state_dir: PathBuf,
    authoritative_store: Arc<SecretStoreBridgeAdapter>,
    authoritative_signer: Arc<DpopSignerBridgeAdapter>,
}

struct BoundVault {
    session: Arc<Mutex<CloudAuthSession>>,
    authoritative_store: Arc<SecretStoreBridgeAdapter>,
    authoritative_signer: Arc<DpopSignerBridgeAdapter>,
}

/// Process-wide authoritative vault registry keyed by stable `vault_namespace`.
///
/// Binds one authoritative session, storage adapter, signer adapter, immutable security policy
/// (`allow_loopback_http`, skew, nonce cap), and state directory per namespace. Subsequent handles
/// with conflicting settings fail closed with `Conflict`, while matching handles share the single
/// authoritative storage/signer adapters (preserving forwarding proxy support without split-brain).
fn shared_vault_registry() -> &'static Mutex<BTreeMap<String, SharedVaultEntry>> {
    static REGISTRY: OnceLock<Mutex<BTreeMap<String, SharedVaultEntry>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn get_or_create_shared_vault(
    core_cfg: CloudAuthConfig,
    state_dir: PathBuf,
    secret_store: Arc<dyn SecretStoreBridge>,
    dpop_signer: Arc<dyn DpopSignerBridge>,
) -> Result<BoundVault, FfiCloudAuthError> {
    let mut reg = shared_vault_registry()
        .lock()
        .map_err(|_| FfiCloudAuthError::Poisoned)?;
    if let Some(existing) = reg.get(&core_cfg.vault_namespace) {
        if existing.bound_config != core_cfg || existing.bound_state_dir != state_dir {
            return Err(FfiCloudAuthError::Conflict {
                reason:
                    "vault namespace is already bound to a different security policy or state dir"
                        .into(),
            });
        }
        return Ok(BoundVault {
            session: Arc::clone(&existing.session),
            authoritative_store: Arc::clone(&existing.authoritative_store),
            authoritative_signer: Arc::clone(&existing.authoritative_signer),
        });
    }
    let ns = core_cfg.vault_namespace.clone();
    let session = Arc::new(Mutex::new(
        CloudAuthSession::new(core_cfg.clone()).map_err(FfiCloudAuthError::from)?,
    ));
    let authoritative_store = Arc::new(SecretStoreBridgeAdapter::new(secret_store));
    let authoritative_signer = Arc::new(DpopSignerBridgeAdapter::new(dpop_signer));
    reg.insert(
        ns,
        SharedVaultEntry {
            session: Arc::clone(&session),
            bound_config: core_cfg,
            bound_state_dir: state_dir,
            authoritative_store: Arc::clone(&authoritative_store),
            authoritative_signer: Arc::clone(&authoritative_signer),
        },
    );
    Ok(BoundVault {
        session,
        authoritative_store,
        authoritative_signer,
    })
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
    vault_namespace: String,
    secret_store: Arc<SecretStoreBridgeAdapter>,
    dpop_signer: Arc<DpopSignerBridgeAdapter>,
    marker_path: PathBuf,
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
        let explicit_dir = config.state_dir_path.clone();
        let core_cfg = CloudAuthConfig::try_from(config)?;
        let vault_namespace = core_cfg.vault_namespace.clone();
        let state_dir = resolve_state_dir(explicit_dir)?;
        let marker_path = marker_path_for(&state_dir, &vault_namespace);
        let bound = get_or_create_shared_vault(core_cfg, state_dir, secret_store, dpop_signer)?;
        Ok(Arc::new(Self {
            session: bound.session,
            vault_namespace,
            secret_store: bound.authoritative_store,
            dpop_signer: bound.authoritative_signer,
            marker_path,
        }))
    }

    /// Restore any persisted cloud session from the platform secret store.
    ///
    /// Inspects the namespace-isolated durable state marker first so any incomplete teardown or
    /// interrupted `sign_in` blocks cold-start restore until wipe completes or explicit `sign_in`.
    pub fn restore_session(
        &self,
        now_ms: u64,
    ) -> Result<Option<FfiCloudSessionMeta>, FfiCloudAuthError> {
        let lease = self.with_session(|s| s.begin_restore_op().map_err(FfiCloudAuthError::from))?;

        match read_state_marker(&self.marker_path, &self.vault_namespace) {
            Ok(Some(kind)) => {
                let revoked = matches!(kind, StateMarkerKind::PendingWipe { revoked: true });
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    let _ = s.latch_pending_wipe(revoked);
                    Ok(())
                });
                return Err(FfiCloudAuthError::Conflict {
                    reason: "pending credential operation must complete before restore".into(),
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

        let loaded = match Self::catch_io(|| {
            TokenVault::load_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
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

    /// Persist and activate a newly authenticated cloud session with two-phase durable WAL state.
    ///
    /// Stages a durable `PendingSignIn` marker BEFORE mutating `SecretStore` and clears it only
    /// after persistence succeeds. If finalization fails, retains the marker, attempts rollback
    /// wipe, invalidates live credentials, latches recovery, and surfaces rollback failures.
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

        let prior_marker = match read_state_marker(&self.marker_path, &self.vault_namespace) {
            Ok(prior) => prior,
            Err(err) => {
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    Ok(())
                });
                return Err(err);
            }
        };

        if let Err(err) = write_state_marker(
            &self.marker_path,
            &self.vault_namespace,
            StateMarkerKind::PendingSignIn,
        ) {
            let _ = self.with_session(|s| {
                s.cancel_vault_op(lease);
                Ok(())
            });
            return Err(err);
        }

        if let Err(save_err) = Self::catch_io(|| {
            TokenVault::save_session_for(
                self.secret_store.as_ref(),
                &self.vault_namespace,
                &core_tokens,
            )
            .map_err(FfiCloudAuthError::from)
        }) {
            if let Some(prior) = prior_marker {
                let _ = write_state_marker(&self.marker_path, &self.vault_namespace, prior);
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    Ok(())
                });
                return Err(save_err);
            }
            if clear_state_marker(&self.marker_path, &self.vault_namespace).is_err() {
                let _ = self.with_session(|s| {
                    s.fail_sign_in_and_latch_recovery(lease);
                    Ok(())
                });
                return Err(FfiCloudAuthError::SecretStoreFailed {
                    reason: "sign-in write failed and transaction marker cleanup failed".into(),
                });
            }
            let _ = self.with_session(|s| {
                s.cancel_vault_op(lease);
                Ok(())
            });
            return Err(save_err);
        }

        if let Err(clear_err) = clear_state_marker(&self.marker_path, &self.vault_namespace) {
            let rollback_res = Self::catch_io(|| {
                TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                    .map_err(FfiCloudAuthError::from)
            });
            let _ = self.with_session(|s| {
                s.fail_sign_in_and_latch_recovery(lease);
                Ok(())
            });
            return match rollback_res {
                Ok(()) => Err(clear_err),
                Err(FfiCloudAuthError::SecretStoreLocked { .. }) => {
                    Err(FfiCloudAuthError::SecretStoreLocked {
                        reason:
                            "sign-in finalization and secret store rollback blocked while locked"
                                .into(),
                    })
                }
                Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
                    reason: "sign-in finalization failed and secret store rollback failed".into(),
                }),
            };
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
            TokenVault::save_session_for(
                self.secret_store.as_ref(),
                &self.vault_namespace,
                &core_tokens,
            )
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
            mint_dpop_proof(
                &plan.input,
                policy,
                self.dpop_signer.as_ref(),
                &Sha2DpopHasher,
            )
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

        // Always attempt credential deletion even if marker creation fails, while surfacing any
        // error and retaining the failure latch so credentials never remain restorable.
        let marker_write_res = write_state_marker(
            &self.marker_path,
            &self.vault_namespace,
            StateMarkerKind::PendingWipe { revoked },
        );
        let wipe_res = Self::catch_io(|| {
            TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });

        let final_res = match (marker_write_res, wipe_res) {
            (Ok(()), Ok(())) => clear_state_marker(&self.marker_path, &self.vault_namespace),
            (Err(marker_err), Ok(())) => Err(marker_err),
            (_, Err(wipe_err)) => Err(wipe_err),
        };

        let _ = self.with_session(|s| {
            s.finish_teardown_op(lease, final_res.is_ok());
            Ok(())
        });
        final_res
    }
}
