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
/// Per-record retry cooldown when an authorization server rejects early-renewal while keeping the
/// existing sign-in (`needs_sign_in == false`), preventing a 100 ms wake busy-loop.
const EARLY_RENEWAL_REJECTED_COOLDOWN: Duration = Duration::from_secs(300);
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
        let captured_revoke_gen = self.server_revoke_generation(&rec.server);
        let refresh_started_at = tokio::time::Instant::now();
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
        let epoch_stale = self.server_revoke_generation(&rec.server) != captured_revoke_gen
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
                self.clear_issuer_backoff_if_before(&rec.issuer, refresh_started_at);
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
    #[cfg(test)]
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
                Err(TokenFailure::Refused(_) | TokenFailure::AuthModeConflict) => {
                    self.early_renewal_backoff
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(
                            storage_key,
                            tokio::time::Instant::now() + EARLY_RENEWAL_REJECTED_COOLDOWN,
                        );
                }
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

#[cfg(test)]
pub(in crate::oauth) mod tests {
    use super::super::{McpOAuthBroker, NetGuard, now_ms};
    use axum::{
        Form, Json, Router,
        extract::State,
        http::{StatusCode, header},
        response::IntoResponse,
        routing::post,
    };
    use goat2_contracts::{McpOAuthErrorCode, McpOAuthState, McpServerConfig};
    use goat2_host_kit::settings::SettingsStore;
    use goat2_host_secrets::mcp_oauth_store::{McpOAuthTokenStore, TokenEndpointAuth};
    use serde_json::json;
    use std::collections::{BTreeMap, HashMap};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::sync::{Notify, oneshot};

    #[derive(Default)]
    struct MockAuth {
        base: Mutex<String>,
        refreshes: AtomicUsize,
        revocations: AtomicUsize,
        token_seq: AtomicUsize,
        refresh_entered: Notify,
        refresh_gate: Mutex<Option<oneshot::Receiver<()>>>,
        refresh_override: Mutex<Option<(u16, String, Option<String>)>>,
    }

    async fn spawn_mock_auth() -> Arc<MockAuth> {
        let s = Arc::new(MockAuth::default());
        let app =
            Router::new()
                .route(
                    "/token",
                    post(
                        |State(s): State<Arc<MockAuth>>,
                         Form(_f): Form<HashMap<String, String>>| async move {
                            s.refreshes.fetch_add(1, Ordering::SeqCst);
                            let gate = s.refresh_gate.lock().unwrap().take();
                            s.refresh_entered.notify_one();
                            if let Some(gate) = gate {
                                let _ = gate.await;
                            }
                            if let Some((code, body, ra)) =
                                s.refresh_override.lock().unwrap().clone()
                            {
                                let mut resp =
                                    (StatusCode::from_u16(code).unwrap(), body).into_response();
                                if let Some(ra) = ra {
                                    resp.headers_mut().insert(
                                        header::RETRY_AFTER,
                                        header::HeaderValue::from_str(&ra).unwrap(),
                                    );
                                }
                                return resp;
                            }
                            let seq = 1 + s.token_seq.fetch_add(1, Ordering::SeqCst);
                            Json(json!({
                                "access_token": format!("at-new-{seq}"),
                                "token_type": "Bearer",
                                "refresh_token": format!("rt-new-{seq}"),
                                "expires_in": 3600
                            }))
                            .into_response()
                        },
                    ),
                )
                .route(
                    "/revoke",
                    post(|State(s): State<Arc<MockAuth>>| async move {
                        s.revocations.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }),
                )
                .with_state(s.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        *s.base.lock().unwrap() = format!("http://{addr}");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        s
    }

    pub(in crate::oauth) fn seed_broker(
        dir: &std::path::Path,
        base: &str,
        servers: &[&str],
    ) -> (Arc<McpOAuthBroker>, Arc<SettingsStore>, McpOAuthTokenStore) {
        let settings = Arc::new(SettingsStore::open(dir));
        let store = McpOAuthTokenStore::open(dir).unwrap();
        let url = format!("{base}/mcp");
        settings
            .update(|s| {
                for &srv in servers {
                    s.mcp_servers.insert(
                        srv.into(),
                        McpServerConfig::Http {
                            enabled: true,
                            url: url.clone(),
                            headers: BTreeMap::new(),
                        },
                    );
                }
            })
            .unwrap();
        let now = now_ms();
        for &srv in servers {
            let rec = goat2_host_secrets::mcp_oauth_store::McpOAuthRecord {
                server: srv.into(),
                account_id: None,
                account_label: None,
                server_url: url.clone(),
                resource: url.clone(),
                issuer: base.into(),
                authorization_endpoint: format!("{base}/authorize"),
                token_endpoint: format!("{base}/token"),
                revocation_endpoint: Some(format!("{base}/revoke")),
                client_id: "cid-1".into(),
                client_secret: None,
                token_endpoint_auth: TokenEndpointAuth::None,
                client_kind: goat2_contracts::McpOAuthClientKind::Dynamic,
                redirect_uri: "http://127.0.0.1:8080/cb".into(),
                access_token: format!("at-{srv}"),
                refresh_token: Some(format!("rt-{srv}")),
                expires_at_ms: Some(now + 3_600_000),
                scopes: vec!["read".into()],
                updated_at_ms: now,
                needs_sign_in: false,
                spent_refresh: false,
                last_error: None,
                allow_private_endpoints: false,
                allow_loopback_endpoints: true,
            };
            store.save(&rec).unwrap();
        }
        struct AllowAll;
        impl super::super::McpOAuthScope for AllowAll {
            fn allows(&self, _: &str, _: &str) -> bool {
                true
            }
        }
        let broker = Arc::new(McpOAuthBroker::new(
            McpOAuthTokenStore::open(dir).unwrap(),
            settings.clone(),
            NetGuard::system(),
        ));
        broker.set_scope(Arc::new(AllowAll));
        (broker, settings, store)
    }

    #[tokio::test]
    async fn concurrent_refreshes_coalesce_to_single_flight_for_success_and_transient_error() {
        let auth = spawn_mock_auth().await;
        let base = auth.base.lock().unwrap().clone();
        let dir = tempfile::tempdir().unwrap();
        let (broker, _, _) = seed_broker(dir.path(), &base, &["fake"]);

        let (release, gate) = oneshot::channel();
        *auth.refresh_gate.lock().unwrap() = Some(gate);
        *auth.refresh_override.lock().unwrap() = Some((503, "overloaded".into(), None));
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let b = broker.clone();
                tokio::spawn(async move { b.refresh("fake", "at-fake").await })
            })
            .collect();
        tokio::time::timeout(Duration::from_secs(5), auth.refresh_entered.notified())
            .await
            .unwrap();
        tokio::task::yield_now().await;
        let _ = release.send(());
        for t in tasks {
            assert!(t.await.unwrap().is_err());
        }
        assert_eq!(auth.refreshes.load(Ordering::SeqCst), 1);

        let (release_ok, gate_ok) = oneshot::channel();
        *auth.refresh_override.lock().unwrap() = None;
        *auth.refresh_gate.lock().unwrap() = Some(gate_ok);
        let ok_tasks: Vec<_> = (0..8)
            .map(|_| {
                let b = broker.clone();
                tokio::spawn(async move { b.refresh("fake", "at-fake").await })
            })
            .collect();
        tokio::time::timeout(Duration::from_secs(5), auth.refresh_entered.notified())
            .await
            .unwrap();
        tokio::task::yield_now().await;
        let _ = release_ok.send(());
        let mut tokens = Vec::new();
        for t in ok_tasks {
            tokens.push(t.await.unwrap().unwrap());
        }
        assert_eq!(auth.refreshes.load(Ordering::SeqCst), 2);
        assert!(tokens.iter().all(|t| t == &tokens[0]) && tokens[0] != "at-fake");
    }

    #[tokio::test]
    async fn in_flight_refresh_is_fenced_and_discarded_after_sign_out() {
        let auth = spawn_mock_auth().await;
        let base = auth.base.lock().unwrap().clone();
        let dir = tempfile::tempdir().unwrap();
        let (broker, settings, store) = seed_broker(dir.path(), &base, &["fake", "keep"]);

        // An abandoned begin_login (pending-login supersession only) must not fence or revoke an
        // in-flight refresh, and a default-account commit must not fence named accounts.
        let (rel_keep, gate_keep) = oneshot::channel();
        *auth.refresh_gate.lock().unwrap() = Some(gate_keep);
        let bk = broker.clone();
        let keeping = tokio::spawn(async move { bk.refresh("keep", "at-keep").await });
        tokio::time::timeout(Duration::from_secs(5), auth.refresh_entered.notified())
            .await
            .unwrap();
        let _abandoned = broker.bump_sign_in_epoch("keep");
        let named_key = McpOAuthBroker::flight_key_for_storage_key("fake#account-work");
        let named_epoch = broker.refresh_flights.epoch_of(&named_key);
        broker
            .refresh_flights
            .bump_account_epoch(&McpOAuthBroker::flight_key_for_storage_key("fake"));
        assert!(
            broker
                .refresh_flights
                .is_epoch_current(&named_key, named_epoch)
        );
        let _ = rel_keep.send(());
        let kept = keeping.await.unwrap().unwrap();
        assert_ne!(kept, "at-keep");
        assert_eq!(auth.revocations.load(Ordering::SeqCst), 0);

        let (release, gate) = oneshot::channel();
        *auth.refresh_gate.lock().unwrap() = Some(gate);
        let b1 = broker.clone();
        let refreshing = tokio::spawn(async move { b1.refresh("fake", "at-fake").await });
        tokio::time::timeout(Duration::from_secs(5), auth.refresh_entered.notified())
            .await
            .unwrap();
        let b2 = broker.clone();
        let revoking = tokio::spawn(async move { b2.revoke("fake").await });
        tokio::task::yield_now().await;
        let _ = release.send(());

        assert_eq!(
            refreshing.await.unwrap().unwrap_err(),
            McpOAuthErrorCode::Refresh
        );
        revoking.await.unwrap().unwrap();
        assert_eq!(
            broker.connection(&settings.get(), "fake").state,
            McpOAuthState::SignedOut
        );
        assert!(store.load("fake").unwrap().is_none());
        assert!(auth.revocations.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn shared_per_issuer_429_backoff_and_idle_early_renewal() {
        let auth = spawn_mock_auth().await;
        let base = auth.base.lock().unwrap().clone();
        let dir = tempfile::tempdir().unwrap();
        let (broker, settings, store) = seed_broker(dir.path(), &base, &["fake", "sibling"]);

        *auth.refresh_override.lock().unwrap() =
            Some((429, r#"{"error":"slow_down"}"#.into(), Some("45".into())));
        assert!(broker.refresh("fake", "at-fake").await.is_err());
        assert_eq!(auth.refreshes.load(Ordering::SeqCst), 1);

        // Sibling server on same issuer is immediately paused without hitting /token.
        *auth.refresh_override.lock().unwrap() = None;
        assert!(broker.refresh("sibling", "at-sibling").await.is_err());
        assert_eq!(auth.refreshes.load(Ordering::SeqCst), 1);
        assert!(broker.clear_issuer_backoff(&base));
        assert!(broker.refresh("sibling", "at-sibling").await.is_ok());
        assert_eq!(auth.refreshes.load(Ordering::SeqCst), 2);

        // Idle early renewal skips fresh tokens and renews near-expiry ones.
        assert_eq!(broker.renew_expiring_records().await, 0);
        let mut rec = store.load("fake").unwrap().unwrap();
        rec.updated_at_ms = now_ms() - 3_600_000;
        rec.expires_at_ms = Some(now_ms() + 120_000);
        store.save(&rec).unwrap();
        assert_eq!(broker.renew_expiring_records().await, 1);
        assert_ne!(store.load("fake").unwrap().unwrap().access_token, "at-fake");
        assert_eq!(
            broker.connection(&settings.get(), "fake").state,
            McpOAuthState::Connected
        );
    }
}
