//! RFC 9728 protected-resource and RFC 8414 / OpenID authorization-server discovery for one MCP
//! server, validated fail-closed: the resource must match the server URL, the issuer must match
//! the metadata, every endpoint passes the SSRF guard, and PKCE S256 must be offered.

use goat2_contracts::McpOAuthErrorCode;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use url::Url;

use super::fetch::{self, Body, FetchError};
use super::net_guard::{EndpointPolicy, GuardRefusal, IpClass, NetGuard};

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
        ) => McpOAuthErrorCode::UnsafeEndpoint,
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

async fn probe_challenge(
    guard: &NetGuard,
    policy: EndpointPolicy,
    server_url: &str,
) -> Result<Option<String>, McpOAuthErrorCode> {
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
        HeaderMap::new(),
    )
    .await
    .map_err(guard_error)?;
    if resp.status == 401 {
        return Ok(resp.www_authenticate);
    }
    Ok(None)
}

/// The authorization server metadata for `issuer` and the issuer it states. The stated issuer must be exactly one
/// of `accepted` (RFC 8414 section 3.3: identical, so a trailing slash makes another issuer).
async fn authorization_server_metadata(
    guard: &NetGuard,
    policy: EndpointPolicy,
    issuer: &str,
    accepted: &[String],
) -> Result<Option<(Value, String)>, McpOAuthErrorCode> {
    let parsed = Url::parse(issuer).map_err(|_| McpOAuthErrorCode::Discovery)?;
    let mut candidates = authorization_server_candidates(&parsed);
    candidates.push(format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    ));
    candidates.dedup();
    // A document for another issuer is never used (RFC 8414 section 3.3), but it does not hide
    // this issuer's own document at a later location.
    let mut foreign = false;
    for candidate in candidates {
        match fetch::get_json(guard, policy, &candidate).await {
            Ok(Some(meta)) => {
                let advertised = meta.get("issuer").and_then(Value::as_str).unwrap_or("");
                let Some(stated) = accepted.iter().find(|a| a.as_str() == advertised).cloned()
                else {
                    foreign = true;
                    continue;
                };
                return Ok(Some((meta, stated)));
            }
            Ok(None) => continue,
            Err(err) => {
                let code = guard_error(err);
                if code == McpOAuthErrorCode::UnsafeEndpoint {
                    return Err(code);
                }
            }
        }
    }
    if foreign {
        return Err(McpOAuthErrorCode::Discovery);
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
    let class = guard
        .server_class(server_url)
        .await
        .map_err(|_| McpOAuthErrorCode::Discovery)?;
    if class == IpClass::Forbidden {
        return Err(McpOAuthErrorCode::UnsafeEndpoint);
    }
    let policy = EndpointPolicy::for_server_class(class);
    let server = Url::parse(server_url).map_err(|_| McpOAuthErrorCode::NotHttpServer)?;

    let challenge = probe_challenge(guard, policy, server_url).await?;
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
    let mut prm_candidates = Vec::new();
    if let Some(hint) = resource_metadata_hint
        && let Ok(valid_hint) = super::challenge::validate_challenge_metadata_url(hint, policy)
    {
        prm_candidates.push(valid_hint);
    }
    if let Some(url) = challenge
        .as_deref()
        .and_then(|h| fetch::auth_param(h, "resource_metadata"))
        && !prm_candidates.iter().any(|existing| existing == &url)
    {
        prm_candidates.push(url);
    }
    prm_candidates.extend(well_known(&server, "oauth-protected-resource"));

    let mut prm = None;
    for candidate in prm_candidates {
        match fetch::get_json(guard, policy, &candidate).await {
            Ok(Some(doc)) => {
                prm = Some(doc);
                break;
            }
            Ok(None) => {}
            Err(err) => {
                let code = guard_error(err);
                if code == McpOAuthErrorCode::UnsafeEndpoint {
                    return Err(code);
                }
            }
        }
    }

    // The issuer identifiers the metadata may state, exactly.
    let (resource, issuer, accepted, prm_scopes) = match &prm {
        Some(doc) => {
            let resource = doc
                .get("resource")
                .and_then(Value::as_str)
                .ok_or(McpOAuthErrorCode::Discovery)?;
            if !resource_matches(resource, server_url) {
                return Err(McpOAuthErrorCode::Discovery);
            }
            let issuer = strings(doc.get("authorization_servers"))
                .into_iter()
                .next()
                .ok_or(McpOAuthErrorCode::Discovery)?;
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

    let (meta, issuer) =
        match authorization_server_metadata(guard, policy, &issuer, &accepted).await? {
            Some(found) => found,
            None if prm.is_none() => return Err(McpOAuthErrorCode::OauthUnsupported),
            None => return Err(McpOAuthErrorCode::Discovery),
        };

    if !strings(meta.get("code_challenge_methods_supported"))
        .iter()
        .any(|m| m == "S256")
    {
        return Err(McpOAuthErrorCode::PkceUnsupported);
    }
    let endpoint = |key: &str| meta.get(key).and_then(Value::as_str).map(str::to_owned);
    let authorization_endpoint =
        endpoint("authorization_endpoint").ok_or(McpOAuthErrorCode::Discovery)?;
    let token_endpoint = endpoint("token_endpoint").ok_or(McpOAuthErrorCode::Discovery)?;
    let registration_endpoint = endpoint("registration_endpoint");
    let revocation_endpoint = endpoint("revocation_endpoint");
    let mut to_check = vec![authorization_endpoint.clone(), token_endpoint.clone()];
    to_check.extend(registration_endpoint.iter().cloned());
    to_check.extend(revocation_endpoint.iter().cloned());
    for url in &to_check {
        guard
            .check(url, policy)
            .await
            .map_err(|_| McpOAuthErrorCode::UnsafeEndpoint)?;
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
        let (meta, stated) = authorization_server_metadata(
            &NetGuard::system(),
            policy,
            &issuer,
            std::slice::from_ref(&issuer),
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
            authorization_server_metadata(
                &NetGuard::system(),
                policy,
                &issuer,
                std::slice::from_ref(&issuer)
            )
            .await
            .unwrap_err(),
            McpOAuthErrorCode::Discovery
        );
        server.abort();
    }
}
