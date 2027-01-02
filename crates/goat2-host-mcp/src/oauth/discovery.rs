//! RFC 9728 protected-resource and RFC 8414 / OpenID authorization-server discovery for one MCP
//! server, validated fail-closed: the resource must match the server URL, the issuer must match
//! the metadata, every endpoint passes the SSRF guard, and PKCE S256 must be offered.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use goat2_contracts::McpOAuthErrorCode;
use serde_json::{Value, json};
use url::Url;

use super::fetch::{self, Body, FetchError};
use super::net_guard::{EndpointPolicy, GuardRefusal, IpClass, NetGuard};
use super::server_headers::ServerHeaders;

/// Longest a whole discovery takes: several documents on servers that may each be slow.
pub const DISCOVERY_TIME: Duration = Duration::from_secs(20);
/// Default negative-cache cooldown for unreachable MCP OAuth discovery endpoints.
pub const DEFAULT_DISCOVERY_COOLDOWN: Duration = Duration::from_secs(60);

/// Maximum number of unreachable discovery endpoints tracked concurrently.
pub const MAX_DISCOVERY_COOLDOWN_ENTRIES: usize = 256;

#[derive(Debug, Clone, Copy)]
struct CooldownEntry {
    failed_at: Instant,
    retry_after: Instant,
    error: McpOAuthErrorCode,
}

/// Bounded in-memory negative cache for unreachable MCP OAuth discovery endpoints.
///
/// Prevents offline servers from stalling every turn with repeated DNS/TCP discovery timeouts,
/// while allowing immediate re-probes when cleared on explicit retry or reconnect.
#[derive(Debug)]
pub struct DiscoveryCooldownCache {
    cooldown: Duration,
    max_entries: usize,
    entries: Mutex<HashMap<String, CooldownEntry>>,
}

impl Default for DiscoveryCooldownCache {
    fn default() -> Self {
        Self::new(DEFAULT_DISCOVERY_COOLDOWN, MAX_DISCOVERY_COOLDOWN_ENTRIES)
    }
}

impl DiscoveryCooldownCache {
    pub fn new(cooldown: Duration, max_entries: usize) -> Self {
        Self {
            cooldown,
            max_entries: max_entries.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn key(server_url: &str) -> &str {
        server_url.trim()
    }

    /// Returns the cached error if `server_url` is currently within its unreachable cooldown window.
    pub fn check(&self, server_url: &str) -> Option<McpOAuthErrorCode> {
        self.check_at(server_url, Instant::now())
    }

    /// Deterministic version of [`Self::check`] using caller-supplied `now`.
    pub fn check_at(&self, server_url: &str, now: Instant) -> Option<McpOAuthErrorCode> {
        let key = Self::key(server_url);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = *entries.get(key)?;
        if now < entry.retry_after {
            return Some(entry.error);
        }
        entries.remove(key);
        None
    }

    /// Records `server_url` as unreachable for `self.cooldown`, evicting expired or oldest entries
    /// to stay strictly within `self.max_entries`.
    pub fn record_unreachable(&self, server_url: &str, error: McpOAuthErrorCode) {
        self.record_unreachable_at(server_url, error, Instant::now());
    }

    /// Deterministic version of [`Self::record_unreachable`] using caller-supplied `now`.
    pub fn record_unreachable_at(&self, server_url: &str, error: McpOAuthErrorCode, now: Instant) {
        if self.cooldown.is_zero() {
            return;
        }
        let key = Self::key(server_url);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, entry| now < entry.retry_after);
        if !entries.contains_key(key)
            && entries.len() >= self.max_entries
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.failed_at)
                .map(|(k, _)| k.clone())
        {
            entries.remove(&oldest);
        }
        entries.insert(
            key.to_owned(),
            CooldownEntry {
                failed_at: now,
                retry_after: now + self.cooldown,
                error,
            },
        );
    }

    /// Clears any active cooldown for `server_url` (e.g. on explicit retry, reconnect, or success).
    pub fn clear(&self, server_url: &str) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.remove(Self::key(server_url)).is_some()
    }

    /// Clears every entry in the negative cache.
    pub fn clear_all(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Number of tracked entries currently in the cache.
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether the cache currently holds no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What discovery learned about one server.
#[derive(Debug, Clone)]
pub struct Discovered {
    /// RFC 8707 resource indicator sent with every authorization and token request.
    pub resource: String,
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub revocation_endpoint: Option<String>,
    /// Scopes to request when the person named none.
    pub scopes: Vec<String>,
    pub token_auth_methods: Vec<String>,
    pub iss_parameter_supported: bool,
    /// SEP-991: whether the authorization server advertises `client_id_metadata_document_supported`.
    pub client_id_metadata_document_supported: bool,
    pub policy: EndpointPolicy,
}

impl Discovered {
    /// The token authentication to register with: `none` (a public client) wherever the server allows it or does not
    /// say, else the first method GOAT can use that the server lists.
    pub(super) fn registration_auth_method(&self) -> &'static str {
        let lists = |method: &str| self.token_auth_methods.iter().any(|m| m == method);
        if self.token_auth_methods.is_empty() || lists("none") {
            return "none";
        }
        ["client_secret_post", "client_secret_basic"]
            .into_iter()
            .find(|method| lists(method))
            .unwrap_or("none")
    }
}

fn guard_error(err: FetchError) -> McpOAuthErrorCode {
    match err {
        FetchError::Guard(
            GuardRefusal::Address | GuardRefusal::InsecureScheme | GuardRefusal::Shape,
        )
        | FetchError::ForbiddenHeader => McpOAuthErrorCode::UnsafeEndpoint,
        FetchError::Guard(GuardRefusal::Resolve) | FetchError::Network | FetchError::TooLarge => {
            McpOAuthErrorCode::Discovery
        }
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// RFC 9728 section 3.3: the advertised resource must be the server URL, or the same origin
/// with a path the server URL starts with.
pub fn resource_matches(resource: &str, server_url: &str) -> bool {
    let (Ok(r), Ok(s)) = (Url::parse(resource), Url::parse(server_url)) else {
        return false;
    };
    if r.origin() != s.origin() || r.query().is_some() || r.fragment().is_some() {
        return false;
    }
    let rp = r.path().trim_end_matches('/');
    let sp = s.path().trim_end_matches('/');
    rp == sp || sp.starts_with(&format!("{rp}/")) || rp.is_empty()
}

/// Google states its issuer without a trailing slash in its metadata and its callback.
pub(super) const GOOGLE_ISSUER: &str = "https://accounts.google.com";

/// The issuer identifiers the metadata may state when a resource document declares `declared`:
/// exactly that one (RFC 8414 section 3.3), and for Google the pair its own documents use. Its
/// Workspace resources declare `https://accounts.google.com/`. Both name one origin over https, so no
/// other server can answer for either, and the stated one is bound for the callback check.
fn accepted_issuers(declared: &str) -> Vec<String> {
    let mut accepted = vec![declared.to_owned()];
    if declared.strip_suffix('/') == Some(GOOGLE_ISSUER) {
        accepted.push(GOOGLE_ISSUER.to_owned());
    }
    accepted
}

/// Well-known candidates for `base` with `suffix` inserted between origin and path (RFC 8414
/// section 3.1 / RFC 9728 section 3.1), then at the root.
fn well_known(base: &Url, suffix: &str) -> Vec<String> {
    let origin = base.origin().ascii_serialization();
    let path = base.path().trim_end_matches('/');
    let mut out = Vec::new();
    if !path.is_empty() {
        out.push(format!("{origin}/.well-known/{suffix}{path}"));
    }
    out.push(format!("{origin}/.well-known/{suffix}"));
    out
}

fn is_unreachable_fetch_error(err: FetchError) -> bool {
    matches!(
        err,
        FetchError::Network | FetchError::Guard(GuardRefusal::Resolve)
    )
}

async fn probe_challenge(
    guard: &NetGuard,
    policy: EndpointPolicy,
    server_url: &str,
    configured: &ServerHeaders,
) -> Result<Option<String>, (McpOAuthErrorCode, bool)> {
    let init = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "goat2-oauth-probe", "version": env!("CARGO_PKG_VERSION")}
        }
    });
    let resp = fetch::send(
        guard,
        policy,
        reqwest::Method::POST,
        server_url,
        Body::Json(&init),
        None,
        configured,
    )
    .await
    .map_err(|err| (guard_error(err), is_unreachable_fetch_error(err)))?;
    if resp.status == 401 {
        return Ok(resp.www_authenticate);
    }
    Ok(None)
}

/// The authorization server metadata for `issuer` and the issuer it states. The stated issuer must be exactly one
/// of `accepted` (RFC 8414 section 3.3: identical, so a trailing slash makes another issuer).
async fn authorization_server_metadata_classified(
    guard: &NetGuard,
    policy: EndpointPolicy,
    issuer: &str,
    accepted: &[String],
    configured: &ServerHeaders,
) -> Result<Option<(Value, String)>, (McpOAuthErrorCode, bool)> {
    let parsed = Url::parse(issuer).map_err(|_| (McpOAuthErrorCode::Discovery, false))?;
    let mut candidates = authorization_server_candidates(&parsed);
    candidates.push(format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    ));
    candidates.dedup();
    // A document for another issuer is never used (RFC 8414 section 3.3), but it does not hide
    // this issuer's own document at a later location.
    let mut foreign = false;
    let mut saw_unreachable = false;
    let mut saw_reachable = false;
    for candidate in candidates {
        match fetch::get_json(guard, policy, &candidate, configured).await {
            Ok(Some(meta)) => {
                saw_reachable = true;
                let advertised = meta.get("issuer").and_then(Value::as_str).unwrap_or("");
                let Some(stated) = accepted.iter().find(|a| a.as_str() == advertised).cloned()
                else {
                    foreign = true;
                    continue;
                };
                return Ok(Some((meta, stated)));
            }
            Ok(None) => {
                saw_reachable = true;
                continue;
            }
            Err(err) => {
                let code = guard_error(err);
                if code == McpOAuthErrorCode::UnsafeEndpoint {
                    return Err((code, false));
                }
                if is_unreachable_fetch_error(err) {
                    saw_unreachable = true;
                }
            }
        }
    }
    if foreign {
        return Err((McpOAuthErrorCode::Discovery, false));
    }
    if saw_unreachable && !saw_reachable {
        return Err((McpOAuthErrorCode::Discovery, true));
    }
    Ok(None)
}

/// RFC 8414 section 3.1 and OpenID Discovery locations for `issuer`: the well-known suffix goes
/// between the origin and the issuer's path. Only an issuer without a path uses the root.
fn authorization_server_candidates(issuer: &Url) -> Vec<String> {
    let origin = issuer.origin().ascii_serialization();
    let path = issuer.path().trim_end_matches('/');
    ["oauth-authorization-server", "openid-configuration"]
        .iter()
        .map(|suffix| format!("{origin}/.well-known/{suffix}{path}"))
        .collect()
}

/// Discovers and validates the OAuth configuration of the MCP server at `server_url`.
pub async fn discover(guard: &NetGuard, server_url: &str) -> Result<Discovered, McpOAuthErrorCode> {
    discover_with_hint(guard, server_url, None).await
}

/// Discovers and validates the OAuth configuration of the MCP server at `server_url`, preferring
/// an optional RFC 9728 `resource_metadata` URL learned from a mid-tool challenge when it passes
/// strict challenge URL validation and `NetGuard`.
pub async fn discover_with_hint(
    guard: &NetGuard,
    server_url: &str,
    resource_metadata_hint: Option<&str>,
) -> Result<Discovered, McpOAuthErrorCode> {
    let none = ServerHeaders::default();
    discover_with_hint_classified(guard, server_url, resource_metadata_hint, &none)
        .await
        .map_err(|(code, _)| code)
}

/// Like [`discover_with_hint`], guarded by a bounded [`DiscoveryCooldownCache`] so unreachable
/// endpoints do not stall repeated turns. Passing `bypass_cooldown = true` clears any cached
/// failure first (used on explicit retry or reconnect). configured are the headers of that server.
pub(super) async fn discover_with_hint_cached(
    guard: &NetGuard,
    server_url: &str,
    resource_metadata_hint: Option<&str>,
    cache: &DiscoveryCooldownCache,
    bypass_cooldown: bool,
    configured: &ServerHeaders,
) -> Result<Discovered, McpOAuthErrorCode> {
    if bypass_cooldown {
        cache.clear(server_url);
    } else if let Some(cached_err) = cache.check_at(server_url, Instant::now()) {
        return Err(cached_err);
    }
    match discover_with_hint_classified(guard, server_url, resource_metadata_hint, configured).await
    {
        Ok(discovered) => {
            cache.clear(server_url);
            Ok(discovered)
        }
        Err((code, true)) => {
            // Start the cooldown after the failed network probe finishes so slow timeouts do not
            // exhaust the cooldown window before discovery returns.
            cache.record_unreachable_at(server_url, code, Instant::now());
            Err(code)
        }
        Err((code, false)) => Err(code),
    }
}

/// Deterministic version of [`discover_with_hint_cached`] accepting caller-supplied `now`.
pub async fn discover_with_hint_cached_at(
    guard: &NetGuard,
    server_url: &str,
    resource_metadata_hint: Option<&str>,
    cache: &DiscoveryCooldownCache,
    bypass_cooldown: bool,
    now: Instant,
) -> Result<Discovered, McpOAuthErrorCode> {
    if bypass_cooldown {
        cache.clear(server_url);
    } else if let Some(cached_err) = cache.check_at(server_url, now) {
        return Err(cached_err);
    }
    let none = ServerHeaders::default();
    match discover_with_hint_classified(guard, server_url, resource_metadata_hint, &none).await {
        Ok(discovered) => {
            cache.clear(server_url);
            Ok(discovered)
        }
        Err((code, true)) => {
            cache.record_unreachable_at(server_url, code, now);
            Err(code)
        }
        Err((code, false)) => Err(code),
    }
}

async fn discover_with_hint_classified(
    guard: &NetGuard,
    server_url: &str,
    resource_metadata_hint: Option<&str>,
    configured: &ServerHeaders,
) -> Result<Discovered, (McpOAuthErrorCode, bool)> {
    let found = discover_now(guard, server_url, resource_metadata_hint, configured);
    tokio::time::timeout(DISCOVERY_TIME, found)
        .await
        .unwrap_or(Err((McpOAuthErrorCode::Discovery, true)))
}

async fn discover_now(
    guard: &NetGuard,
    server_url: &str,
    resource_metadata_hint: Option<&str>,
    configured: &ServerHeaders,
) -> Result<Discovered, (McpOAuthErrorCode, bool)> {
    let class = guard
        .server_class(server_url)
        .await
        .map_err(|refusal| match refusal {
            GuardRefusal::Resolve => (McpOAuthErrorCode::Discovery, true),
            GuardRefusal::Address | GuardRefusal::InsecureScheme | GuardRefusal::Shape => {
                (McpOAuthErrorCode::Discovery, false)
            }
        })?;
    if class == IpClass::Forbidden {
        return Err((McpOAuthErrorCode::UnsafeEndpoint, false));
    }
    let policy = EndpointPolicy::for_server_class(class);
    let server = Url::parse(server_url).map_err(|_| (McpOAuthErrorCode::NotHttpServer, false))?;

    let challenge = probe_challenge(guard, policy, server_url, configured).await?;
    let challenge_scopes: Vec<String> = challenge
        .as_deref()
        .and_then(|h| fetch::auth_param(h, "scope"))
        .map(|s| {
            s.split(' ')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut prm_candidates: Vec<(String, bool)> = Vec::new();
    if let Some(hint) = resource_metadata_hint
        && let Ok(valid_hint) = super::challenge::validate_challenge_metadata_url(hint, policy)
    {
        prm_candidates.push((valid_hint, true));
    }
    if let Some(url) = challenge
        .as_deref()
        .and_then(|h| fetch::auth_param(h, "resource_metadata"))
        && !prm_candidates.iter().any(|(existing, _)| existing == &url)
    {
        prm_candidates.push((url, true));
    }
    prm_candidates.extend(
        well_known(&server, "oauth-protected-resource")
            .into_iter()
            .map(|u| (u, false)),
    );

    let mut prm = None;
    let mut saw_prm_unreachable = false;
    let mut saw_prm_reachable = false;
    let mut hinted_prm_unreachable = false;
    for (candidate, is_hinted) in prm_candidates {
        match fetch::get_json(guard, policy, &candidate, configured).await {
            Ok(Some(doc)) => {
                saw_prm_reachable = true;
                prm = Some(doc);
                break;
            }
            Ok(None) => {
                saw_prm_reachable = true;
            }
            Err(err) => {
                let code = guard_error(err);
                if code == McpOAuthErrorCode::UnsafeEndpoint {
                    return Err((code, false));
                }
                if is_unreachable_fetch_error(err) {
                    saw_prm_unreachable = true;
                    if is_hinted {
                        hinted_prm_unreachable = true;
                    }
                } else {
                    saw_prm_reachable = true;
                }
            }
        }
    }
    if prm.is_none() && saw_prm_unreachable && !saw_prm_reachable {
        return Err((McpOAuthErrorCode::Discovery, true));
    }

    // The issuer identifiers the metadata may state, exactly.
    let (resource, issuer, accepted, prm_scopes) = match &prm {
        Some(doc) => {
            let resource = doc
                .get("resource")
                .and_then(Value::as_str)
                .ok_or((McpOAuthErrorCode::Discovery, false))?;
            if !resource_matches(resource, server_url) {
                return Err((McpOAuthErrorCode::Discovery, false));
            }
            let issuer = strings(doc.get("authorization_servers"))
                .into_iter()
                .next()
                .ok_or((McpOAuthErrorCode::Discovery, false))?;
            (
                resource.to_owned(),
                issuer.clone(),
                accepted_issuers(&issuer),
                strings(doc.get("scopes_supported")),
            )
        }
        // Servers from before RFC 9728 put the authorization server at their own origin. No document names its
        // identifier, so both spellings of that origin (both read the same metadata location) are candidates, and
        // the one the metadata states is bound from here on.
        None => {
            let origin = server.origin().ascii_serialization();
            (
                server_url.to_owned(),
                origin.clone(),
                vec![origin.clone(), format!("{origin}/")],
                Vec::new(),
            )
        }
    };

    let (meta, issuer) = match authorization_server_metadata_classified(
        guard, policy, &issuer, &accepted, configured,
    )
    .await?
    {
        Some(found) => found,
        None if prm.is_none() && hinted_prm_unreachable => {
            return Err((McpOAuthErrorCode::Discovery, true));
        }
        None if prm.is_none() => return Err((McpOAuthErrorCode::OauthUnsupported, false)),
        None => return Err((McpOAuthErrorCode::Discovery, false)),
    };

    if !strings(meta.get("code_challenge_methods_supported"))
        .iter()
        .any(|m| m == "S256")
    {
        return Err((McpOAuthErrorCode::PkceUnsupported, false));
    }
    let endpoint = |key: &str| meta.get(key).and_then(Value::as_str).map(str::to_owned);
    let authorization_endpoint =
        endpoint("authorization_endpoint").ok_or((McpOAuthErrorCode::Discovery, false))?;
    let token_endpoint = endpoint("token_endpoint").ok_or((McpOAuthErrorCode::Discovery, false))?;
    let registration_endpoint = endpoint("registration_endpoint");
    let revocation_endpoint = endpoint("revocation_endpoint");
    let mut to_check = vec![authorization_endpoint.clone(), token_endpoint.clone()];
    to_check.extend(registration_endpoint.iter().cloned());
    to_check.extend(revocation_endpoint.iter().cloned());
    for url in &to_check {
        guard
            .check(url, policy)
            .await
            .map_err(|_| (McpOAuthErrorCode::UnsafeEndpoint, false))?;
    }
    let scopes = if !challenge_scopes.is_empty() {
        challenge_scopes
    } else {
        prm_scopes
    };
    Ok(Discovered {
        resource,
        issuer,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint,
        revocation_endpoint,
        scopes,
        token_auth_methods: strings(meta.get("token_endpoint_auth_methods_supported")),
        iss_parameter_supported: meta
            .get("authorization_response_iss_parameter_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        client_id_metadata_document_supported: meta
            .get("client_id_metadata_document_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        policy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_googles_declared_issuer_may_be_stated_without_its_slash() {
        assert_eq!(
            accepted_issuers("https://accounts.google.com/"),
            [
                "https://accounts.google.com/",
                "https://accounts.google.com"
            ]
        );
        for exact in [
            "https://accounts.google.com",
            "https://accounts.google.com//",
            "https://accounts.google.com/tenant/",
            "http://accounts.google.com/",
            "https://accounts.google.com.evil.example/",
            "https://auth.example.com/",
        ] {
            assert_eq!(accepted_issuers(exact), [exact]);
        }
    }

    #[test]
    fn resource_must_be_the_server_or_a_same_origin_prefix() {
        let s = "https://mcp.example.com/v1/mcp";
        assert!(resource_matches("https://mcp.example.com/v1/mcp", s));
        assert!(resource_matches("https://mcp.example.com/v1/mcp/", s));
        assert!(resource_matches("https://mcp.example.com/", s));
        assert!(resource_matches("https://mcp.example.com/v1", s));
        assert!(!resource_matches("https://mcp.example.com/v1/m", s));
        assert!(!resource_matches("https://evil.example.com/v1/mcp", s));
        assert!(!resource_matches("http://mcp.example.com/v1/mcp", s));
        assert!(!resource_matches("https://mcp.example.com:444/v1/mcp", s));
    }

    /// An issuer with a path whose metadata sits only at the OpenID path-appended location,
    /// while the root well-known document belongs to another issuer on the same origin.
    #[tokio::test]
    async fn a_path_issuer_skips_another_issuers_root_metadata() {
        use axum::routing::get;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let issuer = format!("{base}/tenant");
        let root_issuer = base.clone();
        let tenant_issuer = issuer.clone();
        let root_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = root_hits.clone();
        let app = axum::Router::new()
            .route(
                "/.well-known/oauth-authorization-server",
                get(move || {
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let root_issuer = root_issuer.clone();
                    async move { axum::Json(serde_json::json!({ "issuer": root_issuer })) }
                }),
            )
            .route(
                "/tenant/.well-known/openid-configuration",
                get(move || {
                    let tenant_issuer = tenant_issuer.clone();
                    async move { axum::Json(serde_json::json!({ "issuer": tenant_issuer })) }
                }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let policy = EndpointPolicy::for_server_class(IpClass::Loopback);
        let (meta, stated) = authorization_server_metadata_classified(
            &NetGuard::system(),
            policy,
            &issuer,
            std::slice::from_ref(&issuer),
            &ServerHeaders::default(),
        )
        .await
        .expect("the tenant's metadata is found")
        .expect("metadata present");
        assert_eq!(meta["issuer"], serde_json::json!(issuer));
        assert_eq!(stated, issuer);
        assert_eq!(
            root_hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "RFC 8414 section 3.1: a path issuer's metadata is never read from the root"
        );
        server.abort();
    }

    /// A document for another issuer at a queried location is never used: with no matching
    /// document discovery fails instead of reporting the server as OAuth-less.
    #[tokio::test]
    async fn only_a_foreign_issuer_document_fails_discovery() {
        use axum::routing::get;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let issuer = format!("{base}/tenant");
        let app = axum::Router::new().route(
            "/.well-known/oauth-authorization-server/tenant",
            get(|| async { axum::Json(serde_json::json!({ "issuer": "https://other.example" })) }),
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let policy = EndpointPolicy::for_server_class(IpClass::Loopback);
        assert_eq!(
            authorization_server_metadata_classified(
                &NetGuard::system(),
                policy,
                &issuer,
                std::slice::from_ref(&issuer),
                &ServerHeaders::default(),
            )
            .await
            .unwrap_err()
            .0,
            McpOAuthErrorCode::Discovery
        );
        server.abort();
    }

    #[test]
    fn discovery_cooldown_cache_is_bounded_expires_and_clears_on_retry() {
        let cache = DiscoveryCooldownCache::new(Duration::from_secs(30), 2);
        let t0 = Instant::now();
        cache.record_unreachable_at("https://a.example/mcp", McpOAuthErrorCode::Discovery, t0);
        cache.record_unreachable_at(
            "https://b.example/mcp",
            McpOAuthErrorCode::Discovery,
            t0 + Duration::from_secs(1),
        );
        assert_eq!(cache.len(), 2);
        assert_eq!(
            cache.check_at("https://a.example/mcp", t0 + Duration::from_secs(10)),
            Some(McpOAuthErrorCode::Discovery)
        );
        // Bounded capacity evicts the oldest entry (a) when a 3rd entry is inserted.
        cache.record_unreachable_at(
            "https://c.example/mcp",
            McpOAuthErrorCode::Discovery,
            t0 + Duration::from_secs(2),
        );
        assert_eq!(cache.len(), 2);
        assert_eq!(
            cache.check_at("https://a.example/mcp", t0 + Duration::from_secs(10)),
            None
        );
        assert_eq!(
            cache.check_at("https://b.example/mcp", t0 + Duration::from_secs(10)),
            Some(McpOAuthErrorCode::Discovery)
        );
        // Explicit clear (retry/reconnect) removes cooldown immediately.
        assert!(cache.clear("https://b.example/mcp"));
        assert_eq!(
            cache.check_at("https://b.example/mcp", t0 + Duration::from_secs(10)),
            None
        );
        // Entry expires deterministically after cooldown elapses.
        assert_eq!(
            cache.check_at("https://c.example/mcp", t0 + Duration::from_secs(32)),
            None
        );
    }

    #[tokio::test]
    async fn offline_hinted_protected_resource_metadata_triggers_cooldown() {
        use std::sync::Arc;

        use axum::http::StatusCode;
        use axum::routing::{get, post};

        use super::super::net_guard::Resolve;

        struct OfflinePrmResolver;
        #[async_trait::async_trait]
        impl Resolve for OfflinePrmResolver {
            async fn resolve(
                &self,
                host: &str,
                _port: u16,
            ) -> std::io::Result<Vec<std::net::SocketAddr>> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("offline host: {host}"),
                ))
            }
        }

        // Deterministic offline hinted PRM host (DNS resolution fails cleanly with no port-reuse race).
        let offline_prm = "https://offline-prm.example/.well-known/oauth-protected-resource";

        // Reachable loopback MCP server that returns 404 on its own well-known paths while pointing
        // `resource_metadata_hint` to the offline endpoint.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = listener.local_addr().unwrap();
        let server_url = format!("http://{server_addr}/mcp");
        let app = axum::Router::new()
            .route("/mcp", post(|| async { StatusCode::UNAUTHORIZED }))
            .fallback(get(|| async { StatusCode::NOT_FOUND }));
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let guard = NetGuard::new(Arc::new(OfflinePrmResolver));
        let cache = DiscoveryCooldownCache::new(Duration::from_secs(60), 16);
        let t0 = Instant::now();
        let err =
            discover_with_hint_cached_at(&guard, &server_url, Some(offline_prm), &cache, false, t0)
                .await
                .unwrap_err();
        assert_eq!(err, McpOAuthErrorCode::Discovery);
        assert_eq!(
            cache.check_at(&server_url, t0 + Duration::from_secs(5)),
            Some(McpOAuthErrorCode::Discovery),
            "offline hinted PRM endpoint must enter discovery cooldown"
        );
        handle.abort();
    }
}
