//! Deterministic GOAT Cloud auth session state machine with single-flight refresh fencing,
//! atomic rotation, DPoP nonce caching, and generation-fenced sign-out/revocation (`M1-B`).

use crate::cloud_auth::dpop::{DpopHashProvider, DpopProofInput, DpopProofOutput, mint_dpop_proof};
use crate::cloud_auth::tokens::{
    RefreshStartOutcome, RefreshTicket, StoredCloudTokens, TokenVault,
};
use crate::cloud_auth::types::{
    CloudAuthConfig, CloudAuthError, CloudSessionMeta, CloudSessionState, DpopProofRequest,
};
use crate::cloud_auth::validator::{
    OAuthCallbackOutcome, normalize_dpop_htu, validate_dpop_nonce, validate_oauth_callback,
};
use crate::contracts::{CoreContractError, DpopSigner, SecretStore};
use std::collections::{BTreeMap, VecDeque};
use zeroize::Zeroizing;

/// Deterministic, I/O-free state machine coordinating Cloud Auth sessions, single-flight token
/// refresh fencing, atomic rotation, and per-origin `DPoP-Nonce` retry caching.
#[derive(Debug)]
pub struct CloudAuthSession {
    config: CloudAuthConfig,
    session_generation: u64,
    refresh_epoch: u64,
    in_flight_refresh: Option<RefreshTicket>,
    revoked_account_id: Option<String>,
    tokens: Option<StoredCloudTokens>,
    dpop_nonces: BTreeMap<String, String>,
    dpop_nonce_order: VecDeque<String>,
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
            in_flight_refresh: None,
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
            in_flight_refresh: None,
            revoked_account_id: None,
            tokens: None,
            dpop_nonces: BTreeMap::new(),
            dpop_nonce_order: VecDeque::new(),
        }
    }

    pub fn config(&self) -> CloudAuthConfig {
        self.config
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

    /// Apply a freshly restored token bundle from [`SecretStore`] if `expected_generation` still matches.
    pub fn apply_restored(
        &mut self,
        expected_generation: u64,
        tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        if self.session_generation != expected_generation {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "session generation changed during restore".into(),
            }));
        }
        tokens.validate()?;
        self.bump_generation()?;
        self.in_flight_refresh = None;
        self.revoked_account_id = None;
        let meta = tokens.to_meta(now_ms, self.config.refresh_skew_ms);
        self.tokens = Some(tokens);
        Ok(meta)
    }

    /// Restore persisted credentials directly from `store`.
    pub fn restore_from_store(
        &mut self,
        store: &dyn SecretStore,
        now_ms: u64,
    ) -> Result<Option<CloudSessionMeta>, CloudAuthError> {
        let expected_generation = self.session_generation;
        let Some((tokens, _stored_meta)) = TokenVault::load_session(store)? else {
            return Ok(None);
        };
        let meta = self.apply_restored(expected_generation, tokens, now_ms)?;
        Ok(Some(meta))
    }

    /// Establish a signed-in session in memory (bumping `session_generation` and clearing prior state).
    pub fn apply_sign_in(
        &mut self,
        tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        tokens.validate()?;
        self.bump_generation()?;
        self.in_flight_refresh = None;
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
        tokens.validate()?;
        let meta = tokens.to_meta(now_ms, self.config.refresh_skew_ms);
        TokenVault::save_session(store, &tokens, &meta)?;
        self.apply_sign_in(tokens, now_ms)
    }

    /// Enter the single-flight token refresh fence.
    ///
    /// - Returns [`RefreshStartOutcome::FreshTokenAvailable`] if the current token is outside the
    ///   skew window and `force == false`.
    /// - Returns [`RefreshStartOutcome::InFlight`] if another refresh is already active.
    /// - Returns [`RefreshStartOutcome::Proceed`] with a fenced `(session_generation, refresh_epoch)`
    ///   ticket for the single caller permitted to perform rotation.
    pub fn begin_refresh(
        &mut self,
        now_ms: u64,
        force: bool,
    ) -> Result<RefreshStartOutcome, CloudAuthError> {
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

    /// Validate that `ticket` still owns the active single-flight refresh and `new_tokens` match
    /// the active account before persisting to [`SecretStore`].
    pub fn validate_refresh_commit(
        &self,
        ticket: RefreshTicket,
        new_tokens: &StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        new_tokens.validate()?;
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
        Ok(new_tokens.to_meta(now_ms, self.config.refresh_skew_ms))
    }

    /// Atomically apply a validated rotated token bundle in memory and release the refresh fence.
    pub fn apply_refresh_commit(
        &mut self,
        ticket: RefreshTicket,
        new_tokens: StoredCloudTokens,
        now_ms: u64,
    ) -> Result<CloudSessionMeta, CloudAuthError> {
        let meta = self.validate_refresh_commit(ticket, &new_tokens, now_ms)?;
        self.in_flight_refresh = None;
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
        let meta = self.validate_refresh_commit(ticket, &new_tokens, now_ms)?;
        TokenVault::save_session(store, &new_tokens, &meta)?;
        self.apply_refresh_commit(ticket, new_tokens, now_ms)
    }

    /// Abort an in-flight refresh attempt, releasing the single-flight slot only if `ticket` still owns it.
    pub fn abort_refresh(&mut self, ticket: RefreshTicket) -> bool {
        if self.session_generation == ticket.session_generation
            && self.in_flight_refresh == Some(ticket)
        {
            self.in_flight_refresh = None;
            return true;
        }
        false
    }

    /// Synchronously fence and drop all in-memory credentials for sign-out.
    pub fn apply_sign_out(&mut self) -> Result<u64, CloudAuthError> {
        self.bump_generation()?;
        self.in_flight_refresh = None;
        self.revoked_account_id = None;
        self.tokens = None;
        self.clear_dpop_nonces();
        Ok(self.session_generation)
    }

    /// Sign out, fencing any in-flight refresh and wiping persisted secrets from `store`.
    pub fn sign_out(&mut self, store: &dyn SecretStore) -> Result<(), CloudAuthError> {
        let _ = self.apply_sign_out()?;
        TokenVault::wipe_session(store)
    }

    /// Synchronously mark the session revoked in memory, dropping tokens and fencing any in-flight refresh.
    pub fn apply_revoked(&mut self) -> Result<u64, CloudAuthError> {
        let account_id = self
            .tokens
            .as_ref()
            .map(|t| t.account_id.clone())
            .or_else(|| self.revoked_account_id.clone());
        self.bump_generation()?;
        self.in_flight_refresh = None;
        self.tokens = None;
        self.revoked_account_id = account_id;
        self.clear_dpop_nonces();
        Ok(self.session_generation)
    }

    /// Mark the session revoked and wipe persisted secrets from `store`.
    pub fn mark_revoked(&mut self, store: &dyn SecretStore) -> Result<(), CloudAuthError> {
        let _ = self.apply_revoked()?;
        TokenVault::wipe_session(store)
    }

    /// Cache a server-supplied `DPoP-Nonce` for the origin of `target_url` (used on `use_dpop_nonce` retry).
    pub fn record_dpop_nonce(
        &mut self,
        target_url: &str,
        nonce: &str,
    ) -> Result<String, CloudAuthError> {
        let (_htu, origin) = normalize_dpop_htu(target_url, self.config.origin_policy)?;
        validate_dpop_nonce(nonce)?;

        if !self.dpop_nonces.contains_key(&origin) {
            while self.dpop_nonces.len() >= self.config.max_dpop_nonce_origins {
                if let Some(evicted) = self.dpop_nonce_order.pop_front() {
                    self.dpop_nonces.remove(&evicted);
                } else {
                    break;
                }
            }
            self.dpop_nonce_order.push_back(origin.clone());
        }
        self.dpop_nonces.insert(origin.clone(), nonce.to_owned());
        Ok(origin)
    }

    /// Look up any cached `DPoP-Nonce` for the origin of `target_url`.
    pub fn cached_dpop_nonce(&self, target_url: &str) -> Result<Option<String>, CloudAuthError> {
        let (_htu, origin) = normalize_dpop_htu(target_url, self.config.origin_policy)?;
        Ok(self.dpop_nonces.get(&origin).cloned())
    }

    /// Prepare a deterministic [`DpopProofInput`] by resolving cached origin nonces (when
    /// `request.nonce` is `None`) and optionally binding the current access token's `ath`.
    pub fn prepare_dpop_input(
        &self,
        request: DpopProofRequest,
        jti: String,
        issued_at_secs: u64,
        bind_access_token: bool,
    ) -> Result<DpopProofInput, CloudAuthError> {
        let access_token = if bind_access_token {
            Some(
                self.tokens
                    .as_ref()
                    .map(|t| t.access_token.clone())
                    .ok_or(CloudAuthError::SignedOut)?,
            )
        } else {
            None
        };

        let resolved_nonce = match request.nonce {
            Some(explicit) => Some(explicit),
            None => self.cached_dpop_nonce(&request.target_url)?,
        };

        Ok(DpopProofInput {
            request: DpopProofRequest {
                http_method: request.http_method,
                target_url: request.target_url,
                nonce: resolved_nonce,
            },
            jti,
            issued_at_secs,
            access_token,
        })
    }

    /// Mint an RFC 9449 DPoP proof JWT bound to `request` (and optionally the active access token).
    pub fn mint_dpop_proof(
        &self,
        request: DpopProofRequest,
        jti: String,
        issued_at_secs: u64,
        bind_access_token: bool,
        signer: &dyn DpopSigner,
        hasher: &dyn DpopHashProvider,
    ) -> Result<DpopProofOutput, CloudAuthError> {
        let input = self.prepare_dpop_input(request, jti, issued_at_secs, bind_access_token)?;
        mint_dpop_proof(&input, self.config.origin_policy, signer, hasher)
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
