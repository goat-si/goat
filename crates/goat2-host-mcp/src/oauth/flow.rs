//! The authorization code flow with PKCE S256, Dynamic Client Registration, the callback,
//! single-flight refresh and revocation.
//!
//! Login CSRF: a state is only ever created by the ui-token-authenticated login route, is 256 random
//! bits, single use and expires after [LOGIN_TTL_MS]. A code obtained by anyone else was issued
//! for another PKCE challenge, so exchanging it with this login's verifier fails at the
//! authorization server (OAuth 2.1 section 7.5.3).

use goat2_contracts::{
    McpOAuthClientKind, McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthLoginResponse,
};
pub use goat2_host_ports::mcp_oauth::McpOAuthCallback;
use goat2_host_secrets::SecretStore;
use goat2_host_secrets::mcp_oauth_store::{
    McpOAuthRecord, PendingMcpRevocation, TokenEndpointAuth,
};
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::discovery::{self, Discovered};
use super::fetch::{self, Body, FetchError, Fetched};
use super::net_guard::{EndpointPolicy, GuardRefusal};
use super::{McpOAuthBroker, RecordExt, now_ms, random_token};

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
/// Longest account name kept for display.
const ACCOUNT_IDENTITY_MAX_CHARS: usize = 120;
/// Most sign-ins waiting for their callback at once.
const MAX_PENDING: usize = 16;
/// Refresh this long before the server's expiry.
pub const REFRESH_SKEW_MS: i64 = 60 * 1000;

/// One started sign-in. Holds the PKCE verifier and the client secret, so it is never printed.
pub(crate) struct PendingLogin {
    state: String,
    server: String,
    account_id: Option<String>,
    account_label: Option<String>,
    storage_key: String,
    server_url: String,
    verifier: String,
    discovered: Discovered,
    client_id: String,
    client_secret: Option<String>,
    auth: TokenEndpointAuth,
    client_kind: McpOAuthClientKind,
    redirect_uri: String,
    scopes: Vec<String>,
    expires_at_ms: i64,
    /// The storage key's sign-in epoch this login started under; it may only store its tokens while
    /// the epoch is unchanged (no sign-out and no newer sign-in started since).
    epoch: u64,
    /// Server-wide revocation generation captured when this login started; prevents a late first
    /// named-account code exchange from committing after a server-wide `revoke(server)`.
    server_revoke_gen: u64,
}

/// Returns the host-configured verified HTTPS SEP-991 CIMD metadata URL (`GOAT2_MCP_CIMD_URL`),
/// disabled (`None`) by default until the hosted client metadata JSON endpoint is live.
fn configured_cimd_client_id_url() -> Option<String> {
    let raw = std::env::var("GOAT2_MCP_CIMD_URL").ok()?;
    let trimmed = raw.trim();
    let parsed = url::Url::parse(trimmed).ok()?;
    (parsed.scheme() == "https" && parsed.host_str().is_some()).then(|| trimmed.to_owned())
}

fn cimd_eligible(d: &Discovered) -> bool {
    d.client_id_metadata_document_supported
        && (d.token_auth_methods.is_empty() || d.token_auth_methods.iter().any(|m| m == "none"))
}

fn map_store_error(err: goat2_host_secrets::store::StoreError) -> McpOAuthErrorCode {
    if err.kind() == "locked" {
        McpOAuthErrorCode::StoreLocked
    } else {
        McpOAuthErrorCode::Store
    }
}

/// RFC 7636 S256 challenge for `verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

struct TokenSet {
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: Option<i64>,
    scopes: Option<Vec<String>>,
    /// Who signed in, when the server says ([account_identity]).
    identity: Option<String>,
}

/// The signed-in account's name for display, from what the token endpoint answered: the email in an
/// OpenID Connect ID token, else a workspace, team or account name beside the tokens. None when the
/// server names nobody. The ID token came straight from the token endpoint over TLS, so its
/// signature adds nothing here (OpenID Connect Core 3.1.3.7). It is not stored and decides nothing.
fn account_identity(body: &Value) -> Option<String> {
    use base64::Engine as _;
    let claims: Option<Value> = body
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(|jwt| jwt.split('.').nth(1))
        .and_then(|part| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(part.trim_end_matches('='))
                .ok()
        })
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let in_claims = ["/email", "/preferred_username", "/name"]
        .iter()
        .filter_map(|path| claims.as_ref()?.pointer(path));
    let in_body = [
        "/email",
        "/user/email",
        "/owner/user/person/email",
        "/workspace_name",
        "/team/name",
        "/organization/name",
        "/user/name",
    ]
    .iter()
    .filter_map(|path| body.pointer(path));
    in_claims
        .chain(in_body)
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|name| {
            !name.is_empty()
                && name.chars().count() <= ACCOUNT_IDENTITY_MAX_CHARS
                && !name.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

fn parse_token_response(resp: &Fetched) -> Option<TokenSet> {
    if !resp.ok() {
        return None;
    }
    let body = resp.json()?;
    let access_token = body.get("access_token")?.as_str()?.to_owned();
    if access_token.is_empty() || access_token.contains(['\r', '\n']) {
        return None;
    }
    if let Some(kind) = body.get("token_type").and_then(Value::as_str)
        && !kind.eq_ignore_ascii_case("bearer")
    {
        return None;
    }
    let expires_at_ms = body
        .get("expires_in")
        .and_then(Value::as_i64)
        .map(|secs| now_ms().saturating_add(secs.max(0).saturating_mul(1000)));
    Some(TokenSet {
        access_token,
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        expires_at_ms,
        scopes: body.get("scope").and_then(Value::as_str).map(|s| {
            s.split(' ')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        }),
        identity: account_identity(&body),
    })
}

/// Whether the token endpoint answered with one of the errors that mean "sign in again".
fn is_grant_refused(resp: &Fetched) -> bool {
    matches!(resp.status, 400 | 401)
        && resp
            .json()
            .and_then(|b| b.get("error").and_then(Value::as_str).map(str::to_owned))
            .is_some_and(|e| {
                matches!(
                    e.as_str(),
                    "invalid_grant" | "invalid_client" | "unauthorized_client"
                )
            })
}

impl McpOAuthBroker {
    pub(crate) fn pending_for(&self, server: &str) -> bool {
        let now = now_ms();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|p| p.server == server && p.expires_at_ms > now)
    }

    /// Drops `server`'s waiting sign-ins started for a URL other than `url` (all of them when `url` is None).
    pub(super) fn drop_pending_not_at(&self, server: &str, url: Option<&str>) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p| p.server != server || url == Some(p.server_url.as_str()));
    }

    fn take_pending(&self, state: &str) -> Option<PendingLogin> {
        let now = now_ms();
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|p| p.expires_at_ms > now);
        let mut found = None;
        // Compare every entry so the match position does not leak through timing.
        for (idx, p) in pending.iter().enumerate() {
            if goat2_host_kit::util::token_eq(&p.state, state) {
                found = Some(idx);
            }
        }
        found.map(|idx| pending.remove(idx))
    }

    fn sign_in_epoch(&self, server: &str) -> u64 {
        self.sign_in_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(server)
            .copied()
            .unwrap_or(0)
    }

    /// Starts a new sign-in epoch for `server` (a login started or a sign-out) and returns it.
    fn bump_sign_in_epoch(&self, server: &str) -> u64 {
        let epoch = {
            let mut epochs = self
                .sign_in_epochs
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let epoch = epochs.entry(server.to_owned()).or_default();
            *epoch = epoch.wrapping_add(1);
            *epoch
        };
        // After the bump: a failure recorded for the older epoch is always removed here.
        self.sign_in_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(server);
        epoch
    }

    fn server_revoke_gen_key(server: &str) -> String {
        format!("\0revoke:{server}")
    }

    fn server_revoke_generation(&self, server: &str) -> u64 {
        self.sign_in_epoch(&Self::server_revoke_gen_key(server))
    }

    fn bump_server_revoke_generation(&self, server: &str) -> u64 {
        self.bump_sign_in_epoch(&Self::server_revoke_gen_key(server))
    }

    async fn register_client(
        &self,
        d: &Discovered,
        redirect_uri: &str,
        scopes: &[String],
    ) -> Result<(String, Option<String>, TokenEndpointAuth), McpOAuthErrorCode> {
        let Some(endpoint) = &d.registration_endpoint else {
            return Err(McpOAuthErrorCode::RegistrationUnavailable);
        };
        let mut body = json!({
            "client_name": "GOAT",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        if !scopes.is_empty() {
            body["scope"] = Value::String(scopes.join(" "));
        }
        let resp = fetch::send_with_limit(
            &self.guard,
            d.policy,
            reqwest::Method::POST,
            endpoint,
            Body::Json(&body),
            None,
            HeaderMap::new(),
            fetch::MAX_DCR_RESPONSE_BYTES,
        )
        .await
        .map_err(|_| McpOAuthErrorCode::Registration)?;
        if matches!(resp.status, 401 | 403) {
            return Err(McpOAuthErrorCode::DcrForbidden);
        }
        let reg = resp
            .ok()
            .then(|| resp.json())
            .flatten()
            .ok_or(McpOAuthErrorCode::Registration)?;
        let client_id = reg
            .get("client_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(McpOAuthErrorCode::Registration)?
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

    /// Starts a sign-in: discovery, client registration, PKCE, and the authorization URL the
    /// person opens. `redirect_uri` is this host's loopback callback.
    pub async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        req.validate()?;
        let server_url = self
            .enabled_http_url(&req.server)
            .ok_or(McpOAuthErrorCode::NotHttpServer)?;
        // A record for another URL is signed out before this sign-in asks for tokens (#5560): revoked while its tokens
        // are the only ones, and never replaced unrevoked.
        self.retire_if_stale(&req.server).await?;
        let active_challenge = self.pending_challenge(&req.server, req.account_id.as_deref());
        let d = discovery::discover_with_hint(
            &self.guard,
            &server_url,
            active_challenge
                .as_ref()
                .and_then(|c| c.resource_metadata.as_deref()),
        )
        .await?;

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
        // P1-6 / P1-11: Read BYO OAuth client ID (and optional client secret) from the sealed
        // keychain-backed connector vault first. Fail closed on decrypt/lock errors (NEVER fall
        // back to plaintext FileSecretStore when sealed vault read errors); only check legacy
        // FileSecretStore when the sealed slot is absent (`Ok(None)`).
        let cid_key = format!("connector-vault-{}-oauth_client_id", req.server);
        let csec_key = format!("connector-vault-{}-oauth_client_secret", req.server);
        let read_vault_str = |key: &str| -> Result<Option<String>, McpOAuthErrorCode> {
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
        };
        let vault_client_id = read_vault_str(&cid_key)?;
        let vault_client_secret = read_vault_str(&csec_key)?;
        if let Some(ref csec) = vault_client_secret {
            self.register_live_secret(&format!("byo:{}:client_secret", req.server), csec);
        }
        let effective_static_client_id = req.client_id.clone().or(vault_client_id);
        let cimd_url = configured_cimd_client_id_url();
        let (client_id, client_secret, auth, client_kind) =
            match (&effective_static_client_id, &previous) {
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
                    let (id, secret, auth) =
                        self.register_client(&d, redirect_uri, &scopes).await?;
                    (id, secret, auth, McpOAuthClientKind::Dynamic)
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

    fn client_auth<'a>(
        client_id: &'a str,
        secret: Option<&'a str>,
        auth: TokenEndpointAuth,
        form: &mut Vec<(&'a str, &'a str)>,
    ) -> Option<(&'a str, &'a str)> {
        match (auth, secret) {
            (TokenEndpointAuth::ClientSecretBasic, Some(secret)) => Some((client_id, secret)),
            (TokenEndpointAuth::ClientSecretPost, Some(secret)) => {
                form.push(("client_id", client_id));
                form.push(("client_secret", secret));
                None
            }
            _ => {
                form.push(("client_id", client_id));
                None
            }
        }
    }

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

    async fn finish_login(
        &self,
        p: PendingLogin,
        cb: McpOAuthCallback,
    ) -> Result<String, McpOAuthErrorCode> {
        if self.enabled_http_url(&p.server).is_none() {
            return Err(McpOAuthErrorCode::InvalidState);
        }
        if cb.error.is_some() {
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
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", p.redirect_uri.as_str()),
            ("code_verifier", p.verifier.as_str()),
            ("resource", p.discovered.resource.as_str()),
        ];
        let basic = Self::client_auth(&p.client_id, p.client_secret.as_deref(), p.auth, &mut form);
        let resp = fetch::send(
            &self.guard,
            p.discovered.policy,
            reqwest::Method::POST,
            &p.discovered.token_endpoint,
            Body::Form(&form),
            basic,
            HeaderMap::new(),
        )
        .await
        .map_err(|_| McpOAuthErrorCode::TokenExchange)?;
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
            let server_lock = self.refresh_lock(&p.server);
            let _server_flight = server_lock.lock().await;
            let acct_lock = (p.storage_key != p.server).then(|| self.refresh_lock(&p.storage_key));
            let _acct_flight = match acct_lock.as_ref() {
                Some(lock) => Some(lock.lock().await),
                None => None,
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
            // The server was removed or its URL changed while the person signed in (#5560): these tokens are for a
            // resource no longer configured, so they are revoked instead of stored.
            if self.enabled_http_url(&p.server).as_deref() != Some(p.server_url.as_str()) {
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
            self.store.save(&record).map_err(map_store_error)?;
            self.clear_challenge(&p.storage_key);
            self.register_live_secret(
                &format!("oauth:{}:access", p.storage_key),
                &record.access_token,
            );
            if let Some(ref rt) = record.refresh_token {
                self.register_live_secret(&format!("oauth:{}:refresh", p.storage_key), rt);
            }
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

    pub(super) fn refresh_lock(&self, server: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        self.refresh_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(server.to_owned())
            .or_default()
            .clone()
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
    ) -> Result<McpOAuthRecord, McpOAuthErrorCode> {
        let url = self
            .enabled_http_url(server)
            .ok_or(McpOAuthErrorCode::NotHttpServer)?;
        let exact = self
            .store
            .load_account(server, account_id)
            .map_err(map_store_error)?
            .filter(|r| r.resource_for(&url));
        let rec = match exact {
            Some(r) => r,
            None if allow_legacy_fallback && account_id.is_some() => self
                .store
                .load(server)
                .map_err(map_store_error)?
                .filter(|r| r.resource_for(&url) && r.account_id.is_none())
                .ok_or(McpOAuthErrorCode::Refresh)?,
            None => return Err(McpOAuthErrorCode::Refresh),
        };
        if rec.needs_sign_in {
            return Err(McpOAuthErrorCode::Refresh);
        }
        Ok(rec)
    }

    fn expiring(rec: &McpOAuthRecord) -> bool {
        rec.expires_at_ms.is_some_and(|at| {
            // Refresh a minute early, or halfway through a shorter lifetime, so a token issued
            // for a minute or less is still used before it is replaced.
            let lifetime = at.saturating_sub(rec.updated_at_ms).max(0);
            at.saturating_sub(REFRESH_SKEW_MS.min(lifetime / 2)) <= now_ms()
        })
    }

    /// The endpoint policy fixed at sign-in for `(server, account_id)`.
    pub(crate) fn endpoint_policy_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Result<EndpointPolicy, McpOAuthErrorCode> {
        Ok(policy_of(&self.usable_record_for_account(
            server,
            account_id,
            allow_legacy_fallback,
        )?))
    }

    /// The endpoint policy fixed at sign-in for `server` (also used for the gateway's upstream).
    #[allow(dead_code)]
    pub(crate) fn endpoint_policy(
        &self,
        server: &str,
    ) -> Result<EndpointPolicy, McpOAuthErrorCode> {
        self.endpoint_policy_for_account(server, None, true)
    }

    /// A current access token for `(server, account_id)`, refreshing first when expiring.
    pub async fn access_token_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Result<String, McpOAuthErrorCode> {
        let mut rec = self.usable_record_for_account(server, account_id, allow_legacy_fallback)?;
        let storage_key = rec.storage_key();
        self.register_live_secret(&format!("oauth:{storage_key}:access"), &rec.access_token);
        if let Some(ref rt) = rec.refresh_token {
            self.register_live_secret(&format!("oauth:{storage_key}:refresh"), rt);
        }
        let unrefreshable_but_valid =
            rec.refresh_token.is_none() && rec.expires_at_ms.is_some_and(|at| at > now_ms());
        if !Self::expiring(&rec) || unrefreshable_but_valid {
            return Ok(std::mem::take(&mut rec.access_token));
        }
        self.refresh_for_account(server, account_id, allow_legacy_fallback, &rec.access_token)
            .await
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
        let lock_key = goat2_contracts::oauth_storage_key(server, account_id);
        let lock = self.refresh_lock(&lock_key);
        let _flight = lock.lock().await;
        let mut rec = self.usable_record_for_account(server, account_id, allow_legacy_fallback)?;
        if rec.access_token != rejected && !Self::expiring(&rec) {
            return Ok(std::mem::take(&mut rec.access_token));
        }
        let Some(refresh_token) = rec.refresh_token.clone() else {
            if rec.access_token != rejected && rec.expires_at_ms.is_some_and(|at| at > now_ms()) {
                return Ok(std::mem::take(&mut rec.access_token));
            }
            self.mark_needs_sign_in(&mut rec);
            return Err(McpOAuthErrorCode::Refresh);
        };
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.as_str()),
            ("resource", rec.resource.as_str()),
        ];
        let basic = Self::client_auth(
            &rec.client_id,
            rec.client_secret.as_deref(),
            rec.token_endpoint_auth,
            &mut form,
        );
        let policy = policy_of(&rec);
        let resp = fetch::send(
            &self.guard,
            policy,
            reqwest::Method::POST,
            &rec.token_endpoint,
            Body::Form(&form),
            basic,
            HeaderMap::new(),
        )
        .await
        .map_err(|_| McpOAuthErrorCode::Refresh)?;
        let Some(tokens) = parse_token_response(&resp) else {
            if is_grant_refused(&resp) {
                rec.spent_refresh = true;
                self.mark_needs_sign_in(&mut rec);
            }
            return Err(McpOAuthErrorCode::Refresh);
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
        self.store.save(&rec).map_err(map_store_error)?;
        self.register_live_secret(&format!("oauth:{lock_key}:access"), &rec.access_token);
        if let Some(ref rt) = rec.refresh_token {
            self.register_live_secret(&format!("oauth:{lock_key}:refresh"), rt);
        }
        if self.retire_stale_locked(&lock_key).await? {
            return Err(McpOAuthErrorCode::Refresh);
        }
        Ok(std::mem::take(&mut rec.access_token))
    }

    /// Refreshes `server`'s token after `rejected` was refused or expired.
    pub async fn refresh(&self, server: &str, rejected: &str) -> Result<String, McpOAuthErrorCode> {
        self.refresh_for_account(server, None, true, rejected).await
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

    pub(crate) async fn mark_rejected_for_account(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        token: &str,
    ) {
        let lock_key = goat2_contracts::oauth_storage_key(server, account_id);
        let lock = self.refresh_lock(&lock_key);
        let _flight = lock.lock().await;
        if let Ok(mut rec) =
            self.usable_record_for_account(server, account_id, allow_legacy_fallback)
            && rec.access_token == token
        {
            self.mark_needs_sign_in(&mut rec);
        }
    }

    /// The server refused `token` even after a refresh: it needs a new sign-in. Nothing changes
    /// when a newer token was stored meanwhile.
    #[allow(dead_code)]
    pub(crate) async fn mark_rejected(&self, server: &str, token: &str) {
        self.mark_rejected_for_account(server, None, true, token)
            .await;
    }

    /// Signs out: deletes the local record and any sign-in still waiting, then revokes at the
    /// server when it offers RFC 7009 (best effort). Holds the server's refresh lock throughout,
    /// so a refresh in flight cannot write the tokens back after the record is gone.
    pub async fn revoke(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        let lock = self.refresh_lock(server);
        let _flight = lock.lock().await;
        let _changed = NoteOnDrop(self);
        let rec = self.store.load(server).map_err(map_store_error)?;
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|p| p.server != server);
            self.bump_sign_in_epoch(server);
            self.bump_server_revoke_generation(server);
        }
        self.drop_server_grants(server);
        self.clear_challenges_for_server(server);
        if let Some(rec) = rec {
            let pending = self.enqueue_pending_revocation(&rec)?;
            self.store.remove(server).map_err(map_store_error)?;
            if let Some(mut pending) = pending {
                self.attempt_pending_revocation(&mut pending).await;
            }
        }
        // P1-5: Strictly propagate index, load, pending-revocation, and removal errors for ALL
        // multi-account records belonging to `server` so uninstall/revoke never silently succeeds
        // while live account tokens remain stored.
        let acct_prefix = format!("{server}#account-");
        let keys = self.store.indexed_servers().map_err(map_store_error)?;
        for key in keys {
            if !key.starts_with(&acct_prefix) {
                continue;
            }
            let acct_lock = self.refresh_lock(&key);
            let _acct_flight = acct_lock.lock().await;
            {
                let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                pending.retain(|p| p.storage_key != key);
                self.bump_sign_in_epoch(&key);
            }
            if let Some(acct_rec) = self.store.load(&key).map_err(map_store_error)? {
                let pending = self.enqueue_pending_revocation(&acct_rec)?;
                self.store.remove(&key).map_err(map_store_error)?;
                if let Some(mut pending) = pending {
                    self.attempt_pending_revocation(&mut pending).await;
                }
            }
        }
        self.clear_live_secrets_for_server_all(server);
        if let Some(svc) = self.connectors_service() {
            svc.mark_oauth_signed_out(server, None)
                .map_err(|_| McpOAuthErrorCode::Store)?;
        }
        Ok(())
    }

    /// Signs out of ONE named account (`Some(id)`) or all accounts (`None`) for `server`.
    pub async fn revoke_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<(), McpOAuthErrorCode> {
        let acct = match account_id {
            None => return self.revoke(server).await,
            Some(raw) => {
                if !goat2_contracts::is_valid_connector_account_id(raw) {
                    return Err(McpOAuthErrorCode::InvalidRequest);
                }
                raw
            }
        };
        let storage_key = goat2_contracts::oauth_storage_key(server, Some(acct));
        let server_lock = self.refresh_lock(server);
        let _server_flight = server_lock.lock().await;
        let acct_lock = (storage_key != server).then(|| self.refresh_lock(&storage_key));
        let _acct_flight = match acct_lock.as_ref() {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let _changed = NoteOnDrop(self);
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|p| p.storage_key != storage_key);
            self.bump_sign_in_epoch(&storage_key);
        }
        if let Some(rec) = self.store.load(&storage_key).map_err(map_store_error)? {
            let pending = self.enqueue_pending_revocation(&rec)?;
            self.store.remove(&storage_key).map_err(map_store_error)?;
            if let Some(mut pending) = pending {
                self.attempt_pending_revocation(&mut pending).await;
            }
        }
        self.clear_live_secrets_for_storage_key(&storage_key);
        self.clear_challenge(&storage_key);
        if let Some(svc) = self.connectors_service() {
            svc.mark_oauth_signed_out(server, Some(acct))
                .map_err(|_| McpOAuthErrorCode::Store)?;
        }
        Ok(())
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

    /// Whether a connector vault slot holds a readable secret. The value never leaves the store.
    pub fn has_sealed_connector_secret(&self, slot_key: &str) -> bool {
        self.store
            .load_sealed_connector_secret(slot_key)
            .is_ok_and(|secret| secret.is_some_and(|value| !value.is_empty()))
    }

    /// Maximum retention for an undeliverable pending RFC 7009 revocation (7 days).
    pub(super) const PENDING_REVOCATION_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

    fn pending_revocation_backoff_ms(attempts: u32) -> i64 {
        let base: i64 = 5_000;
        let shift = attempts.min(8);
        base.saturating_mul(1_i64 << shift).min(15 * 60 * 1_000)
    }

    /// Persists a sealed non-authenticating [`PendingMcpRevocation`] *before* deleting the live
    /// record so upstream revocation survives network loss and host restarts (#5822).
    pub(super) fn enqueue_pending_revocation(
        &self,
        rec: &McpOAuthRecord,
    ) -> Result<Option<PendingMcpRevocation>, McpOAuthErrorCode> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let Some(pending) = PendingMcpRevocation::from_record(rec, id, now_ms()) else {
            return Ok(None);
        };
        self.store
            .save_pending_revocation(&pending)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        Ok(Some(pending))
    }

    /// Durable revocation wrapper for unsaved/superseded records (e.g. a login callback that
    /// outlived a sign-out): persists a pending revocation and immediately attempts it, falling
    /// back to an immediate best-effort upstream attempt if persisting the queue entry fails.
    pub(super) async fn revoke_upstream(&self, rec: &McpOAuthRecord) {
        match self.enqueue_pending_revocation(rec) {
            Ok(Some(mut pending)) => {
                self.attempt_pending_revocation(&mut pending).await;
            }
            Ok(None) => {}
            Err(_) => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                if let Some(mut pending) = PendingMcpRevocation::from_record(rec, id, now_ms()) {
                    self.attempt_pending_revocation(&mut pending).await;
                }
            }
        }
    }

    /// Attempts RFC 7009 revocation for each remaining token in `pending`.
    ///
    /// Returns `true` when `pending` is finished and removed from disk (all tokens accepted by
    /// upstream, permanently rejected, or expired), and `false` when at least one token hit a
    /// transient error and remains persisted with backoff for retry.
    pub(super) async fn attempt_pending_revocation(
        &self,
        pending: &mut PendingMcpRevocation,
    ) -> bool {
        let now = now_ms();
        if now.saturating_sub(pending.created_at_ms) >= Self::PENDING_REVOCATION_MAX_AGE_MS {
            tracing::warn!(
                server = %pending.server,
                attempts = pending.attempts,
                "MCP OAuth pending revocation expired after retention window; dropping"
            );
            let _ = self.store.remove_pending_revocation(&pending.id);
            return true;
        }
        let policy = EndpointPolicy {
            allow_private: pending.allow_private_endpoints,
            allow_loopback: pending.allow_loopback_endpoints,
        };
        let mut any_transient = false;

        if let Some(token) = pending.refresh_token.clone() {
            match self
                .send_single_revocation(pending, policy, &token, "refresh_token")
                .await
            {
                RevokeOutcome::Done => pending.refresh_token = None,
                RevokeOutcome::Transient => any_transient = true,
            }
        }
        if let Some(token) = pending.access_token.clone() {
            match self
                .send_single_revocation(pending, policy, &token, "access_token")
                .await
            {
                RevokeOutcome::Done => pending.access_token = None,
                RevokeOutcome::Transient => any_transient = true,
            }
        }

        if !pending.has_remaining_tokens() {
            let _ = self.store.remove_pending_revocation(&pending.id);
            return true;
        }
        if any_transient {
            pending.attempts = pending.attempts.saturating_add(1);
            pending.next_retry_at_ms =
                now_ms().saturating_add(Self::pending_revocation_backoff_ms(pending.attempts));
            if let Err(err) = self.store.save_pending_revocation(pending) {
                tracing::warn!(
                    server = %pending.server,
                    kind = err.kind(),
                    "failed to update pending MCP OAuth revocation backoff"
                );
            }
            self.revoke_wake.notify_one();
        }
        false
    }

    async fn send_single_revocation(
        &self,
        pending: &PendingMcpRevocation,
        policy: EndpointPolicy,
        token: &str,
        hint: &str,
    ) -> RevokeOutcome {
        let mut form = vec![("token", token), ("token_type_hint", hint)];
        let basic = Self::client_auth(
            &pending.client_id,
            pending.client_secret.as_deref(),
            pending.token_endpoint_auth,
            &mut form,
        );
        match fetch::send(
            &self.guard,
            policy,
            reqwest::Method::POST,
            &pending.revocation_endpoint,
            Body::Form(&form),
            basic,
            HeaderMap::new(),
        )
        .await
        {
            Ok(resp) if resp.ok() => RevokeOutcome::Done,
            Ok(resp) if (400..500).contains(&resp.status) && !matches!(resp.status, 408 | 429) => {
                tracing::warn!(
                    server = %pending.server,
                    status = resp.status,
                    "MCP OAuth revocation permanently rejected by upstream"
                );
                RevokeOutcome::Done
            }
            Ok(resp) => {
                tracing::debug!(
                    server = %pending.server,
                    status = resp.status,
                    "MCP OAuth revocation transient upstream error; will retry"
                );
                RevokeOutcome::Transient
            }
            Err(FetchError::Guard(GuardRefusal::Resolve)) => {
                tracing::debug!(
                    server = %pending.server,
                    "MCP OAuth revocation DNS lookup failed; queued for retry"
                );
                RevokeOutcome::Transient
            }
            Err(FetchError::Guard(_)) => {
                tracing::warn!(
                    server = %pending.server,
                    "MCP OAuth revocation refused by endpoint policy; dropping"
                );
                RevokeOutcome::Done
            }
            Err(FetchError::Network | FetchError::TooLarge) => {
                tracing::debug!(
                    server = %pending.server,
                    "MCP OAuth revocation request failed; queued for retry"
                );
                RevokeOutcome::Transient
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevokeOutcome {
    Done,
    Transient,
}

/// The endpoint policy a record was signed in under.
fn policy_of(rec: &McpOAuthRecord) -> EndpointPolicy {
    EndpointPolicy {
        allow_private: rec.allow_private_endpoints,
        allow_loopback: rec.allow_loopback_endpoints,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc_7636_appendix_b() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    fn id_token_with(claims: Value) -> String {
        use base64::Engine as _;
        let part = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
        format!("e30.{part}.sig")
    }

    #[test]
    fn the_account_name_comes_only_from_what_the_server_said() {
        let named = |body: Value| account_identity(&body);
        assert_eq!(
            named(
                json!({"id_token": id_token_with(json!({"email": "a@example.com", "name": "A"}))})
            )
            .as_deref(),
            Some("a@example.com")
        );
        assert_eq!(
            named(json!({"workspace_name": " Acme "})).as_deref(),
            Some("Acme")
        );
        assert_eq!(
            named(json!({"access_token": "at-secret", "refresh_token": "rt-secret"})),
            None
        );
        for unusable in [
            json!({"id_token": "not-a-token"}),
            json!({"email": ""}),
            json!({"email": 7}),
            json!({"email": "a\nb"}),
            json!({"workspace_name": "x".repeat(ACCOUNT_IDENTITY_MAX_CHARS + 1)}),
        ] {
            assert_eq!(named(unusable), None);
        }
    }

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
}
