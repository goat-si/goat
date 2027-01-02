//! OAuth callback completion, authorization-code exchange, account record lookup, and sealed
//! connector secret persistence.

use goat2_contracts::{McpOAuthClientKind, McpOAuthErrorCode};
use goat2_host_secrets::mcp_oauth_store::McpOAuthRecord;

use super::super::fetch::{self, Body, Fetched};
use super::super::net_guard::EndpointPolicy;
use super::super::refresh::TokenFailure;
use super::super::server_headers::ServerHeaders;
use super::super::{McpOAuthBroker, RecordExt, now_ms};
use super::pending::PendingLogin;
use super::token::{client_unknown, map_store_error, parse_token_response, policy_of};
use super::{McpOAuthCallback, NoteOnDrop};

impl McpOAuthBroker {
    /// Finishes a sign-in from the loopback callback. Returns the server name.
    pub async fn complete_login(&self, cb: McpOAuthCallback) -> Result<String, McpOAuthErrorCode> {
        let state = cb.state.as_deref().ok_or(McpOAuthErrorCode::InvalidState)?;
        let p = self
            .take_pending(state)
            .ok_or(McpOAuthErrorCode::InvalidState)?;
        // The pending login has ended, whatever follows: the UI hears it once this returns (and
        // the record, on success, is stored by then). A callback with no pending login changes
        // nothing and says nothing.
        let _ended = NoteOnDrop(self);
        let (storage_key, epoch) = (p.storage_key.clone(), p.epoch);
        let result = self.finish_login(p, cb).await;
        if let Err(code) = &result {
            let mut failures = self
                .sign_in_failures
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // A newer sign-in or a sign-out since then is the person's latest word.
            if self.sign_in_epoch(&storage_key) == epoch {
                failures.insert(storage_key, *code);
            }
        }
        result
    }

    /// Sends the code to the token endpoint.
    async fn exchange_code(
        &self,
        p: &PendingLogin,
        code: &str,
        configured: &ServerHeaders,
    ) -> Result<Fetched, McpOAuthErrorCode> {
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", p.redirect_uri.as_str()),
            ("code_verifier", p.verifier.as_str()),
            ("resource", p.discovered.resource.as_str()),
        ];
        super::super::entra::drop_resource(&mut form, &p.discovered.issuer);
        let basic = Self::client_auth(&p.client_id, p.client_secret.as_deref(), p.auth, &mut form);
        fetch::send(
            &self.guard,
            p.discovered.policy,
            reqwest::Method::POST,
            &p.discovered.token_endpoint,
            Body::Form(&form),
            basic,
            configured,
        )
        .await
        .map_err(|_| McpOAuthErrorCode::TokenExchange)
    }

    async fn finish_login(
        &self,
        mut p: PendingLogin,
        cb: McpOAuthCallback,
    ) -> Result<String, McpOAuthErrorCode> {
        if self.enabled_http_url(&p.server).is_none() || self.uses_static_header(&p.server) {
            return Err(McpOAuthErrorCode::InvalidState);
        }
        if let Some(error) = cb.error.as_deref() {
            if matches!(error, "invalid_client" | "unauthorized_client") {
                self.forget_stored_registration(&p.storage_key, &p.client_id)
                    .await;
            }
            return Err(McpOAuthErrorCode::AccessDenied);
        }
        match cb.iss.as_deref() {
            // RFC 9207 section 2.4: simple string comparison, so a trailing slash is another issuer (#5561).
            Some(iss) if iss != p.discovered.issuer => {
                return Err(McpOAuthErrorCode::IssuerMismatch);
            }
            None if p.discovered.iss_parameter_supported => {
                return Err(McpOAuthErrorCode::IssuerMismatch);
            }
            _ => {}
        }
        let code = cb
            .code
            .as_deref()
            .filter(|c| !c.is_empty())
            .ok_or(McpOAuthErrorCode::InvalidState)?;
        let configured = self.server_headers(&p.server);
        let mut resp = self.exchange_code(&p, code, &configured).await?;
        if p.client_kind == McpOAuthClientKind::Dynamic && client_unknown(&resp) {
            // The server forgot the client since the sign-in began. Once: some servers take the code from a new one,
            // and where they do not, the next sign-in does not start with the old client again.
            self.forget_stored_registration(&p.storage_key, &p.client_id)
                .await;
            (p.client_id, p.client_secret, p.auth) = self
                .register_client(&p.discovered, &p.redirect_uri, &p.scopes, &configured)
                .await?;
            tracing::info!(server = %p.server, "the authorization server forgot GOAT's client; registered again");
            resp = self.exchange_code(&p, code, &configured).await?;
        }
        let tokens = parse_token_response(&resp).ok_or(McpOAuthErrorCode::TokenExchange)?;
        // The person's own label for the slot wins over what the server calls the account.
        let identity = tokens.identity;
        let account_label = p.account_label.clone().or_else(|| identity.clone());
        let record = McpOAuthRecord {
            server: p.server.clone(),
            account_id: p.account_id.clone(),
            account_label: account_label.clone(),
            server_url: p.server_url.clone(),
            resource: p.discovered.resource.clone(),
            issuer: p.discovered.issuer.clone(),
            authorization_endpoint: p.discovered.authorization_endpoint.clone(),
            token_endpoint: p.discovered.token_endpoint.clone(),
            revocation_endpoint: p.discovered.revocation_endpoint.clone(),
            client_id: p.client_id.clone(),
            client_secret: p.client_secret.clone(),
            token_endpoint_auth: p.auth,
            client_kind: p.client_kind,
            redirect_uri: p.redirect_uri.clone(),
            scopes: tokens.scopes.unwrap_or_else(|| p.scopes.clone()),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at_ms: tokens.expires_at_ms,
            updated_at_ms: now_ms(),
            needs_sign_in: false,
            spent_refresh: false,
            last_error: None,
            allow_private_endpoints: p.discovered.policy.allow_private,
            allow_loopback_endpoints: p.discovered.policy.allow_loopback,
        };
        {
            // Acquire in deterministic order (`server` -> `storage_key`, matching `revoke`) so a
            // concurrent server-wide `revoke(server)` and a late named-account commit serialize
            // cleanly without deadlock.
            let locked = async {
                let server = self.lock_record(&p.server).await?;
                let account = match p.storage_key != p.server {
                    true => Some(self.lock_record(&p.storage_key).await?),
                    false => None,
                };
                Ok::<_, McpOAuthErrorCode>((account, server))
            };
            let _flight = match locked.await {
                Ok(guards) => guards,
                Err(code) => {
                    // Not stored, so revoked: never left valid and unknown.
                    self.revoke_upstream(&record).await;
                    return Err(code);
                }
            };
            // A sign-out (account-level or server-wide) happened or a newer sign-in started while
            // this code was being exchanged: the person's latest choice wins, so these tokens are
            // revoked and dropped.
            if self.sign_in_epoch(&p.storage_key) != p.epoch
                || self.server_revoke_generation(&p.server) != p.server_revoke_gen
            {
                tracing::info!(server = %p.server, "MCP OAuth sign-in superseded during the code exchange");
                self.revoke_upstream(&record).await;
                return Err(McpOAuthErrorCode::InvalidState);
            }
            // The server was removed, its URL changed (#5560) or it got its own Authorization header while the person
            // signed in: these tokens are for nothing configured, so they are revoked instead of stored.
            if self.enabled_http_url(&p.server).as_deref() != Some(p.server_url.as_str())
                || self.uses_static_header(&p.server)
            {
                tracing::info!(server = %p.server, "MCP OAuth sign-in for a removed or retargeted server dropped");
                self.revoke_upstream(&record).await;
                return Err(McpOAuthErrorCode::InvalidState);
            }
            // A record for another URL (the URL changed and back during this sign-in) is signed out first.
            if let Err(code) = self.retire_stale_locked(&p.server).await {
                // Not stored, so revoked: never left valid and unknown.
                self.revoke_upstream(&record).await;
                return Err(code);
            }
            if let Err(error) = self.store.save(&record) {
                self.revoke_upstream(&record).await;
                return Err(map_store_error(error));
            }
            // Fence any refresh flight started before this login committed and wake the
            // background idle early-renewal worker so first-time sign-ins are scheduled.
            let flight_key = Self::flight_key_for_storage_key(&p.storage_key);
            self.refresh_flights.bump_account_epoch(&flight_key);
            if p.account_id.is_none() {
                self.refresh_flights.bump_target_epoch(&p.server);
            }
            self.revoke_wake.notify_one();
            self.clear_challenge(&p.storage_key);
            self.register_live_secret(
                &format!("oauth:{}:access", p.storage_key),
                &record.access_token,
            );
            if let Some(ref rt) = record.refresh_token {
                self.register_live_secret(&format!("oauth:{}:refresh", p.storage_key), rt);
            }
        }
        if let Some(prompts) = self.thread_prompts() {
            prompts.signed_in(&p.server, p.account_id.as_deref());
        }
        // P1-7: Mark account authenticated, then run live `tools/list` host verification to
        // populate tool metadata and transition `NeedsAuth -> Connected` (or `NeedsReconsent`).
        // Never falsely promote a connector to `Connected` without verified `tools/list`, and
        // never silently discard registry persistence failures.
        if let Some(svc) = self.connectors_service()
            && svc.registry.get(&p.server).is_some()
        {
            svc.mark_oauth_account_authenticated(
                &p.server,
                p.account_id.as_deref(),
                p.account_label.as_deref(),
                identity.as_deref(),
            )
            .map_err(|_| McpOAuthErrorCode::Store)?;
            if let Err(err) = self
                .verify_and_sync_connector_surface(
                    &p.server,
                    p.account_id.as_deref(),
                    p.account_id.is_none(),
                    None,
                )
                .await
                && let Err(persist_err) = svc.mark_verification_degraded(&p.server, &err)
            {
                tracing::warn!(server = %p.server, %persist_err, "could not persist degraded connector status after failed tools/list");
            }
        }
        tracing::info!(server = %p.server, "MCP OAuth sign-in completed");
        Ok(p.server)
    }

    /// The server+account's usable record for its current URL.
    ///
    /// When `account_id` is `Some`, loads that exact `OAuthAccountKey` (`server#account-<id>`).
    /// Only when `allow_legacy_fallback` is true (i.e. implicit default account rather than an
    /// explicit multi-account selection) may it fall back to a legacy single-account record whose
    /// `account_id` is `None`.
    pub(crate) fn usable_record_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Result<McpOAuthRecord, TokenFailure> {
        let refused = |code| TokenFailure::Refused(code);
        let url = self
            .enabled_http_url(server)
            .ok_or(refused(McpOAuthErrorCode::NotHttpServer))?;
        let exact = self
            .store
            .load_account(server, account_id)
            .map_err(TokenFailure::of_store)?
            .filter(|r| r.resource_for(&url));
        let rec = match exact {
            Some(r) => r,
            None if allow_legacy_fallback && account_id.is_some() => self
                .store
                .load(server)
                .map_err(TokenFailure::of_store)?
                .filter(|r| r.resource_for(&url) && r.account_id.is_none())
                .ok_or(refused(McpOAuthErrorCode::Refresh))?,
            None => return Err(refused(McpOAuthErrorCode::Refresh)),
        };
        if rec.needs_sign_in {
            return Err(refused(McpOAuthErrorCode::Refresh));
        }
        Ok(rec)
    }

    /// [Self::usable_record_for_account], and with `upstream_url` only while the server is still at that address.
    pub(in crate::oauth) fn usable_record_at(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: Option<&str>,
    ) -> Result<McpOAuthRecord, TokenFailure> {
        let rec = self.usable_record_for_account(server, account_id, allow_legacy_fallback)?;
        if upstream_url.is_some_and(|url| !rec.resource_for(url)) {
            return Err(TokenFailure::Refused(McpOAuthErrorCode::Refresh));
        }
        Ok(rec)
    }

    /// The endpoint policy fixed at sign-in for `(server, account_id)`.
    pub(crate) fn endpoint_policy_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Result<EndpointPolicy, TokenFailure> {
        Ok(policy_of(&self.usable_record_for_account(
            server,
            account_id,
            allow_legacy_fallback,
        )?))
    }

    /// Whether any account of the server is still signed in here.
    pub(in crate::oauth) fn has_sign_in(&self, server: &str) -> Result<bool, McpOAuthErrorCode> {
        let accounts = format!("{server}#account-");
        let keys = self.store.indexed_servers().map_err(map_store_error)?;
        Ok(keys
            .iter()
            .any(|key| key == server || key.starts_with(&accounts)))
    }

    /// Seals a connector vault secret (e.g. BYO OAuth client ID/secret or API key) under the
    /// authoritative OS keychain / master key and registers its 3 wire forms for live redaction.
    pub fn save_sealed_connector_secret(
        &self,
        slot_key: &str,
        plaintext: &[u8],
    ) -> Result<(), McpOAuthErrorCode> {
        self.store
            .save_sealed_connector_secret(slot_key, plaintext)
            .map_err(map_store_error)?;
        if let Ok(text) = std::str::from_utf8(plaintext) {
            self.register_live_secret(&format!("vault:{slot_key}"), text);
        }
        Ok(())
    }

    /// Whether a connector vault slot is filled. The secret is not opened to find out.
    pub fn has_sealed_connector_secret(&self, slot_key: &str) -> bool {
        self.store
            .has_sealed_connector_secret(slot_key)
            .unwrap_or(false)
    }
}
