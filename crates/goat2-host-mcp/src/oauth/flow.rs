//! The authorization code flow with PKCE S256, Dynamic Client Registration, the callback,
//! and revocation. Refreshes are in [super::refresh].
//!
//! Login CSRF: a state is only ever created by the ui-token-authenticated login route, is 256 random
//! bits, single use and expires after [LOGIN_TTL_MS]. A code obtained by anyone else was issued
//! for another PKCE challenge, so exchanging it with this login's verifier fails at the
//! authorization server (OAuth 2.1 section 7.5.3).

mod callback;
mod pending;
mod revocation;
mod token;

use goat2_acp_mcp_bridge::endpoint_url::canonical_http_url;
use goat2_contracts::{
    McpOAuthClientKind, McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthLoginResponse,
};
pub use goat2_host_ports::mcp_oauth::McpOAuthCallback;
use goat2_host_secrets::SecretStore;
use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, TokenEndpointAuth};
use serde_json::{Value, json};

use super::discovery::{self, Discovered};
use super::fetch::{self, Body};
use super::server_headers::ServerHeaders;
use super::{McpOAuthBroker, RecordExt, now_ms, random_token};

pub(crate) use pending::PendingLogin;
pub use token::pkce_challenge;
pub(super) use token::{
    TokenSet, client_unknown, map_store_error, parse_token_response, policy_of,
};

use pending::MAX_PENDING;

/// Reports a sign-in state change when dropped, so every way out of the step that changed the
/// state (success, refusal, error) is heard by the UI exactly once.
struct NoteOnDrop<'a>(&'a McpOAuthBroker);

impl Drop for NoteOnDrop<'_> {
    fn drop(&mut self) {
        self.0.note_change();
    }
}

/// How long a started sign-in stays valid.
pub const LOGIN_TTL_MS: i64 = 10 * 60 * 1000;

/// Returns the host-configured verified HTTPS SEP-991 CIMD metadata URL (`GOAT2_MCP_CIMD_URL`),
/// disabled (`None`) by default until the hosted client metadata JSON endpoint is live.
fn env_cimd_client_id_url() -> Option<String> {
    let raw = std::env::var("GOAT2_MCP_CIMD_URL").ok()?;
    let trimmed = raw.trim();
    if goat2_contracts::contains_unresolved_secret_placeholder(trimmed) {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    (parsed.scheme() == "https" && parsed.host_str().is_some()).then(|| trimmed.to_owned())
}

fn cimd_public_client_allowed(d: &Discovered) -> bool {
    d.token_auth_methods.is_empty() || d.token_auth_methods.iter().any(|m| m == "none")
}

fn cimd_eligible(d: &Discovered) -> bool {
    d.client_id_metadata_document_supported && cimd_public_client_allowed(d)
}

enum DcrFailure {
    Unavailable,
    /// Any non-429 4xx HTTP refusal from the DCR endpoint; eligible for automatic CIMD fallback
    /// when a verified HTTPS CIMD metadata URL is configured and public clients are permitted.
    ClientRefused(u16),
    RateLimited,
    Other,
}

impl DcrFailure {
    fn into_error_code(self) -> McpOAuthErrorCode {
        match self {
            Self::Unavailable => McpOAuthErrorCode::RegistrationUnavailable,
            Self::ClientRefused(401 | 403) => McpOAuthErrorCode::DcrForbidden,
            Self::ClientRefused(_) | Self::RateLimited | Self::Other => {
                McpOAuthErrorCode::Registration
            }
        }
    }
}

impl McpOAuthBroker {
    /// P1-6 / P1-11: Read BYO OAuth client ID (or optional client secret) from the sealed
    /// keychain-backed connector vault first. Fail closed on decrypt/lock errors (NEVER fall
    /// back to plaintext FileSecretStore when sealed vault read errors); only check legacy
    /// FileSecretStore when the sealed slot is absent (`Ok(None)`).
    fn read_connector_vault_str(&self, key: &str) -> Result<Option<String>, McpOAuthErrorCode> {
        match self.store.load_sealed_connector_secret(key) {
            Ok(Some(bytes)) => {
                let s = std::str::from_utf8(&bytes)
                    .map_err(|_| McpOAuthErrorCode::Store)?
                    .trim()
                    .to_owned();
                return Ok((!s.is_empty()).then_some(s));
            }
            Ok(None) => {}
            Err(err) => return Err(map_store_error(err)),
        }
        let Some(svc) = self.connectors_service() else {
            return Ok(None);
        };
        let Ok(secrets) =
            goat2_host_secrets::store::FileSecretStore::open(svc.data_dir().join("secrets"))
        else {
            return Ok(None);
        };
        Ok(secrets
            .get(key)
            .ok()
            .flatten()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()))
    }

    fn configured_cimd_client_id_url(&self) -> Option<String> {
        if let Some(url) = self
            .cimd_url_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Some(url);
        }
        env_cimd_client_id_url()
    }

    async fn register_client(
        &self,
        d: &Discovered,
        redirect_uri: &str,
        scopes: &[String],
        configured: &ServerHeaders,
    ) -> Result<(String, Option<String>, TokenEndpointAuth), McpOAuthErrorCode> {
        self.register_client_detailed(d, redirect_uri, scopes, configured)
            .await
            .map_err(DcrFailure::into_error_code)
    }

    async fn register_client_detailed(
        &self,
        d: &Discovered,
        redirect_uri: &str,
        scopes: &[String],
        configured: &ServerHeaders,
    ) -> Result<(String, Option<String>, TokenEndpointAuth), DcrFailure> {
        let Some(endpoint) = &d.registration_endpoint else {
            return Err(DcrFailure::Unavailable);
        };
        let mut body = json!({
            "client_name": "GOAT",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": d.registration_auth_method(),
        });
        // A server that takes client metadata documents reads a client's scopes from the authorization request.
        if !scopes.is_empty() && !d.client_id_metadata_document_supported {
            body["scope"] = Value::String(scopes.join(" "));
        }
        let resp = fetch::send_with_limit(
            &self.guard,
            d.policy,
            reqwest::Method::POST,
            endpoint,
            Body::Json(&body),
            None,
            configured,
            fetch::MAX_DCR_RESPONSE_BYTES,
        )
        .await
        .map_err(|_| DcrFailure::Other)?;
        if resp.status == 429 {
            self.record_issuer_429(&d.issuer, resp.retry_after);
            return Err(DcrFailure::RateLimited);
        }
        if (400..500).contains(&resp.status) {
            return Err(DcrFailure::ClientRefused(resp.status));
        }
        let reg = resp
            .ok()
            .then(|| resp.json())
            .flatten()
            .ok_or(DcrFailure::Other)?;
        let client_id = reg
            .get("client_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(DcrFailure::Other)?
            .to_owned();
        let secret = reg
            .get("client_secret")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let auth = match (
            &secret,
            reg.get("token_endpoint_auth_method")
                .and_then(Value::as_str),
        ) {
            (None, _) | (_, Some("none")) => TokenEndpointAuth::None,
            (Some(_), Some("client_secret_post")) => TokenEndpointAuth::ClientSecretPost,
            (Some(_), _) => TokenEndpointAuth::ClientSecretBasic,
        };
        Ok((client_id, secret, auth))
    }

    /// Registers GOAT again for a sign-in whose client the server forgot, and puts the new client into rec. Only at
    /// the issuer and token endpoint of that sign-in. False when there is no new client.
    pub(super) async fn register_again(&self, rec: &mut McpOAuthRecord) -> bool {
        // Dropped before ([Self::forget_registration]): only a sign-in has an address to register.
        if rec.redirect_uri.is_empty() {
            return false;
        }
        let Ok(d) = self
            .discover_sign_in_fresh(&rec.server, &rec.server_url, None)
            .await
        else {
            return false;
        };
        if d.issuer != rec.issuer || d.token_endpoint != rec.token_endpoint {
            return false;
        }
        let configured = self.server_headers(&rec.server);
        let registered = self
            .register_client(&d, &rec.redirect_uri, &rec.scopes, &configured)
            .await;
        let Ok((client_id, client_secret, auth)) = registered else {
            return false;
        };
        rec.client_id = client_id;
        rec.client_secret = client_secret;
        rec.token_endpoint_auth = auth;
        // At once: a next try after a network error must not register one more.
        if self.store.save(rec).is_err() {
            tracing::warn!(server = %rec.server, "a new MCP OAuth client registration could not be stored");
        }
        tracing::info!(server = %rec.server, "the authorization server forgot GOAT's client; registered again");
        true
    }

    /// Makes the next sign-in register a client of its own instead of the one in rec.
    pub(super) fn forget_registration(rec: &mut McpOAuthRecord) {
        // A registration holds for one redirect address only, and no sign-in has this one.
        rec.redirect_uri.clear();
    }

    /// [Self::forget_registration] in the stored record, when it still has this client.
    async fn forget_stored_registration(&self, storage_key: &str, client_id: &str) {
        let Ok(_flight) = self.lock_record(storage_key).await else {
            return;
        };
        if let Ok(Some(mut rec)) = self.store.load(storage_key)
            && rec.client_id == client_id
            && rec.client_kind == McpOAuthClientKind::Dynamic
        {
            Self::forget_registration(&mut rec);
            if self.store.save(&rec).is_err() {
                tracing::warn!(server = %rec.server, "could not drop an MCP OAuth client the server forgot");
            }
        }
    }

    /// The exact scopes the catalog fixes for this app, when it does. A server added by hand is known
    /// by its address, so another name asks for no more.
    fn pinned_scopes(&self, server: &str) -> Option<Vec<String>> {
        use goat2_host_ports::connectors::catalog::{preset_for_url, sign_in_scopes};
        let by_id = self
            .connectors_service()
            .and_then(|svc| svc.registry.get(server))
            .and_then(|rec| rec.catalog_preset_id);
        let by_url = || preset_for_url(&self.enabled_http_url(server)?);
        let chosen = by_id
            .as_deref()
            .and_then(sign_in_scopes)
            .or_else(|| sign_in_scopes(&by_url()?))?;
        Some(chosen.iter().map(|scope| (*scope).to_owned()).collect())
    }

    /// Google names the account only when asked who signed in. `openid` and `email` show nothing else.
    fn with_identity_scopes(issuer: &str, mut scopes: Vec<String>) -> Vec<String> {
        if issuer == discovery::GOOGLE_ISSUER {
            for scope in ["openid", "email"] {
                if !scopes.iter().any(|s| s == scope) {
                    scopes.push(scope.to_owned());
                }
            }
        }
        scopes
    }

    // A disabled record must survive for re-enable and revocation, but cannot
    // start discovery, exchange a code or refresh access.
    fn enabled_http_url(&self, server: &str) -> Option<String> {
        match self.settings.get().mcp_servers.get(server)? {
            goat2_contracts::McpServerConfig::Http {
                enabled: true, url, ..
            } => Some(url.clone()),
            _ => None,
        }
    }

    /// Explicit retry / reconnect entry point: clears any cached unreachable-endpoint cooldown for
    /// `req.server` and then runs sign-in discovery fresh.
    pub async fn reconnect_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        self.clear_discovery_cooldown(&req.server);
        let storage_key =
            goat2_contracts::oauth_storage_key(&req.server, req.account_id.as_deref());
        if let Ok(Some(rec)) = self.store.load(&storage_key) {
            self.clear_issuer_backoff(&rec.issuer);
        }
        self.begin_login_inner(req, redirect_uri, true).await
    }

    /// Starts a sign-in: discovery, client registration, PKCE, and the authorization URL the
    /// person opens. `redirect_uri` is this host's loopback callback.
    pub async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        self.begin_login_inner(req, redirect_uri, false).await
    }

    async fn begin_login_inner(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
        bypass_cooldown: bool,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        req.validate()?;
        let server_url = self
            .enabled_http_url(&req.server)
            .ok_or(McpOAuthErrorCode::NotHttpServer)?;
        if goat2_contracts::contains_unresolved_secret_placeholder(&server_url)
            || self.has_unresolved_header_placeholder(&req.server)
        {
            tracing::warn!(
                server = %req.server,
                "MCP OAuth sign-in refused: unresolved secret placeholder in HTTP server config"
            );
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if let Err(refused) = canonical_http_url(&server_url) {
            tracing::warn!(server = %req.server, reason = refused.message(), "MCP OAuth sign-in refused");
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if self.uses_static_header(&req.server) {
            tracing::info!(server = %req.server, "MCP OAuth sign-in refused: the server has its own Authorization header");
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        // A record for another URL is signed out before this sign-in asks for tokens (#5560): revoked while its tokens
        // are the only ones, and never replaced unrevoked.
        self.retire_if_stale(&req.server).await?;
        let active_challenge = self.pending_challenge(&req.server, req.account_id.as_deref());
        let hint = active_challenge
            .as_ref()
            .and_then(|c| c.resource_metadata.as_deref());
        let d = if bypass_cooldown {
            self.discover_sign_in_fresh(&req.server, &server_url, hint)
                .await?
        } else {
            self.discover_sign_in(&req.server, &server_url, hint)
                .await?
        };

        let storage_key =
            goat2_contracts::oauth_storage_key(&req.server, req.account_id.as_deref());
        let previous = self.store.load(&storage_key).ok().flatten();
        let scopes = match (req.scopes.clone(), self.pinned_scopes(&req.server)) {
            // A caller can ask a pinned app for less, never for more.
            (Some(explicit), Some(pinned)) => {
                let allowed = Self::with_identity_scopes(&d.issuer, pinned);
                let asked: Vec<String> = explicit
                    .into_iter()
                    .filter(|scope| allowed.contains(scope))
                    .collect();
                if asked.is_empty() {
                    return Err(McpOAuthErrorCode::InvalidRequest);
                }
                asked
            }
            (Some(explicit), None) => explicit,
            // A pinned app asks for its fixed scopes only. What the server advertises, granted before
            // or demands in the middle of a tool call never widens them.
            (None, Some(pinned)) => Self::with_identity_scopes(&d.issuer, pinned),
            (None, None) => {
                let mut merged = d.scopes.clone();
                if let Some(ref challenge) = active_challenge {
                    if let Some(ref prev) = previous
                        && prev.resource_for(&server_url)
                    {
                        merged = super::challenge::merge_scopes(&prev.scopes, &merged);
                    }
                    if !challenge.scopes.is_empty() {
                        merged = super::challenge::merge_scopes(&merged, &challenge.scopes);
                    }
                }
                merged
            }
        };
        let cid_key = format!("connector-vault-{}-oauth_client_id", req.server);
        let csec_key = format!("connector-vault-{}-oauth_client_secret", req.server);
        let vault_client_id = self.read_connector_vault_str(&cid_key)?;
        let vault_client_secret = self.read_connector_vault_str(&csec_key)?;
        if let Some(ref csec) = vault_client_secret {
            self.register_live_secret(&format!("byo:{}:client_secret", req.server), csec);
        }
        let effective_static_client_id = req.client_id.clone().or(vault_client_id);
        let cimd_url = self.configured_cimd_client_id_url();
        let (client_id, client_secret, auth, client_kind) = match (
            &effective_static_client_id,
            &previous,
        ) {
            (Some(id), _) => {
                let auth_method = if vault_client_secret.is_some() {
                    TokenEndpointAuth::ClientSecretPost
                } else {
                    TokenEndpointAuth::None
                };
                (
                    id.clone(),
                    vault_client_secret,
                    auth_method,
                    McpOAuthClientKind::Static,
                )
            }
            // MCP Auth Spec order: pre-registered/BYO -> verified CIMD -> DCR.
            (None, _) if cimd_eligible(&d) && cimd_url.is_some() => (
                cimd_url.unwrap_or_default(),
                None,
                TokenEndpointAuth::None,
                McpOAuthClientKind::Cimd,
            ),
            // Reuse this account's earlier dynamic registration when nothing it depends on moved
            // and requested scopes have not widened beyond previously registered scopes.
            (None, Some(prev))
                if prev.client_kind == McpOAuthClientKind::Dynamic
                    && prev.issuer == d.issuer
                    && prev.redirect_uri == redirect_uri
                    && scopes.iter().all(|s| prev.scopes.contains(s)) =>
            {
                (
                    prev.client_id.clone(),
                    prev.client_secret.clone(),
                    prev.token_endpoint_auth,
                    McpOAuthClientKind::Dynamic,
                )
            }
            (None, _) => {
                let configured = self.server_headers(&req.server);
                match self
                    .register_client_detailed(&d, redirect_uri, &scopes, &configured)
                    .await
                {
                    Ok((id, secret, auth)) => (id, secret, auth, McpOAuthClientKind::Dynamic),
                    // Automatic CIMD fallback when an HTTPS metadata URL is configured and
                    // DCR returns a non-429 4xx refusal (never on 429 or 5xx/network errors).
                    Err(DcrFailure::ClientRefused(status))
                        if cimd_url.is_some() && cimd_public_client_allowed(&d) =>
                    {
                        tracing::info!(
                            server = %req.server,
                            status,
                            "DCR returned non-429 4xx refusal; falling back to configured HTTPS CIMD client_id"
                        );
                        (
                            cimd_url.unwrap_or_default(),
                            None,
                            TokenEndpointAuth::None,
                            McpOAuthClientKind::Cimd,
                        )
                    }
                    Err(err) => return Err(err.into_error_code()),
                }
            }
        };

        let state = random_token();
        let verifier = random_token();
        let mut url =
            url::Url::parse(&d.authorization_endpoint).map_err(|_| McpOAuthErrorCode::Discovery)?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &client_id)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("code_challenge", &pkce_challenge(&verifier))
                .append_pair("code_challenge_method", "S256")
                .append_pair("state", &state)
                .append_pair("resource", &d.resource);
            if !scopes.is_empty() {
                q.append_pair("scope", &scopes.join(" "));
            }
            // Google issues a refresh token only when asked for offline access with a fresh
            // consent. Without one the person would have to sign in again every hour.
            if d.issuer == discovery::GOOGLE_ISSUER {
                q.append_pair("access_type", "offline")
                    .append_pair("prompt", "consent");
            }
        }
        super::entra::drop_resource_from_url(&mut url, &d.issuer);
        let expires_at_ms = now_ms() + LOGIN_TTL_MS;
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        pending.retain(|p| p.expires_at_ms > now && p.storage_key != storage_key);
        while pending.len() >= MAX_PENDING {
            pending.remove(0);
        }
        // Taken under the pending lock, like the sign-out's bump, so the newest started sign-in
        // (or a later server-wide or per-account sign-out) always wins over an older exchange still
        // in flight.
        let epoch = self.bump_sign_in_epoch(&storage_key);
        let server_revoke_gen = self.server_revoke_generation(&req.server);
        if req.return_to_mobile_app
            && let Some(ref scheme) = req.mobile_scheme
        {
            self.mobile_return_schemes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(state.clone(), scheme.clone());
        }
        pending.push(PendingLogin {
            state,
            server: req.server.clone(),
            account_id: req.account_id.clone(),
            account_label: req.account_label.clone(),
            storage_key,
            server_url,
            verifier,
            discovered: d,
            client_id,
            client_secret,
            auth,
            client_kind,
            redirect_uri: redirect_uri.to_owned(),
            scopes,
            expires_at_ms,
            epoch,
            server_revoke_gen,
        });
        drop(pending);
        self.note_change();
        Ok(McpOAuthLoginResponse {
            server: req.server,
            authorization_url: url.to_string(),
            expires_at_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_google_is_asked_who_signed_in() {
        let base = vec!["scope.read".to_owned()];
        assert_eq!(
            McpOAuthBroker::with_identity_scopes(discovery::GOOGLE_ISSUER, base.clone()),
            ["scope.read", "openid", "email"]
        );
        assert_eq!(
            McpOAuthBroker::with_identity_scopes("https://auth.example.com", base.clone()),
            base
        );
    }

    #[tokio::test]
    async fn cimd_fallback_activates_on_non_429_4xx_dcr_refusal_but_never_on_429_or_5xx() {
        use axum::extract::State;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};
        use axum::{Json, Router};
        use goat2_contracts::{McpOAuthClientKind, McpServerConfig};
        use goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore;
        use goat2_host_storage::SettingsStore;
        use serde_json::json;
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};

        let dcr_resp: Arc<Mutex<(u16, String, Option<String>)>> = Arc::new(Mutex::new((
            403,
            r#"{"error":"access_denied"}"#.into(),
            None,
        )));
        let base_holder: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let app = Router::new()
            .route(
                "/mcp",
                post({
                    let b = base_holder.clone();
                    move || async move {
                        let base = b.lock().unwrap().clone();
                        let h = format!(
                            r#"Bearer resource_metadata="{base}/.well-known/oauth-protected-resource""#
                        );
                        (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, h)])
                    }
                }),
            )
            .route(
                "/.well-known/oauth-protected-resource",
                get({
                    let b = base_holder.clone();
                    move || async move {
                        let base = b.lock().unwrap().clone();
                        Json(json!({"resource": format!("{base}/mcp"), "authorization_servers": [base]}))
                    }
                }),
            )
            .route(
                "/.well-known/oauth-authorization-server",
                get({
                    let b = base_holder.clone();
                    move || async move {
                        let base = b.lock().unwrap().clone();
                        Json(json!({
                            "issuer": base,
                            "authorization_endpoint": format!("{base}/authorize"),
                            "token_endpoint": format!("{base}/token"),
                            "registration_endpoint": format!("{base}/register"),
                            "code_challenge_methods_supported": ["S256"]
                        }))
                    }
                }),
            )
            .route(
                "/register",
                post(|State(d): State<Arc<Mutex<(u16, String, Option<String>)>>>| async move {
                    let (code, body, ra) = d.lock().unwrap().clone();
                    let mut resp = (StatusCode::from_u16(code).unwrap(), body).into_response();
                    if let Some(ra) = ra {
                        resp.headers_mut()
                            .insert(header::RETRY_AFTER, header::HeaderValue::from_str(&ra).unwrap());
                    }
                    resp
                }),
            )
            .with_state(dcr_resp.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        *base_holder.lock().unwrap() = base.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        settings
            .update(|s| {
                s.mcp_servers.insert(
                    "fake".into(),
                    McpServerConfig::Http {
                        enabled: true,
                        url: format!("{base}/mcp"),
                        headers: BTreeMap::new(),
                    },
                );
            })
            .unwrap();
        let broker = McpOAuthBroker::new(
            McpOAuthTokenStore::open(dir.path()).unwrap(),
            settings,
            super::NetGuard::system(),
        );
        let req = || McpOAuthLoginRequest {
            server: "fake".into(),
            account_id: None,
            account_label: None,
            client_id: None,
            scopes: None,
            return_to_mobile_app: false,
            mobile_scheme: None,
        };
        let redir = "http://127.0.0.1:8080/cb";

        // Without HTTPS CIMD URL (or with insecure http://), 403 returns DcrForbidden.
        assert_eq!(
            broker.begin_login(req(), redir).await.unwrap_err(),
            McpOAuthErrorCode::DcrForbidden
        );
        broker.set_cimd_client_id_url(Some("http://insecure.example/client.json".into()));
        assert_eq!(
            broker.begin_login(req(), redir).await.unwrap_err(),
            McpOAuthErrorCode::DcrForbidden
        );

        // Verified HTTPS CIMD URL activates on non-429 4xx (400, 403, 404).
        let cimd = "https://clients.example.com/goat-mcp-client.json";
        broker.set_cimd_client_id_url(Some(cimd.into()));
        for code in [400, 403, 404] {
            *dcr_resp.lock().unwrap() = (
                code,
                r#"{"error":"registration_not_supported"}"#.into(),
                None,
            );
            let started = broker.begin_login(req(), redir).await.unwrap();
            let parsed = url::Url::parse(&started.authorization_url).unwrap();
            let cid = parsed
                .query_pairs()
                .find(|(k, _)| k == "client_id")
                .map(|(_, v)| v.into_owned());
            assert_eq!(cid.as_deref(), Some(cimd));
            let pending = broker.pending.lock().unwrap();
            assert!(
                pending
                    .values()
                    .any(|p| p.client_kind == McpOAuthClientKind::Cimd)
            );
        }

        // 429 and 503 never fall back to CIMD; 429 arms shared per-issuer backoff.
        *dcr_resp.lock().unwrap() = (429, r#"{"error":"slow_down"}"#.into(), Some("20".into()));
        assert_eq!(
            broker.begin_login(req(), redir).await.unwrap_err(),
            McpOAuthErrorCode::Registration
        );
        assert!(broker.issuer_backoff_remaining(&base).is_some());
        *dcr_resp.lock().unwrap() = (503, "down".into(), None);
        assert_eq!(
            broker.begin_login(req(), redir).await.unwrap_err(),
            McpOAuthErrorCode::Registration
        );
    }
}
