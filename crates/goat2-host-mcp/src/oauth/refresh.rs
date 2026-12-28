//! Current access tokens: when to refresh, one refresh at a time, and what a failed one means.
//!
//! A refresh that fails says something about the sign-in only when the authorization server refuses it by name. Anything
//! else (no connection, an overloaded server, another process holding the record) leaves the record as it is.

use goat2_contracts::{McpHttpAuthMode, McpOAuthClientKind, McpOAuthErrorCode};
use goat2_host_secrets::mcp_oauth_store::McpOAuthRecord;
use goat2_host_secrets::store::StoreError;
use serde_json::Value;

use super::fetch::{self, Body, FetchError, Fetched};
use super::flow::{TokenSet, client_unknown, map_store_error, parse_token_response, policy_of};
use super::net_guard::GuardRefusal;
use super::{McpOAuthBroker, now_ms};

/// Refresh this long before the server's expiry.
const REFRESH_SKEW_MS: i64 = 60 * 1000;
/// How often a renewed token is offered to the store, and the first pause between two tries, which then doubles.
const SAVE_TRIES: u32 = 6;
const SAVE_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);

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
        Err(FetchError::TooLarge | FetchError::Guard(_)) => return RefreshAnswer::Rejected,
    };
    if let Some(tokens) = parse_token_response(&resp) {
        return RefreshAnswer::Tokens(tokens);
    }
    if client_unknown(&resp) {
        return RefreshAnswer::UnknownClient;
    }
    match (resp.status, oauth_error(&resp).as_deref()) {
        // A proxy or an overloaded server may repeat any text, so its body decides nothing.
        (408 | 429 | 500.., _) => RefreshAnswer::Transient,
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
    /// The server may replace the refresh token the moment it answers. So the refresh is a task of its own: when the
    /// call that asked for it is dropped, the new token is still stored.
    pub(super) async fn refresh_token(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: Option<&str>,
        rejected: &str,
    ) -> Result<String, TokenFailure> {
        let Some(shared) = self.shared.get().and_then(std::sync::Weak::upgrade) else {
            return self
                .refresh_token_here(
                    server,
                    account_id,
                    allow_legacy_fallback,
                    upstream_url,
                    rejected,
                )
                .await;
        };
        let (server, account_id, upstream_url, rejected) = (
            server.to_owned(),
            account_id.map(str::to_owned),
            upstream_url.map(str::to_owned),
            rejected.to_owned(),
        );
        tokio::spawn(async move {
            shared
                .refresh_token_here(
                    &server,
                    account_id.as_deref(),
                    allow_legacy_fallback,
                    upstream_url.as_deref(),
                    &rejected,
                )
                .await
        })
        .await
        .unwrap_or(Err(TokenFailure::Transient))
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
    ) -> Result<String, TokenFailure> {
        if self.uses_static_header(server) {
            return Err(TokenFailure::AuthModeConflict);
        }
        let usable =
            || self.usable_record_at(server, account_id, allow_legacy_fallback, upstream_url);
        // A named account may still use the older single record, so the lock is the one of the record found.
        let lock_key = usable()?.storage_key();
        let _flight = self
            .lock_record(&lock_key)
            .await
            .map_err(|_| TokenFailure::Transient)?;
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
        let mut answer = self.send_refresh(&rec, &refresh_token).await;
        if matches!(answer, RefreshAnswer::UnknownClient)
            && rec.client_kind == McpOAuthClientKind::Dynamic
        {
            // Once: a server that lost its clients often still takes the refresh token.
            if self.register_again(&mut rec).await {
                answer = self.send_refresh(&rec, &refresh_token).await;
            }
            if matches!(answer, RefreshAnswer::UnknownClient) {
                Self::forget_registration(&mut rec);
            }
        }
        let tokens = match answer {
            RefreshAnswer::Tokens(tokens) => tokens,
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
        self.save_renewed(&rec).await?;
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

    /// [Self::mark_rejected_for_account] for `server`'s own record.
    #[allow(dead_code)]
    pub(crate) async fn mark_rejected(&self, server: &str, token: &str) {
        self.mark_rejected_for_account(server, None, true, token)
            .await;
    }
}
