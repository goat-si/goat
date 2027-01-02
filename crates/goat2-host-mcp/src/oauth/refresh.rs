//! Current access tokens: when to refresh, one refresh at a time, and what a failed one means.
//!
//! A refresh that fails says something about the sign-in only when the authorization server refuses it by name. Anything
//! else (no connection, an overloaded server, another process holding the record) leaves the record as it is.

use std::time::Duration;

use goat2_contracts::{McpHttpAuthMode, McpOAuthClientKind, McpOAuthErrorCode};
use goat2_host_ports::connectors::token_flight::AuthSessionEpoch;
use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, McpOAuthSession, RefreshSaved};
use goat2_host_secrets::store::StoreError;
use serde_json::Value;

use super::fetch::{self, Body, FetchError, Fetched};
use super::flow::{TokenSet, client_unknown, map_store_error, parse_token_response, policy_of};
use super::net_guard::GuardRefusal;
use super::{McpOAuthBroker, now_ms};

/// Refresh this long before the server's expiry on active calls.
const REFRESH_SKEW_MS: i64 = 60 * 1000;
/// Background idle early-renewal lead window before expiry (capped at half token lifetime).
pub(super) const IDLE_EARLY_RENEWAL_LEAD_MS: i64 = 5 * 60 * 1000;
/// Per-record retry cooldown after a transient failure during background idle early-renewal.
const EARLY_RENEWAL_TRANSIENT_COOLDOWN: Duration = Duration::from_secs(30);
/// How often a renewed token is offered to the store, and the first pause between two tries, which then doubles.
const SAVE_TRIES: u32 = 6;
const SAVE_PAUSE: Duration = Duration::from_millis(200);

/// Why there is no access token now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenFailure {
    /// No usable sign-in, or trying again will not help: the person signs in.
    Refused(McpOAuthErrorCode),
    /// Nothing is known to be wrong with the sign-in: try again later.
    Transient,
    /// The server is configured with its own `Authorization` header, so its sign-in is not used, or the session
    /// started before that changed.
    AuthModeConflict,
}

impl TokenFailure {
    /// A store another process keeps busy says nothing about the sign-in; one that is locked or damaged needs the person.
    pub(super) fn of_store(error: StoreError) -> Self {
        if error.is_busy() {
            Self::Transient
        } else {
            Self::Refused(map_store_error(error))
        }
    }

    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Refused(code) => code.message(),
            Self::Transient => {
                "The sign-in could not be renewed right now and was kept. Try again in a moment."
            }
            Self::AuthModeConflict => {
                "This MCP server is set up with its own Authorization header, and this call has no such header or the setting changed. Start a new turn on the machine that has the server."
            }
        }
    }
}

impl From<TokenFailure> for McpOAuthErrorCode {
    fn from(failure: TokenFailure) -> Self {
        match failure {
            TokenFailure::Refused(code) => code,
            TokenFailure::Transient => Self::Refresh,
            TokenFailure::AuthModeConflict => Self::InvalidRequest,
        }
    }
}

/// What the token endpoint made of a refresh.
enum RefreshAnswer {
    Tokens(TokenSet),
    /// Refused by name: the sign-in is over. `spent` when the refresh token itself is no longer good.
    Final {
        spent: bool,
    },
    /// The server does not know GOAT's client.
    UnknownClient,
    /// Rate-limited by the authorization server (HTTP 429) with optional `Retry-After`.
    RateLimited(Option<Duration>),
    /// Trying again may work.
    Transient,
    /// Trying again will not work, but nothing says the sign-in is over.
    Rejected,
}

fn oauth_error(resp: &Fetched) -> Option<String> {
    resp.json()?
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn read_answer(answer: Result<Fetched, FetchError>) -> RefreshAnswer {
    let resp = match answer {
        Ok(resp) => resp,
        Err(FetchError::Network | FetchError::Guard(GuardRefusal::Resolve)) => {
            return RefreshAnswer::Transient;
        }
        Err(FetchError::TooLarge | FetchError::Guard(_) | FetchError::ForbiddenHeader) => {
            return RefreshAnswer::Rejected;
        }
    };
    if let Some(tokens) = parse_token_response(&resp) {
        return RefreshAnswer::Tokens(tokens);
    }
    if client_unknown(&resp) {
        return RefreshAnswer::UnknownClient;
    }
    if resp.status == 429 {
        return RefreshAnswer::RateLimited(resp.retry_after);
    }
    match (resp.status, oauth_error(&resp).as_deref()) {
        // A proxy or an overloaded server may repeat any text, so its body decides nothing.
        (408 | 500.., _) => RefreshAnswer::Transient,
        (400 | 401, Some("invalid_grant" | "unauthorized_client")) => {
            RefreshAnswer::Final { spent: true }
        }
        (400 | 401, Some("invalid_scope")) => RefreshAnswer::Final { spent: false },
        (200..300, None) => RefreshAnswer::Transient,
        _ => RefreshAnswer::Rejected,
    }
}

impl McpOAuthBroker {
    /// How the settings say to authenticate at HTTP server `server`; None when it is not one.
    pub(super) fn auth_mode(&self, server: &str) -> Option<McpHttpAuthMode> {
        self.settings
            .get()
            .mcp_servers
            .get(server)?
            .http_auth_mode()
    }

    /// Whether `server` is set up with its own `Authorization` header, which excludes a sign-in.
    pub(super) fn uses_static_header(&self, server: &str) -> bool {
        self.auth_mode(server) == Some(McpHttpAuthMode::StaticHeader)
    }

    fn expiring(rec: &McpOAuthRecord) -> bool {
        rec.expires_at_ms.is_some_and(|at| {
            // Refresh a minute early, or halfway through a shorter lifetime, so a token issued
            // for a minute or less is still used before it is replaced.
            let lifetime = at.saturating_sub(rec.updated_at_ms).max(0);
            at.saturating_sub(REFRESH_SKEW_MS.min(lifetime / 2)) <= now_ms()
        })
    }

    fn unexpired(rec: &McpOAuthRecord) -> bool {
        rec.expires_at_ms.is_some_and(|at| at > now_ms())
    }

    /// A current access token for `(server, account_id)`, refreshing first when expiring.
    pub async fn access_token_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Result<String, McpOAuthErrorCode> {
        Ok(self
            .current_token(server, account_id, allow_legacy_fallback, None)
            .await?)
    }

    /// [Self::access_token_for_account], saying why there is none. With `upstream_url` only while the server is still
    /// at that address, so a session that began before the server moved never gets the token of the new address.
    pub(super) async fn current_token(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: Option<&str>,
    ) -> Result<String, TokenFailure> {
        if self.uses_static_header(server) {
            return Err(TokenFailure::AuthModeConflict);
        }
        let mut rec =
            self.usable_record_at(server, account_id, allow_legacy_fallback, upstream_url)?;
        let storage_key = rec.storage_key();
        self.register_live_secret(&format!("oauth:{storage_key}:access"), &rec.access_token);
        if let Some(ref rt) = rec.refresh_token {
            self.register_live_secret(&format!("oauth:{storage_key}:refresh"), rt);
        }
        let unrefreshable_but_valid = rec.refresh_token.is_none() && Self::unexpired(&rec);
        if !Self::expiring(&rec) || unrefreshable_but_valid {
            return Ok(std::mem::take(&mut rec.access_token));
        }
        match self
            .refresh_token(
                server,
                account_id,
                allow_legacy_fallback,
                upstream_url,
                &rec.access_token,
            )
            .await
        {
            // Refreshed early on purpose: the token is still good until the server's own expiry.
            Err(TokenFailure::Transient) if Self::unexpired(&rec) => {
                Ok(std::mem::take(&mut rec.access_token))
            }
            other => other,
        }
    }

    /// A current access token for `server`, refreshing first when it is about to expire.
    pub async fn access_token(&self, server: &str) -> Result<String, McpOAuthErrorCode> {
        self.access_token_for_account(server, None, true).await
    }

    /// Refreshes `(server, account_id)`'s token after `rejected` was refused or expired.
    pub async fn refresh_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        rejected: &str,
    ) -> Result<String, McpOAuthErrorCode> {
        Ok(self
            .refresh_token(server, account_id, allow_legacy_fallback, None, rejected)
            .await?)
    }

    /// [Self::refresh_for_account], saying why there is no token. `upstream_url` as in [Self::current_token].
    ///
    /// Concurrent refreshes for the same `(server, account, server_url)` under the same
    /// auth-session epoch coalesce onto ONE in-flight request (detached when `self.shared` is set
    /// so caller drops never lose a rotated refresh token). Any sign-out or account switch bumps
    /// the epoch and discards stale in-flight results.
    pub(super) async fn refresh_token(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: Option<&str>,
        rejected: &str,
    ) -> Result<String, TokenFailure> {
        if self.uses_static_header(server) {
            return Err(TokenFailure::AuthModeConflict);
        }
        let mut initial =
            self.usable_record_at(server, account_id, allow_legacy_fallback, upstream_url)?;
        if initial.access_token != rejected && !Self::expiring(&initial) {
            return Ok(std::mem::take(&mut initial.access_token));
        }
        let lock_key = initial.storage_key();
        let flight_key = Self::flight_key_for_storage_key(&lock_key);
        let flight_scope = initial.server_url.clone();
        let stale_err = || TokenFailure::Refused(McpOAuthErrorCode::Refresh);

        if let Some(shared) = self.shared.get().and_then(std::sync::Weak::upgrade) {
            let (server, account_id, upstream_url, rejected) = (
                server.to_owned(),
                account_id.map(str::to_owned),
                upstream_url.map(str::to_owned),
                rejected.to_owned(),
            );
            return self
                .refresh_flights
                .coalesce(
                    flight_key.clone(),
                    flight_scope,
                    stale_err,
                    TokenFailure::Transient,
                    move |captured_epoch| async move {
                        shared
                            .refresh_token_here(
                                &server,
                                account_id.as_deref(),
                                allow_legacy_fallback,
                                upstream_url.as_deref(),
                                &rejected,
                                captured_epoch,
                            )
                            .await
                    },
                )
                .await;
        }
        self.refresh_flights
            .coalesce_inline(
                flight_key,
                flight_scope,
                stale_err,
                TokenFailure::Transient,
                |captured_epoch| {
                    self.refresh_token_here(
                        server,
                        account_id,
                        allow_legacy_fallback,
                        upstream_url,
                        rejected,
                        captured_epoch,
                    )
                },
            )
            .await
    }

    async fn send_refresh(&self, rec: &McpOAuthRecord, refresh_token: &str) -> RefreshAnswer {
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("resource", rec.resource.as_str()),
        ];
        super::entra::drop_resource(&mut form, &rec.issuer);
        let basic = Self::client_auth(
            &rec.client_id,
            rec.client_secret.as_deref(),
            rec.token_endpoint_auth,
            &mut form,
        );
        let answer = fetch::send(
            &self.guard,
            policy_of(rec),
            reqwest::Method::POST,
            &rec.token_endpoint,
            Body::Form(&form),
            basic,
            &self.server_headers(&rec.server),
        )
        .await;
        read_answer(answer)
    }

    async fn refresh_token_here(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: Option<&str>,
        rejected: &str,
        captured_flight_epoch: AuthSessionEpoch,
    ) -> Result<String, TokenFailure> {
        if self.uses_static_header(server) {
            return Err(TokenFailure::AuthModeConflict);
        }
        let usable =
            || self.usable_record_at(server, account_id, allow_legacy_fallback, upstream_url);
        // A named account may still use the older single record, so the lock is the one of the record found.
        let lock_key = usable()?.storage_key();
        let flight_key = Self::flight_key_for_storage_key(&lock_key);
        let _flight = self
            .lock_record(&lock_key)
            .await
            .map_err(|_| TokenFailure::Transient)?;
        if !self
            .refresh_flights
            .is_epoch_current(&flight_key, captured_flight_epoch)
        {
            return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
        }
        let mut rec = usable()?;
        if rec.storage_key() != lock_key {
            // The account got a record of its own while this waited.
            return Err(TokenFailure::Transient);
        }
        if rec.access_token != rejected && !Self::expiring(&rec) {
            return Ok(std::mem::take(&mut rec.access_token));
        }
        let Some(refresh_token) = rec.refresh_token.clone() else {
            if rec.access_token != rejected && Self::unexpired(&rec) {
                return Ok(std::mem::take(&mut rec.access_token));
            }
            self.mark_needs_sign_in(&mut rec);
            return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
        };
        if let Some(remaining) = self.issuer_backoff_remaining(&rec.issuer) {
            tracing::debug!(
                server = %rec.server,
                remaining_ms = remaining.as_millis() as u64,
                "MCP OAuth refresh deferred by shared per-issuer 429 backoff"
            );
            return Err(TokenFailure::Transient);
        }
        let mut from_session = rec.session();
        let captured_sign_in_epoch = self.sign_in_epoch(&lock_key);
        let captured_revoke_gen = self.server_revoke_generation(&rec.server);
        let mut answer = self.send_refresh(&rec, &refresh_token).await;
        if matches!(answer, RefreshAnswer::UnknownClient)
            && rec.client_kind == McpOAuthClientKind::Dynamic
        {
            // Once: a server that lost its clients often still takes the refresh token.
            if self.register_again(&mut rec).await {
                // `register_again` persisted the new dynamic client id under this lock.
                from_session = rec.session();
                answer = self.send_refresh(&rec, &refresh_token).await;
            }
            if matches!(answer, RefreshAnswer::UnknownClient) {
                Self::forget_registration(&mut rec);
            }
        }
        let epoch_stale = self.sign_in_epoch(&lock_key) != captured_sign_in_epoch
            || self.server_revoke_generation(&rec.server) != captured_revoke_gen
            || !self
                .refresh_flights
                .is_epoch_current(&flight_key, captured_flight_epoch);
        if epoch_stale {
            if let RefreshAnswer::Tokens(tokens) = answer {
                rec.access_token = tokens.access_token;
                rec.refresh_token = tokens.refresh_token;
                self.revoke_upstream(&rec).await;
            }
            tracing::info!(
                server = %rec.server,
                "discarding stale MCP OAuth refresh after sign-out or session switch"
            );
            return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
        }
        let tokens = match answer {
            RefreshAnswer::Tokens(tokens) => {
                self.clear_issuer_backoff(&rec.issuer);
                tokens
            }
            RefreshAnswer::RateLimited(retry_after) => {
                let wait = self.record_issuer_429(&rec.issuer, retry_after);
                tracing::info!(
                    server = %rec.server,
                    wait_ms = wait.as_millis() as u64,
                    "MCP OAuth refresh rate-limited (429); sharing per-issuer backoff"
                );
                return Err(TokenFailure::Transient);
            }
            RefreshAnswer::UnknownClient => {
                rec.spent_refresh = true;
                self.mark_needs_sign_in(&mut rec);
                return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
            }
            RefreshAnswer::Final { spent } => {
                rec.spent_refresh = spent;
                self.mark_needs_sign_in(&mut rec);
                return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
            }
            RefreshAnswer::Transient => {
                tracing::info!(server = %rec.server, "MCP OAuth refresh failed for now; the sign-in is kept");
                return Err(TokenFailure::Transient);
            }
            RefreshAnswer::Rejected => {
                tracing::warn!(server = %rec.server, "MCP OAuth refresh rejected; the sign-in is kept");
                return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
            }
        };
        rec.access_token = tokens.access_token;
        if tokens.refresh_token.is_some() {
            rec.refresh_token = tokens.refresh_token;
            rec.spent_refresh = false;
        }
        rec.expires_at_ms = tokens.expires_at_ms;
        if let Some(scopes) = tokens.scopes {
            rec.scopes = scopes;
        }
        rec.updated_at_ms = now_ms();
        rec.last_error = None;
        if self.save_renewed_session(&from_session, &rec).await? == RefreshSaved::Superseded {
            tracing::info!(
                server = %rec.server,
                "MCP OAuth refresh superseded before commit; revoking stale tokens"
            );
            self.revoke_upstream(&rec).await;
            return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
        }
        self.early_renewal_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&lock_key);
        self.register_live_secret(&format!("oauth:{lock_key}:access"), &rec.access_token);
        if let Some(ref rt) = rec.refresh_token {
            self.register_live_secret(&format!("oauth:{lock_key}:refresh"), rt);
        }
        if self
            .retire_stale_locked(&lock_key)
            .await
            .map_err(|code| match code {
                McpOAuthErrorCode::Store => TokenFailure::Transient,
                code => TokenFailure::Refused(code),
            })?
        {
            return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
        }
        Ok(std::mem::take(&mut rec.access_token))
    }

    /// Refreshes `server`'s token after `rejected` was refused or expired.
    pub async fn refresh(&self, server: &str, rejected: &str) -> Result<String, McpOAuthErrorCode> {
        self.refresh_for_account(server, None, true, rejected).await
    }

    /// Stores a renewed record atomically only while the store still holds `from_session`, so a
    /// concurrent sign-out or new sign-in (even in another process) is never overwritten.
    async fn save_renewed_session(
        &self,
        from_session: &McpOAuthSession,
        rec: &McpOAuthRecord,
    ) -> Result<RefreshSaved, TokenFailure> {
        let (mut tries, mut pause) = (1, SAVE_PAUSE);
        loop {
            match self.store.save_refreshed(from_session, rec) {
                Err(_) if tries < SAVE_TRIES => {
                    tries += 1;
                    tokio::time::sleep(pause).await;
                    pause *= 2;
                }
                Err(error) => {
                    tracing::warn!(server = %rec.server, kind = error.kind(), "a renewed MCP OAuth token could not be stored");
                    return Err(TokenFailure::of_store(error));
                }
                Ok(saved) => return Ok(saved),
            }
        }
    }

    /// Stores a renewed record. The old refresh token may be spent, so after any error the store is asked again: another
    /// process can hold it or its key, and a full disk or a file another program has open can be free a moment later.
    pub(super) async fn save_renewed(&self, rec: &McpOAuthRecord) -> Result<(), TokenFailure> {
        let (mut tries, mut pause) = (1, SAVE_PAUSE);
        loop {
            match self.store.save(rec) {
                Err(_) if tries < SAVE_TRIES => {
                    tries += 1;
                    tokio::time::sleep(pause).await;
                    pause *= 2;
                }
                Err(error) => {
                    tracing::warn!(server = %rec.server, kind = error.kind(), "a renewed MCP OAuth token could not be stored");
                    return Err(TokenFailure::of_store(error));
                }
                Ok(()) => return Ok(()),
            }
        }
    }

    /// Unix ms timestamp at which `rec` becomes eligible for background idle early-renewal.
    pub(super) fn early_renewal_due_at_ms(rec: &McpOAuthRecord) -> Option<i64> {
        if rec.needs_sign_in || rec.refresh_token.is_none() {
            return None;
        }
        let expires_at = rec.expires_at_ms?;
        let lifetime = expires_at.saturating_sub(rec.updated_at_ms).max(0);
        let lead = IDLE_EARLY_RENEWAL_LEAD_MS.min(lifetime / 2);
        Some(expires_at.saturating_sub(lead))
    }

    fn early_renewal_cooldown_remaining(&self, storage_key: &str) -> Option<Duration> {
        let now = tokio::time::Instant::now();
        let mut map = self
            .early_renewal_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let until = *map.get(storage_key)?;
        if now < until {
            Some(until.saturating_duration_since(now))
        } else {
            map.remove(storage_key);
            None
        }
    }

    fn eligible_early_renewal_records(&self) -> Vec<(String, McpOAuthRecord, i64)> {
        let settings = self.settings.get();
        let Ok(keys) = self.store.indexed_servers() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for key in keys {
            let Ok(Some(rec)) = self.store.load(&key) else {
                continue;
            };
            if !self.takes_sign_in(&rec.server) {
                continue;
            }
            if Self::http_url(&settings, &rec.server).as_deref() != Some(rec.server_url.as_str()) {
                continue;
            }
            if let Some(due_at) = Self::early_renewal_due_at_ms(&rec) {
                out.push((key, rec, due_at));
            }
        }
        out
    }

    /// Proactively renews near-expiry OAuth tokens during background idle passes through the
    /// shared single-flight, epoch-fenced refresh path. Returns how many records were renewed.
    pub async fn renew_expiring_records(&self) -> usize {
        let now = now_ms();
        let candidates = self.eligible_early_renewal_records();
        let mut renewed = 0;
        for (storage_key, rec, due_at) in candidates {
            if due_at > now {
                continue;
            }
            if self.issuer_backoff_remaining(&rec.issuer).is_some()
                || self
                    .early_renewal_cooldown_remaining(&storage_key)
                    .is_some()
            {
                continue;
            }
            match self
                .refresh_token(
                    &rec.server,
                    rec.account_id.as_deref(),
                    rec.account_id.is_none(),
                    Some(&rec.server_url),
                    &rec.access_token,
                )
                .await
            {
                Ok(_) => {
                    renewed += 1;
                }
                Err(TokenFailure::Transient) => {
                    self.early_renewal_backoff
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(
                            storage_key,
                            tokio::time::Instant::now() + EARLY_RENEWAL_TRANSIENT_COOLDOWN,
                        );
                }
                Err(TokenFailure::Refused(_) | TokenFailure::AuthModeConflict) => {}
            }
        }
        renewed
    }

    /// Earliest delay until the next stored OAuth record becomes due for background idle
    /// early-renewal, honoring active per-issuer 429 and transient failure backoffs.
    pub(super) fn next_early_renewal_delay(&self) -> Option<Duration> {
        let now = now_ms();
        let mut earliest: Option<Duration> = None;
        for (storage_key, rec, due_at) in self.eligible_early_renewal_records() {
            let mut wait = Duration::from_millis(due_at.saturating_sub(now).max(100) as u64);
            if let Some(backoff) = self.issuer_backoff_remaining(&rec.issuer) {
                wait = wait.max(backoff);
            }
            if let Some(cooldown) = self.early_renewal_cooldown_remaining(&storage_key) {
                wait = wait.max(cooldown);
            }
            earliest = Some(earliest.map_or(wait, |cur| cur.min(wait)));
        }
        earliest
    }

    fn mark_needs_sign_in(&self, rec: &mut McpOAuthRecord) {
        rec.needs_sign_in = true;
        rec.last_error = Some(McpOAuthErrorCode::Refresh);
        rec.updated_at_ms = now_ms();
        if self.store.save(rec).is_err() {
            tracing::warn!(server = %rec.server, "could not record that MCP OAuth needs sign-in");
        }
        if let Some(svc) = self.connectors_service()
            && let Err(error) =
                svc.mark_oauth_session_expired(&rec.server, rec.account_id.as_deref())
        {
            tracing::warn!(server = %rec.server, %error, "could not record that a connector needs sign-in");
        }
        self.note_change();
        tracing::info!(server = %rec.server, "MCP OAuth session needs sign-in again");
    }

    /// The server refused `token` even after a refresh: it needs a new sign-in. Nothing changes
    /// when a newer token was stored meanwhile.
    pub(crate) async fn mark_rejected_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        token: &str,
    ) {
        let usable = || self.usable_record_for_account(server, account_id, allow_legacy_fallback);
        let Ok(found) = usable() else { return };
        let Ok(_flight) = self.lock_record(&found.storage_key()).await else {
            return;
        };
        if let Ok(mut rec) = usable()
            && rec.storage_key() == found.storage_key()
            && rec.access_token == token
        {
            self.mark_needs_sign_in(&mut rec);
        }
    }
}
