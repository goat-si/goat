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
//! - Namespace-isolated, case-safe durable positive-commit (`Committed { commit_id }`) and
//!   `PendingWipe` state records inside a required stable absolute state directory (never falling
//!   back to ephemeral temp dirs); `sign_in` and `commit_refresh` tag bundles with a unique CSPRNG
//!   `commit_id` and publish matching positive `Committed` evidence only after storage succeeds,
//!   surfacing rollback and durability failures explicitly.
//! - Never holds internal locks across foreign [`SecretStoreBridge`] or [`DpopSignerBridge`] calls.

mod marker;
mod marker_fs;
mod types;
mod vault_tx;

#[cfg(test)]
mod restart_tests;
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
use marker::{
    StateRecord, clear_state_record, marker_path_for, read_state_record, resolve_state_dir,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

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

/// Hard ceiling on distinct vault namespaces registered process-wide. Existing namespace policy
/// bindings remain immutable forever (never evicted) so a conflicting security policy can never
/// slip in after churn; once capacity is reached, new distinct namespaces fail closed with Conflict.
const MAX_VAULT_NAMESPACES: usize = 256;
const INCARNATION_SHIFT: u32 = 32;
const CORE_GEN_MASK: u64 = (1u64 << INCARNATION_SHIFT) - 1;

pub(super) struct BoundVault {
    pub(super) session: Mutex<CloudAuthSession>,
    pub(super) authoritative_store: SecretStoreBridgeAdapter,
    pub(super) authoritative_signer: DpopSignerBridgeAdapter,
    /// Monotonic per-namespace vault incarnation incremented whenever all handles drop and a fresh
    /// `CloudAuthSession` is built, fencing old `FfiRefreshTicket`s across handle recreations.
    pub(super) incarnation: u64,
}

struct SharedVaultEntry {
    /// Single atomic weak reference to the live `BoundVault`. Eliminates partial weak upgrades and
    /// guarantees zero foreign bridge destructors ever execute under `shared_vault_registry()` lock.
    live: Weak<BoundVault>,
    bound_config: CloudAuthConfig,
    bound_state_dir: PathBuf,
    next_incarnation: u64,
}

#[derive(Default)]
struct SharedVaultRegistry {
    entries: BTreeMap<String, SharedVaultEntry>,
}

/// Process-wide authoritative vault registry keyed by stable `vault_namespace`.
///
/// Binds one authoritative session, storage adapter, signer adapter, immutable security policy
/// (`allow_loopback_http`, skew, nonce cap), and state directory per namespace. Subsequent handles
/// with conflicting settings fail closed with `Conflict`, while matching live handles share the
/// single authoritative storage/signer adapters via a single `Weak<BoundVault>` (zero bridge pinning
/// once all handles for a namespace drop, and monotonic incarnation fencing on recreate).
fn shared_vault_registry() -> &'static Mutex<SharedVaultRegistry> {
    static REGISTRY: OnceLock<Mutex<SharedVaultRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(SharedVaultRegistry::default()))
}

type ForeignBridgePair = (Arc<dyn SecretStoreBridge>, Arc<dyn DpopSignerBridge>);
type VaultBindOutcome = Result<
    (Arc<BoundVault>, Option<ForeignBridgePair>),
    (
        FfiCloudAuthError,
        Arc<dyn SecretStoreBridge>,
        Arc<dyn DpopSignerBridge>,
    ),
>;

fn get_or_create_shared_vault(
    core_cfg: CloudAuthConfig,
    state_dir: PathBuf,
    secret_store: Arc<dyn SecretStoreBridge>,
    dpop_signer: Arc<dyn DpopSignerBridge>,
) -> Result<Arc<BoundVault>, FfiCloudAuthError> {
    let outcome: VaultBindOutcome = {
        let mut reg = shared_vault_registry()
            .lock()
            .map_err(|_| FfiCloudAuthError::Poisoned)?;
        if let Some(existing) = reg.entries.get_mut(&core_cfg.vault_namespace) {
            if existing.bound_config != core_cfg || existing.bound_state_dir != state_dir {
                Err((
                    FfiCloudAuthError::Conflict {
                        reason:
                            "vault namespace is already bound to a different security policy or state dir"
                                .into(),
                    },
                    secret_store,
                    dpop_signer,
                ))
            } else if let Some(vault) = existing.live.upgrade() {
                Ok((vault, Some((secret_store, dpop_signer))))
            } else {
                // All previous handles for this namespace have dropped; rebind fresh bridges under
                // the same immutable policy and a fresh monotonic incarnation.
                match CloudAuthSession::new(core_cfg) {
                    Ok(fresh_session) => {
                        let incarnation = existing.next_incarnation;
                        if incarnation > CORE_GEN_MASK {
                            Err((
                                FfiCloudAuthError::Conflict {
                                    reason: "vault incarnation space exhausted".into(),
                                },
                                secret_store,
                                dpop_signer,
                            ))
                        } else {
                            existing.next_incarnation = existing.next_incarnation.saturating_add(1);
                            let vault = Arc::new(BoundVault {
                                session: Mutex::new(fresh_session),
                                authoritative_store: SecretStoreBridgeAdapter::new(secret_store),
                                authoritative_signer: DpopSignerBridgeAdapter::new(dpop_signer),
                                incarnation,
                            });
                            existing.live = Arc::downgrade(&vault);
                            Ok((vault, None))
                        }
                    }
                    Err(err) => Err((FfiCloudAuthError::from(err), secret_store, dpop_signer)),
                }
            }
        } else if reg.entries.len() >= MAX_VAULT_NAMESPACES {
            Err((
                FfiCloudAuthError::Conflict {
                    reason: "cloud auth vault namespace registry capacity reached".into(),
                },
                secret_store,
                dpop_signer,
            ))
        } else {
            let ns = core_cfg.vault_namespace.clone();
            match CloudAuthSession::new(core_cfg.clone()) {
                Ok(fresh_session) => {
                    let vault = Arc::new(BoundVault {
                        session: Mutex::new(fresh_session),
                        authoritative_store: SecretStoreBridgeAdapter::new(secret_store),
                        authoritative_signer: DpopSignerBridgeAdapter::new(dpop_signer),
                        incarnation: 0,
                    });
                    reg.entries.insert(
                        ns,
                        SharedVaultEntry {
                            live: Arc::downgrade(&vault),
                            bound_config: core_cfg,
                            bound_state_dir: state_dir,
                            next_incarnation: 1,
                        },
                    );
                    Ok((vault, None))
                }
                Err(err) => Err((FfiCloudAuthError::from(err), secret_store, dpop_signer)),
            }
        }
    };
    // Always drop unused foreign bridge handles completely outside the registry mutex and inside
    // `catch_unwind` so foreign destructors can never deadlock or unwind across FFI.
    match outcome {
        Ok((bound, unused)) => {
            if let Some(unused_bridges) = unused {
                let _ = std::panic::catch_unwind(AssertUnwindSafe(move || drop(unused_bridges)));
            }
            Ok(bound)
        }
        Err((err, store, signer)) => {
            let _ = std::panic::catch_unwind(AssertUnwindSafe(move || drop((store, signer))));
            Err(err)
        }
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
    pub(super) vault: Option<Arc<BoundVault>>,
    pub(super) vault_namespace: String,
    pub(super) marker_path: PathBuf,
}

impl Drop for CloudAuthManagerHandle {
    fn drop(&mut self) {
        if let Some(vault) = self.vault.take() {
            let _ = std::panic::catch_unwind(AssertUnwindSafe(move || drop(vault)));
        }
    }
}

impl CloudAuthManagerHandle {
    fn vault_ref(&self) -> Result<&BoundVault, FfiCloudAuthError> {
        self.vault.as_deref().ok_or(FfiCloudAuthError::Poisoned)
    }

    pub(super) fn secret_store_ref(&self) -> Result<&SecretStoreBridgeAdapter, FfiCloudAuthError> {
        Ok(&self.vault_ref()?.authoritative_store)
    }

    fn dpop_signer_ref(&self) -> Result<&DpopSignerBridgeAdapter, FfiCloudAuthError> {
        Ok(&self.vault_ref()?.authoritative_signer)
    }

    fn encode_ticket_generation(&self, core_gen: u64) -> Result<u64, FfiCloudAuthError> {
        if core_gen > CORE_GEN_MASK {
            return Err(FfiCloudAuthError::Conflict {
                reason: "session generation overflow".into(),
            });
        }
        let inc = self.vault_ref()?.incarnation;
        Ok((inc << INCARNATION_SHIFT) | (core_gen & CORE_GEN_MASK))
    }

    fn decode_ticket(
        &self,
        ticket: FfiRefreshTicket,
    ) -> Result<Option<RefreshTicket>, FfiCloudAuthError> {
        let inc = self.vault_ref()?.incarnation;
        if (ticket.session_generation >> INCARNATION_SHIFT) != inc {
            return Ok(None);
        }
        Ok(Some(RefreshTicket {
            session_generation: ticket.session_generation & CORE_GEN_MASK,
            refresh_epoch: ticket.refresh_epoch,
        }))
    }

    pub(super) fn with_session<T, F>(&self, op: F) -> Result<T, FfiCloudAuthError>
    where
        F: FnOnce(&mut CloudAuthSession) -> Result<T, FfiCloudAuthError>,
    {
        let vault = self.vault_ref()?;
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = vault
                .session
                .lock()
                .map_err(|_| FfiCloudAuthError::Poisoned)?;
            op(&mut guard)
        }))
        .unwrap_or(Err(FfiCloudAuthError::Poisoned))
    }

    pub(super) fn catch_io<T, F>(op: F) -> Result<T, FfiCloudAuthError>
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
            vault: Some(bound),
            vault_namespace,
            marker_path,
        }))
    }

    /// Restore any persisted cloud session from the platform secret store.
    ///
    /// Enforces positive commit evidence: any bundle tagged with a `commit_id` is restored ONLY if
    /// the per-namespace state record is `StateRecord::Committed { commit_id }` with an exact match.
    pub fn restore_session(
        &self,
        now_ms: u64,
    ) -> Result<Option<FfiCloudSessionMeta>, FfiCloudAuthError> {
        let lease = self.with_session(|s| s.begin_restore_op().map_err(FfiCloudAuthError::from))?;

        let state_record = match read_state_record(&self.marker_path, &self.vault_namespace) {
            Ok(Some(StateRecord::PendingWipe { revoked })) => {
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    let _ = s.latch_pending_wipe(revoked);
                    Ok(())
                });
                return Err(FfiCloudAuthError::Conflict {
                    reason: "pending credential wipe must complete before restore".into(),
                });
            }
            Ok(other) => other,
            Err(err) => {
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    Ok(())
                });
                return Err(err);
            }
        };

        let loaded = match Self::catch_io(|| {
            TokenVault::load_session_with_commit(self.secret_store_ref()?, &self.vault_namespace)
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

        let verified_tokens = match (loaded, state_record) {
            (None, Some(StateRecord::Committed { .. })) => {
                let _ = clear_state_record(&self.marker_path, &self.vault_namespace);
                None
            }
            (None, None) => None,
            (Some((tokens, Some(bundle_tx))), Some(StateRecord::Committed { commit_id }))
                if bundle_tx == commit_id =>
            {
                Some(tokens)
            }
            (Some((tokens, None)), None) => {
                // Migrate eligible legacy untagged bundle into a verified commit-tagged bundle and
                // matching positive Committed record BEFORE activating it in memory.
                self.migrate_legacy_bundle_before_activate(lease, &tokens)?;
                Some(tokens)
            }
            (Some(_), _) => {
                let _ = self.with_session(|s| {
                    s.cancel_vault_op(lease);
                    let _ = s.latch_pending_wipe(false);
                    Ok(())
                });
                return Err(FfiCloudAuthError::Conflict {
                    reason: "stored credentials lack matching positive commit record".into(),
                });
            }
            (None, Some(StateRecord::PendingWipe { .. })) => unreachable!(),
        };

        let meta = self.with_session(|s| {
            s.finish_restore_op(lease, verified_tokens, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;
        Ok(meta.map(Into::into))
    }

    /// Persist and activate a newly authenticated cloud session with positive-commit two-phase WAL.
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
        self.persist_tokens_with_commit(lease, true, &core_tokens)?;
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
        let outcome = self.with_session(|s| {
            s.begin_refresh(now_ms, force)
                .map(FfiRefreshStartOutcome::from)
                .map_err(FfiCloudAuthError::from)
        })?;
        match outcome {
            FfiRefreshStartOutcome::Proceed {
                session_generation,
                refresh_epoch,
            } => Ok(FfiRefreshStartOutcome::Proceed {
                session_generation: self.encode_ticket_generation(session_generation)?,
                refresh_epoch,
            }),
            other => Ok(other),
        }
    }

    /// Atomically persist and commit rotated tokens for a winning `ticket` with positive-commit WAL.
    pub fn commit_refresh(
        &self,
        ticket: FfiRefreshTicket,
        new_tokens: Arc<FfiCloudTokensInput>,
        now_ms: u64,
    ) -> Result<FfiCloudSessionMeta, FfiCloudAuthError> {
        let Some(core_ticket) = self.decode_ticket(ticket)? else {
            return Err(FfiCloudAuthError::Conflict {
                reason: "stale refresh ticket from prior vault incarnation".into(),
            });
        };
        let core_tokens = new_tokens.to_core();
        let lease = self.with_session(|s| {
            s.begin_commit_refresh_op(core_ticket, &core_tokens)
                .map_err(FfiCloudAuthError::from)
        })?;
        self.persist_tokens_with_commit(lease, false, &core_tokens)?;
        let committed = self.with_session(|s| {
            s.finish_commit_refresh_op(lease, core_ticket, core_tokens, now_ms)
                .map_err(FfiCloudAuthError::from)
        })?;
        Ok(committed.into())
    }

    /// Release the single-flight refresh fence if `ticket` still owns it and is not committing.
    pub fn abort_refresh(&self, ticket: FfiRefreshTicket) -> Result<bool, FfiCloudAuthError> {
        let Some(core_ticket) = self.decode_ticket(ticket)? else {
            return Ok(false);
        };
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
                self.dpop_signer_ref()?,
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
                .dpop_signer_ref()?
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
