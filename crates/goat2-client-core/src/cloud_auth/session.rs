//! Deterministic GOAT Cloud auth session state machine with single-vault-op reservation,
//! teardown/revocation latching, single-flight refresh fencing, atomic rotation, and DPoP nonces (`M1-B`).

use crate::cloud_auth::tokens::{
    RefreshStartOutcome, RefreshTicket, StoredCloudTokens, TokenVault,
};
use crate::cloud_auth::types::{
    CloudAuthConfig, CloudAuthError, CloudSessionMeta, CloudSessionState,
};
use crate::cloud_auth::validator::{OAuthCallbackOutcome, validate_oauth_callback};
use crate::contracts::{CoreContractError, SecretStore};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use zeroize::Zeroizing;

/// Kind of backing-vault operation currently holding the exclusive session reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultOpKind {
    Restore,
    SignIn,
    CommitRefresh,
    SignOut,
    Revoke,
}

/// Exclusive in-memory reservation for one backing-vault operation, preventing competing or
/// reentrant mutations across unlocked foreign callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultOpLease {
    pub op_id: u64,
    pub kind: VaultOpKind,
    pub observed_generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TeardownLatch {
    None,
    /// Wipe is currently in flight (`revoked = true` when triggered by `mark_revoked`).
    InProgress {
        revoked: bool,
    },
    /// A prior wipe failed; restore remains blocked until wipe succeeds or explicit `sign_in`.
    WipeFailed {
        revoked: bool,
    },
}

/// Deterministic, I/O-free state machine coordinating Cloud Auth sessions, vault operation
/// reservations, single-flight token refresh fencing, atomic rotation, and DPoP nonce caching.
pub struct CloudAuthSession {
    pub(crate) config: CloudAuthConfig,
    pub(crate) session_generation: u64,
    refresh_epoch: u64,
    next_op_id: u64,
    active_vault_op: Option<VaultOpLease>,
    teardown: TeardownLatch,
    in_flight_refresh: Option<RefreshTicket>,
    refresh_committing: bool,
    revoked_account_id: Option<String>,
    pub(crate) tokens: Option<StoredCloudTokens>,
    pub(crate) dpop_nonces: BTreeMap<String, String>,
    pub(crate) dpop_nonce_order: VecDeque<String>,
}

impl fmt::Debug for CloudAuthSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudAuthSession")
            .field("session_generation", &self.session_generation)
            .field("refresh_epoch", &self.refresh_epoch)
            .field("active_vault_op", &self.active_vault_op)
            .field("teardown", &self.teardown)
            .field("has_in_flight_refresh", &self.in_flight_refresh.is_some())
            .field("refresh_committing", &self.refresh_committing)
            .field("has_tokens", &self.tokens.is_some())
            .field("dpop_nonce_origin_count", &self.dpop_nonces.len())
            .finish()
    }
}

impl Default for CloudAuthSession {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl CloudAuthSession {
    /// Construct a new session state machine with validated configuration.
    pub fn new(config: CloudAuthConfig) -> Result<Self, CloudAuthError> {
        config.validate()?;
        Ok(Self {
            config,
            session_generation: 0,
            refresh_epoch: 0,
            next_op_id: 0,
            active_vault_op: None,
            teardown: TeardownLatch::None,
            in_flight_refresh: None,
            refresh_committing: false,
            revoked_account_id: None,
            tokens: None,
            dpop_nonces: BTreeMap::new(),
            dpop_nonce_order: VecDeque::new(),
        })
    }

    /// Construct a session with strict default HTTPS-only configuration.
    pub fn with_defaults() -> Self {
        Self {
            config: CloudAuthConfig::default(),
            session_generation: 0,
            refresh_epoch: 0,
            next_op_id: 0,
            active_vault_op: None,
            teardown: TeardownLatch::None,
            in_flight_refresh: None,
            refresh_committing: false,
            revoked_account_id: None,
            tokens: None,
            dpop_nonces: BTreeMap::new(),
            dpop_nonce_order: VecDeque::new(),
        }
    }

    pub fn config(&self) -> &CloudAuthConfig {
        &self.config
    }

    pub fn session_generation(&self) -> u64 {
        self.session_generation
    }

    pub fn in_flight_refresh(&self) -> Option<RefreshTicket> {
        self.in_flight_refresh
    }

    /// Non-secret session metadata evaluated at `now_ms`.
    pub fn metadata_at(&self, now_ms: u64) -> Option<CloudSessionMeta> {
        if let Some(tokens) = &self.tokens {
            return Some(tokens.to_meta(now_ms, self.config.refresh_skew_ms));
        }
        self.revoked_account_id
            .as_ref()
            .map(|account_id| CloudSessionMeta {
                account_id: account_id.clone(),
                state: CloudSessionState::Revoked,
                expires_at_ms: None,
            })
    }

    /// Current high-level session state evaluated at `now_ms`.
    pub fn state_at(&self, now_ms: u64) -> CloudSessionState {
        if matches!(
            self.teardown,
            TeardownLatch::InProgress { revoked: true }
                | TeardownLatch::WipeFailed { revoked: true }
        ) {
            return CloudSessionState::Revoked;
        }
        self.metadata_at(now_ms)
            .map_or(CloudSessionState::SignedOut, |m| m.state)
    }

    /// Return a zeroized copy of the current access token if authenticated.
    pub fn current_access_token(&self) -> Option<Zeroizing<String>> {
        self.tokens.as_ref().map(|t| t.access_token.clone())
    }

    /// Verify an incoming mobile OAuth callback URL against the expected redirect URI and state.
    pub fn verify_oauth_callback(
        &self,
        callback_url: &str,
        expected_redirect_uri: &str,
        expected_state: &str,
    ) -> Result<OAuthCallbackOutcome, CloudAuthError> {
        validate_oauth_callback(callback_url, expected_redirect_uri, expected_state)
    }

    /// Reserve exclusive vault ownership for `restore`. Fails closed if any vault op is active,
    /// teardown/wipe-failure is latched, or the session is currently revoked.
    pub fn begin_restore_op(&mut self) -> Result<VaultOpLease, CloudAuthError> {
        if self.active_vault_op.is_some() {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "another cloud auth vault operation is already in progress".into(),
            }));
        }
        if !matches!(self.teardown, TeardownLatch::None) || self.revoked_account_id.is_some() {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "restore is blocked after sign-out, revocation, or incomplete wipe".into(),
            }));
        }
        self.reserve_op(VaultOpKind::Restore)
    }

    /// Complete a reserved `restore` operation.
    ///
    /// When the backing store is empty (`tokens == None`), invalidates any stale in-memory
    /// credentials and advances `session_generation` so callers never keep revoked/deleted tokens.
    pub fn finish_restore_op(
        &mut self,
        lease: VaultOpLease,
        tokens: Option<StoredCloudTokens>,
        now_ms: u64,
    ) -> Result<Option<CloudSessionMeta>, CloudAuthError> {
        self.verify_active_lease(lease)?;
        self.active_vault_op = None;
        let Some(tokens) = tokens else {
            if self.tokens.is_some() || self.in_flight_refresh.is_some() {
                self.bump_generation()?;
                self.tokens = None;
                self.in_flight_refresh = None;
                self.refresh_committing = false;
                self.clear_dpop_nonces();
            }
            return Ok(None);
        };
        if self.session_generation != lease.observed_generation {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "session generation changed during restore".into(),
            }));
        }
        tokens.validate()?;
        self.bump_generation()?;
        self.in_flight_refresh = None;
        self.refresh_committing = false;
        self.revoked_account_id = None;
        self.clear_dpop_nonces();
        let meta = tokens.to_meta(now_ms, self.config.refresh_skew_ms);
        self.tokens = Some(tokens);
        Ok(Some(meta))
    }

    /// Record a durable external pending-wipe marker (e.g. discovered on disk after a cold restart
    /// while Keychain was previously locked), dropping any in-memory tokens and blocking restore.
    pub fn latch_pending_wipe(&mut self, revoked: bool) -> Result<(), CloudAuthError> {
        self.bump_generation()?;
        self.in_flight_refresh = None;
        self.refresh_committing = false;
        self.tokens = None;
        self.clear_dpop_nonces();
        self.teardown = TeardownLatch::WipeFailed { revoked };
        Ok(())
    }

    /// Release a reserved non-teardown vault op after an external I/O failure.
    pub fn cancel_vault_op(&mut self, lease: VaultOpLease) {
        if self.active_vault_op == Some(lease) {
            self.active_vault_op = None;
            if lease.kind == VaultOpKind::CommitRefresh {
                self.refresh_committing = false;
            }
        }
    }

    /// Compare a `SecretStore` readback against live in-memory tokens without exposing raw secrets.
    pub fn matches_live_tokens(&self, observed: &Option<StoredCloudTokens>) -> bool {
        self.tokens == *observed
    }

    /// Fail-closed recovery when a `sign_in` or `commit_refresh` write may have mutated storage or
    /// failed post-write finalization: invalidates live credentials and refresh tickets, releases
    /// `lease`, and latches recovery pending.
    pub fn fail_sign_in_and_latch_recovery(&mut self, lease: VaultOpLease) {
        if self.active_vault_op == Some(lease) {
            self.active_vault_op = None;
        }
        let _ = self.bump_generation();
        self.in_flight_refresh = None;
        self.refresh_committing = false;
        self.tokens = None;
        self.clear_dpop_nonces();
        self.teardown = TeardownLatch::WipeFailed { revoked: false };
    }

    /// Restore persisted credentials directly from `store` using this session's `vault_namespace`.
    pub fn restore_from_store(
        &mut self,
        store: &dyn SecretStore,
        now_ms: u64,
    ) -> Result<Option<CloudSessionMeta>, CloudAuthError> {
        let lease = self.begin_restore_op()?;
        let ns = self.config.vault_namespace.clone();
        match TokenVault::load_session_for(store, &ns) {
            Ok(loaded) => self.finish_restore_op(lease, loaded, now_ms),
            Err(err) => {
                self.cancel_vault_op(lease);
                Err(err)
            }
        }
    }

    /// Reserve exclusive vault ownership for explicit `sign_in` after validating `tokens`.
    pub fn begin_sign_in_op(
        &mut self,
        tokens: &StoredCloudTokens,
    ) -> Result<VaultOpLease, CloudAuthError> {
        tokens.validate()?;
        if self.active_vault_op.is_some() {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "another cloud auth vault operation is already in progress".into(),
            }));
        }
        self.reserve_op(VaultOpKind::SignIn)
    }

    /// Complete a reserved `sign_in` operation after atomic vault persistence succeeded.
    pub fn finish_sign_in_op(
        &mut self,
        lease: VaultOpLease,
        tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        self.verify_active_lease(lease)?;
        self.active_vault_op = None;
        tokens.validate()?;
        self.bump_generation()?;
        self.teardown = TeardownLatch::None;
        self.in_flight_refresh = None;
        self.refresh_committing = false;
        self.revoked_account_id = None;
        self.clear_dpop_nonces();
        let meta = tokens.to_meta(now_ms, self.config.refresh_skew_ms);
        self.tokens = Some(tokens);
        Ok(meta)
    }

    /// Persist and activate a new signed-in session using `store`.
    pub fn sign_in(
        &mut self,
        store: &dyn SecretStore,
        tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        let lease = self.begin_sign_in_op(&tokens)?;
        let ns = self.config.vault_namespace.clone();
        if let Err(err) = TokenVault::save_session_for(store, &ns, &tokens) {
            self.cancel_vault_op(lease);
            return Err(err);
        }
        self.finish_sign_in_op(lease, tokens, now_ms)
    }

    /// Enter the single-flight token refresh fence.
    pub fn begin_refresh(
        &mut self,
        now_ms: u64,
        force: bool,
    ) -> Result<RefreshStartOutcome, CloudAuthError> {
        if self.active_vault_op.is_some() {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "cannot start refresh while another vault operation is active".into(),
            }));
        }
        let Some(tokens) = &self.tokens else {
            return Err(CloudAuthError::SignedOut);
        };
        if !force && now_ms.saturating_add(self.config.refresh_skew_ms) < tokens.expires_at_ms {
            return Ok(RefreshStartOutcome::FreshTokenAvailable {
                expires_at_ms: tokens.expires_at_ms,
            });
        }
        if let Some(ticket) = self.in_flight_refresh {
            return Ok(RefreshStartOutcome::InFlight {
                refresh_epoch: ticket.refresh_epoch,
            });
        }

        let next_epoch = self.refresh_epoch.checked_add(1).ok_or_else(|| {
            CloudAuthError::Contract(CoreContractError::Internal {
                reason: "refresh epoch counter exhausted".into(),
            })
        })?;
        self.refresh_epoch = next_epoch;
        let ticket = RefreshTicket {
            session_generation: self.session_generation,
            refresh_epoch: next_epoch,
        };
        self.in_flight_refresh = Some(ticket);
        Ok(RefreshStartOutcome::Proceed {
            session_generation: ticket.session_generation,
            refresh_epoch: ticket.refresh_epoch,
        })
    }

    /// Reserve exclusive vault ownership for committing `ticket` with validated `new_tokens`.
    /// Fences concurrent commits, `abort_refresh`, `sign_in`, and `restore`.
    pub fn begin_commit_refresh_op(
        &mut self,
        ticket: RefreshTicket,
        new_tokens: &StoredCloudTokens,
    ) -> Result<VaultOpLease, CloudAuthError> {
        new_tokens.validate()?;
        if self.active_vault_op.is_some() || self.refresh_committing {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "another cloud auth vault operation is already in progress".into(),
            }));
        }
        let Some(active_tokens) = &self.tokens else {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "cannot commit refresh after sign-out or revocation".into(),
            }));
        };
        if self.session_generation != ticket.session_generation
            || self.in_flight_refresh != Some(ticket)
        {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "stale or superseded refresh ticket".into(),
            }));
        }
        if new_tokens.account_id != active_tokens.account_id {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "refreshed token account_id does not match active session".into(),
            }));
        }
        self.refresh_committing = true;
        self.reserve_op(VaultOpKind::CommitRefresh)
    }

    /// Complete a reserved `commit_refresh` operation, advancing `session_generation` so any
    /// concurrent reader/restore observes credential rotation atomically.
    pub fn finish_commit_refresh_op(
        &mut self,
        lease: VaultOpLease,
        ticket: RefreshTicket,
        new_tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        self.verify_active_lease(lease)?;
        self.active_vault_op = None;
        self.refresh_committing = false;
        if self.session_generation != ticket.session_generation
            || self.in_flight_refresh != Some(ticket)
        {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "stale or superseded refresh ticket".into(),
            }));
        }
        self.bump_generation()?;
        self.in_flight_refresh = None;
        let meta = new_tokens.to_meta(now_ms, self.config.refresh_skew_ms);
        self.tokens = Some(new_tokens);
        Ok(meta)
    }

    /// Persist and atomically commit rotated tokens for `ticket` using `store`.
    pub fn commit_refresh(
        &mut self,
        store: &dyn SecretStore,
        ticket: RefreshTicket,
        new_tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        let lease = self.begin_commit_refresh_op(ticket, &new_tokens)?;
        let ns = self.config.vault_namespace.clone();
        if let Err(err) = TokenVault::save_session_for(store, &ns, &new_tokens) {
            self.cancel_vault_op(lease);
            return Err(err);
        }
        self.finish_commit_refresh_op(lease, ticket, new_tokens, now_ms)
    }

    /// Abort an in-flight refresh attempt, returning `false` if `ticket` does not own it or is
    /// currently committing to the vault.
    pub fn abort_refresh(&mut self, ticket: RefreshTicket) -> bool {
        if self.refresh_committing {
            return false;
        }
        if self.session_generation == ticket.session_generation
            && self.in_flight_refresh == Some(ticket)
        {
            self.in_flight_refresh = None;
            return true;
        }
        false
    }

    /// Reserve teardown (`sign_out` or `mark_revoked`), immediately latching teardown, dropping
    /// in-memory tokens, and advancing `session_generation` BEFORE any foreign wipe callback runs.
    pub fn begin_teardown_op(&mut self, revoked: bool) -> Result<VaultOpLease, CloudAuthError> {
        if self.active_vault_op.is_some() {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "another cloud auth vault operation is already in progress".into(),
            }));
        }
        let account_id = if revoked {
            self.tokens
                .as_ref()
                .map(|t| t.account_id.clone())
                .or_else(|| self.revoked_account_id.clone())
        } else {
            None
        };
        self.bump_generation()?;
        self.in_flight_refresh = None;
        self.refresh_committing = false;
        self.tokens = None;
        self.revoked_account_id = account_id;
        self.clear_dpop_nonces();
        self.teardown = TeardownLatch::InProgress { revoked };
        self.reserve_op(if revoked {
            VaultOpKind::Revoke
        } else {
            VaultOpKind::SignOut
        })
    }

    /// Finalize teardown after `TokenVault::wipe_session`: on wipe failure, retains
    /// `TeardownLatch::WipeFailed` so `restore` remains blocked until a wipe retry or explicit `sign_in`.
    pub fn finish_teardown_op(&mut self, lease: VaultOpLease, wipe_succeeded: bool) {
        if self.active_vault_op == Some(lease) {
            self.active_vault_op = None;
            let revoked = lease.kind == VaultOpKind::Revoke;
            self.teardown = if wipe_succeeded {
                TeardownLatch::None
            } else {
                TeardownLatch::WipeFailed { revoked }
            };
        }
    }

    /// Sign out, latching teardown, dropping in-memory tokens, and wiping persisted secrets.
    pub fn sign_out(&mut self, store: &dyn SecretStore) -> Result<(), CloudAuthError> {
        let lease = self.begin_teardown_op(false)?;
        let ns = self.config.vault_namespace.clone();
        let res = TokenVault::wipe_session_for(store, &ns);
        self.finish_teardown_op(lease, res.is_ok());
        res
    }

    /// Mark the session revoked, latching revocation, dropping tokens, and wiping persisted secrets.
    pub fn mark_revoked(&mut self, store: &dyn SecretStore) -> Result<(), CloudAuthError> {
        let lease = self.begin_teardown_op(true)?;
        let ns = self.config.vault_namespace.clone();
        let res = TokenVault::wipe_session_for(store, &ns);
        self.finish_teardown_op(lease, res.is_ok());
        res
    }

    fn reserve_op(&mut self, kind: VaultOpKind) -> Result<VaultOpLease, CloudAuthError> {
        let op_id = self.next_op_id.checked_add(1).ok_or_else(|| {
            CloudAuthError::Contract(CoreContractError::Internal {
                reason: "vault op counter exhausted".into(),
            })
        })?;
        self.next_op_id = op_id;
        let lease = VaultOpLease {
            op_id,
            kind,
            observed_generation: self.session_generation,
        };
        self.active_vault_op = Some(lease);
        Ok(lease)
    }

    fn verify_active_lease(&self, lease: VaultOpLease) -> Result<(), CloudAuthError> {
        if self.active_vault_op != Some(lease) {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "vault operation lease is no longer active".into(),
            }));
        }
        Ok(())
    }

    fn bump_generation(&mut self) -> Result<(), CloudAuthError> {
        self.session_generation = self.session_generation.checked_add(1).ok_or_else(|| {
            CloudAuthError::Contract(CoreContractError::Internal {
                reason: "session generation counter exhausted".into(),
            })
        })?;
        Ok(())
    }

    fn clear_dpop_nonces(&mut self) {
        self.dpop_nonces.clear();
        self.dpop_nonce_order.clear();
    }
}
