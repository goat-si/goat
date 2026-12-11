//! The gateway every engine uses to reach an OAuth-connected MCP server:
//! `/mcp/gateway/<server>` on the host's loopback port.
//!
//! A gateway token is minted per (thread, server) when a session starts and is not an MCP grant:
//! `McpHost::grant` never knows it, so it cannot call GOAT's own tools, and it opens exactly one
//! server. Every call re-checks the thread's scope ([super::McpOAuthScope]) and the server's
//! current URL, so taking a server out of a bot's allowlist or editing its URL stops a running
//! session at its next call; so does turning the server off. Requests carrying an `Origin` are refused (browsers never reach
//! this path; `http_guard` refuses them first). Upstream redirects are never followed and their
//! `Location` is not passed back. The upstream bearer is added here and never returned.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{McpOAuthBroker, random_token};

/// Prefix of every gateway token.
pub const GATEWAY_TOKEN_PREFIX: &str = "g2gw_";
/// JSON-RPC error code the gateway answers with when the server needs a new sign-in.
pub const GATEWAY_SIGN_IN_ERROR: i64 = -32001;
/// Most live gateway tokens; the oldest is dropped past this.
const MAX_GRANTS: usize = 4096;
/// Largest request body passed upstream.
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
/// Request headers passed upstream (everything else, including the gateway bearer and any
/// cookie, stays here).
const FORWARD_REQUEST_HEADERS: [&str; 5] = [
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];
/// Response headers passed back.
const FORWARD_RESPONSE_HEADERS: [&str; 4] = [
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "cache-control",
];

/// What one gateway token opens.
#[derive(Clone)]
pub struct GatewayGrant {
    pub thread_id: String,
    pub server: String,
    /// The server URL when the token was minted; a later URL edit makes the token useless.
    pub upstream_url: String,
    /// The server's other configured headers (never `Authorization`).
    pub headers: BTreeMap<String, String>,
}

impl std::fmt::Debug for GatewayGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayGrant")
            .field("thread_id", &self.thread_id)
            .field("server", &self.server)
            .field("upstream_url", &self.upstream_url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Live gateway tokens, filed by the SHA-256 of the token (the raw token is never kept).
#[derive(Default)]
pub(crate) struct GatewayGrants {
    by_hash: HashMap<[u8; 32], GatewayGrant>,
    by_key: HashMap<(String, String), [u8; 32]>,
    order: VecDeque<[u8; 32]>,
}

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl GatewayGrants {
    fn insert(&mut self, token_hash: [u8; 32], grant: GatewayGrant) {
        let key = (grant.thread_id.clone(), grant.server.clone());
        if let Some(old) = self.by_key.insert(key, token_hash) {
            self.by_hash.remove(&old);
            self.order.retain(|h| h != &old);
        }
        self.by_hash.insert(token_hash, grant);
        self.order.push_back(token_hash);
        while self.order.len() > MAX_GRANTS {
            if let Some(oldest) = self.order.pop_front()
                && let Some(g) = self.by_hash.remove(&oldest)
            {
                self.by_key.remove(&(g.thread_id, g.server));
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&GatewayGrant) -> bool) {
        let gone: Vec<[u8; 32]> = self
            .by_hash
            .iter()
            .filter(|(_, g)| !keep(g))
            .map(|(h, _)| *h)
            .collect();
        for h in gone {
            if let Some(g) = self.by_hash.remove(&h) {
                self.by_key.remove(&(g.thread_id, g.server));
            }
            self.order.retain(|o| o != &h);
        }
    }
}

impl McpOAuthBroker {
    /// Mints the gateway token for (thread, server), replacing that pair's previous one.
    pub fn mint_gateway_token(
        &self,
        thread_id: &str,
        server: &str,
        upstream_url: &str,
        headers: &BTreeMap<String, String>,
    ) -> String {
        let token = format!("{GATEWAY_TOKEN_PREFIX}{}", random_token());
        let headers = headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                token_hash(&token),
                GatewayGrant {
                    thread_id: thread_id.to_owned(),
                    server: server.to_owned(),
                    upstream_url: upstream_url.to_owned(),
                    headers,
                },
            );
        token
    }

    /// Drops every gateway token of a thread (its MCP grants were revoked).
    pub fn revoke_thread(&self, thread_id: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.thread_id != thread_id);
    }

    pub(crate) fn drop_server_grants(&self, server: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.server != server);
    }

    fn gateway_grant(&self, token: &str) -> Option<GatewayGrant> {
        if !token.starts_with(GATEWAY_TOKEN_PREFIX) {
            return None;
        }
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hash
            .get(&token_hash(token))
            .cloned()
    }
}

/// The `/mcp/gateway/{server}` router. The host merges it beside the MCP router, under
/// `http_guard`.
pub fn gateway_router(broker: Arc<McpOAuthBroker>) -> Router {
    Router::new()
        .route("/mcp/gateway/{server}", axum::routing::any(handle_gateway))
        .with_state(broker)
}

fn refusal(status: StatusCode, error: &'static str, message: String) -> Response {
    let mut resp = (
        status,
        axum::Json(json!({"error": error, "message": message})),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn sign_in_message(server: &str) -> String {
    format!(
        "The MCP server '{server}' needs you to sign in again: open GOAT Settings > Skills & MCP and choose Sign in for '{server}'."
    )
}

/// A JSON-RPC error for the request's id when it has one (so the agent reads why), else a 401.
fn sign_in_required(server: &str, body: &[u8]) -> Response {
    let id = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("id").cloned())
        .filter(|id| !id.is_null());
    let message = sign_in_message(server);
    match id {
        Some(id) => (
            StatusCode::OK,
            axum::Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": GATEWAY_SIGN_IN_ERROR, "message": message, "data": {"reason": "mcp_oauth_sign_in_required", "server": server}}
            })),
        )
            .into_response(),
        None => refusal(
            StatusCode::UNAUTHORIZED,
            "mcp_oauth_sign_in_required",
            message,
        ),
    }
}

async fn handle_gateway(
    State(broker): State<Arc<McpOAuthBroker>>,
    Path(server): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if headers.contains_key(header::ORIGIN) {
        return refusal(
            StatusCode::FORBIDDEN,
            "origin_refused",
            "Browsers cannot use the MCP gateway.".into(),
        );
    }
    if !matches!(method, Method::POST | Method::GET | Method::DELETE) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(grant) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| broker.gateway_grant(t))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if grant.server != server {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_wrong_server",
            "This token does not open that server.".into(),
        );
    }
    if !broker.scope_allows(&grant.thread_id, &server) {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_oauth_scope_denied",
            format!("This thread may not use the MCP server '{server}'."),
        );
    }
    let settings = broker.settings.get();
    if matches!(
        settings.mcp_servers.get(&server),
        Some(goat2_contracts::McpServerConfig::Http { enabled: false, .. })
    ) {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_disabled",
            format!("The MCP server '{server}' is turned off in GOAT Settings."),
        );
    }
    if McpOAuthBroker::http_url(&settings, &server).as_deref() != Some(grant.upstream_url.as_str())
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_changed",
            format!(
                "The MCP server '{server}' changed since this session started; start a new turn."
            ),
        );
    }
    let Ok(body) = axum::body::to_bytes(body, MAX_REQUEST_BYTES).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let token = match broker.access_token(&server).await {
        Ok(token) => token,
        Err(_) => return sign_in_required(&server, &body),
    };
    let Ok(policy) = broker.endpoint_policy(&server) else {
        return sign_in_required(&server, &body);
    };
    let up = Upstream {
        broker: &broker,
        grant: &grant,
        policy,
        method: &method,
        incoming: &headers,
        body: &body,
    };
    let first = match up.send(&token).await {
        Ok(resp) => resp,
        Err(resp) => return resp,
    };
    let resp = if first.status() == reqwest::StatusCode::UNAUTHORIZED {
        drop(first);
        let Ok(fresh) = broker.refresh(&server, &token).await else {
            return sign_in_required(&server, &body);
        };
        match up.send(&fresh).await {
            Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
                broker.mark_rejected(&server, &fresh).await;
                return sign_in_required(&server, &body);
            }
            Ok(resp) => resp,
            Err(resp) => return resp,
        }
    } else {
        first
    };
    stream_back(resp)
}

/// One gateway call's upstream request, sent at most twice (before and after a refresh).
struct Upstream<'a> {
    broker: &'a McpOAuthBroker,
    grant: &'a GatewayGrant,
    policy: super::net_guard::EndpointPolicy,
    method: &'a Method,
    incoming: &'a HeaderMap,
    body: &'a Bytes,
}

impl Upstream<'_> {
    /// The server's address is checked against the policy fixed at sign-in on every call and
    /// the request is pinned to the checked address, so a name that later resolves to a
    /// private, loopback or metadata address never receives the bearer.
    async fn send(&self, token: &str) -> Result<reqwest::Response, Response> {
        let server = &self.grant.server;
        let unsafe_upstream = || {
            refusal(
                StatusCode::FORBIDDEN,
                "mcp_gateway_unsafe_upstream",
                format!("The MCP server '{server}' now points to an address GOAT will not call."),
            )
        };
        let checked = self
            .broker
            .guard
            .check(&self.grant.upstream_url, self.policy)
            .await
            .map_err(|_| unsafe_upstream())?;
        let client = self
            .broker
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| unsafe_upstream())?;
        let mut req = client
            .request(self.method.clone(), checked.url.clone())
            .body(self.body.clone());
        for (name, value) in &self.grant.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        for name in FORWARD_REQUEST_HEADERS {
            if let Some(value) = self.incoming.get(name) {
                req = req.header(name, value.clone());
            }
        }
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        req.send().await.map_err(|_| {
            refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_upstream_unreachable",
                format!("The MCP server '{server}' could not be reached."),
            )
        })
    }
}

fn stream_back(resp: reqwest::Response) -> Response {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    // A redirect is never followed or passed on: its Location could point the engine elsewhere.
    let status = if status.is_redirection() {
        StatusCode::BAD_GATEWAY
    } else {
        status
    };
    let mut headers = HeaderMap::new();
    for name in FORWARD_RESPONSE_HEADERS {
        if let Some(value) = resp.headers().get(name) {
            headers.insert(HeaderName::from_static(name), value.clone());
        }
    }
    let stream = futures_util::stream::unfold(Some(resp), |state| async move {
        let mut resp = state?;
        match resp.chunk().await {
            Ok(Some(chunk)) => Some((Ok::<Bytes, std::io::Error>(chunk), Some(resp))),
            Ok(None) => None,
            Err(_) => Some((Err(std::io::Error::other("upstream stream ended")), None)),
        }
    });
    let mut out = Response::new(Body::from_stream(stream));
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out
}
