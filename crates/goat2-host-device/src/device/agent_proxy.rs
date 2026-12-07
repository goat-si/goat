//! Host-internal loopback reverse proxy for the local `agent-device` HTTP daemon.
//!
//! Keeps the real local daemon's port and bearer token strictly inside `goat2-host`.
//! Each authorized project (or host-default scope) receives its own per-scope proxy token;
//! every proxied request checks BOTH the active token registry and live project authorization
//! before rewriting the credential to the upstream daemon token.
//!
//! Every session operation is also checked for project ownership: `device.open` grants the
//! thread's session name to its project and device, an RPC or diagnostics read must name a session
//! granted to the token's own project, and the RPC is pinned to that session's device. The grant
//! ends when the thread's device session closes.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use super::agent::agent_device_session;
use super::{DeviceError, DevicePlatform, DeviceSession, LOCAL_DEVICE_HOST_ID};

#[path = "agent_proxy_scope.rs"]
mod scope;
use scope::{ArtifactGrants, pin_session_request};

const MAX_RPC_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_UPLOAD_PREFLIGHT_BYTES: usize = 256 * 1024;
const UPSTREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// RPC methods the proxy forwards. Lease and install-from-source requests carry no device the
/// proxy can pin (the daemon picks one), so they stay unavailable to project tokens.
const SESSION_COMMAND_METHODS: [&str; 2] = ["agent_device.command", "agent-device.command"];
const NOT_OPEN_FOR_PROJECT: &str = "This agent-device session is not open for this project. Call device.open and pass its --config and --session flags.";
const NOT_THIS_PROJECTS_ARTIFACT: &str =
    "This artifact was not produced by this project's agent-device session.";
const DEVICE_PAUSED_MESSAGE: &str = "device_paused: The person paused this device: stop device actions and wait until they resume it from the Device panel.";

type AuthCheckFn = Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>;

#[derive(Debug, Clone)]
struct UpstreamTarget {
    base_url: String,
    token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProxyTokenScope {
    host_id: String,
    project_id: Option<String>,
}

/// The project and device `device.open` named one agent-device session for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionGrant {
    scope: ProxyTokenScope,
    device_id: String,
    platform: DevicePlatform,
}

struct AgentProxyState {
    upstream: StdRwLock<Option<UpstreamTarget>>,
    proxy_base_url: StdRwLock<Option<String>>,
    tokens: StdRwLock<HashMap<String, ProxyTokenScope>>,
    sessions: StdRwLock<HashMap<String, SessionGrant>>,
    paused_devices: StdRwLock<HashSet<(String, String)>>,
    artifacts: std::sync::Mutex<ArtifactGrants>,
    http: reqwest::Client,
    auth_check: AuthCheckFn,
}

struct RunningProxy {
    base_url: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
    abort_handle: tokio::task::AbortHandle,
}

impl Drop for RunningProxy {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.abort_handle.abort();
    }
}

/// Loopback HTTP proxy sitting between per-project `agent-device` configs and the local daemon.
pub struct AgentDaemonProxy {
    state: Arc<AgentProxyState>,
    server: AsyncMutex<Option<RunningProxy>>,
}

impl AgentDaemonProxy {
    pub fn new<F>(auth_check: F) -> Self
    where
        F: Fn(Option<&str>) -> bool + Send + Sync + 'static,
    {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(UPSTREAM_REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            state: Arc::new(AgentProxyState {
                upstream: StdRwLock::new(None),
                proxy_base_url: StdRwLock::new(None),
                tokens: StdRwLock::new(HashMap::new()),
                sessions: StdRwLock::new(HashMap::new()),
                paused_devices: StdRwLock::new(HashSet::new()),
                artifacts: std::sync::Mutex::new(ArtifactGrants::default()),
                http,
                auth_check: Arc::new(auth_check),
            }),
            server: AsyncMutex::new(None),
        }
    }

    /// Ensure the loopback proxy listener is bound and pointed at the current upstream daemon.
    pub async fn ensure_started(
        &self,
        upstream_base_url: String,
        upstream_token: String,
    ) -> Result<String, DeviceError> {
        {
            let mut guard = self
                .state
                .upstream
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *guard = Some(UpstreamTarget {
                base_url: upstream_base_url.trim_end_matches('/').to_owned(),
                token: upstream_token,
            });
        }

        let mut server = self.server.lock().await;
        if let Some(running) = server.as_ref() {
            return Ok(running.base_url.clone());
        }

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|err| {
                DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    format!("Could not bind loopback agent-device proxy: {err}"),
                )
            })?;
        let addr = listener.local_addr().map_err(|err| {
            DeviceError::host_unavailable(
                LOCAL_DEVICE_HOST_ID,
                format!("Could not inspect agent-device proxy address: {err}"),
            )
        })?;
        let base_url = format!("http://{addr}");
        {
            let mut guard = self
                .state
                .proxy_base_url
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *guard = Some(base_url.clone());
        }

        let app = Router::new()
            .fallback(handle_proxy_request)
            .with_state(self.state.clone());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        let abort_handle = handle.abort_handle();
        *server = Some(RunningProxy {
            base_url: base_url.clone(),
            shutdown_tx: Some(shutdown_tx),
            abort_handle,
        });
        Ok(base_url)
    }

    /// Issue or reuse a per-scope random proxy token for `(host_id, project_id)`.
    pub fn issue_token(&self, host_id: &str, project_id: Option<&str>) -> String {
        let mut guard = self.state.tokens.write().unwrap_or_else(|p| p.into_inner());
        let target_scope = ProxyTokenScope {
            host_id: host_id.to_owned(),
            project_id: project_id.map(str::to_owned),
        };
        if let Some((existing, _)) = guard.iter().find(|(_, scope)| **scope == target_scope) {
            return existing.clone();
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        guard.insert(token.clone(), target_scope);
        token
    }

    /// Grant `session` to `(host_id, project_id)` on `device_id`; a later grant of the same name
    /// (the thread reopened its device) replaces it.
    pub fn grant_session(
        &self,
        session: &str,
        host_id: &str,
        project_id: Option<&str>,
        device_id: &str,
        platform: DevicePlatform,
    ) {
        let grant = SessionGrant {
            scope: ProxyTokenScope {
                host_id: host_id.to_owned(),
                project_id: project_id.map(str::to_owned),
            },
            device_id: device_id.to_owned(),
            platform,
        };
        self.state
            .sessions
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(session.to_owned(), grant);
    }

    /// Pause or resume agent-device RPCs for `(host_id, device_id)` without dropping its session grant.
    pub fn set_device_paused(&self, host_id: &str, device_id: &str, paused: bool) {
        let mut guard = self
            .state
            .paused_devices
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let key = (host_id.to_owned(), device_id.to_owned());
        if paused {
            guard.insert(key);
        } else {
            guard.remove(&key);
        }
    }

    /// Whether agent-device RPCs for `(host_id, device_id)` are currently paused by the operator.
    pub fn is_device_paused(&self, host_id: &str, device_id: &str) -> bool {
        self.state.is_device_paused(host_id, device_id)
    }

    /// End the grants of device sessions present in `previous` and absent from `next`.
    pub fn revoke_dropped_sessions(&self, previous: &[DeviceSession], next: &[DeviceSession]) {
        let mut guard = self
            .state
            .sessions
            .write()
            .unwrap_or_else(|p| p.into_inner());
        for gone in previous.iter().filter(|s| !next.contains(s)) {
            guard.remove(&agent_device_session(
                &gone.thread_id,
                &gone.host_id,
                &gone.device_id,
            ));
        }
    }

    /// Evict every issued proxy token whose scope is no longer authorized.
    pub fn reconcile_tokens<F>(&self, is_allowed: F)
    where
        F: Fn(Option<&str>) -> bool,
    {
        let mut guard = self.state.tokens.write().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, scope| is_allowed(scope.project_id.as_deref()));
        drop(guard);
        self.state
            .sessions
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, grant| is_allowed(grant.scope.project_id.as_deref()));
        self.state
            .artifacts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|scope| is_allowed(scope.project_id.as_deref()));
    }

    /// Revoke every issued proxy token and clear the upstream daemon target.
    pub fn clear_all(&self) {
        self.state
            .tokens
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.state
            .sessions
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        *self
            .state
            .artifacts
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = ArtifactGrants::default();
        *self
            .state
            .upstream
            .write()
            .unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Stop the loopback proxy listener and clear all tokens and upstream state.
    pub async fn shutdown(&self) {
        self.clear_all();
        let mut server = self.server.lock().await;
        if let Some(mut running) = server.take() {
            if let Some(tx) = running.shutdown_tx.take() {
                let _ = tx.send(());
            }
            running.abort_handle.abort();
        }
        *self
            .state
            .proxy_base_url
            .write()
            .unwrap_or_else(|p| p.into_inner()) = None;
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl AgentProxyState {
    fn current_upstream(&self) -> Option<UpstreamTarget> {
        self.upstream
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn current_proxy_base_url(&self) -> Option<String> {
        self.proxy_base_url
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// The scope of `candidate` when it is an issued token whose project is still authorized.
    fn authorize_token(&self, candidate: &str) -> Option<ProxyTokenScope> {
        if candidate.is_empty() {
            return None;
        }
        let scope = {
            let guard = self.tokens.read().unwrap_or_else(|p| p.into_inner());
            let mut matched: Option<ProxyTokenScope> = None;
            for (token, scope) in guard.iter() {
                if ct_eq(token.as_bytes(), candidate.as_bytes()) {
                    matched = Some(scope.clone());
                }
            }
            matched
        }?;
        (self.auth_check)(scope.project_id.as_deref()).then_some(scope)
    }

    /// The grant of `session` when `device.open` named it for exactly `scope`.
    fn owned_session(&self, scope: &ProxyTokenScope, session: &str) -> Option<SessionGrant> {
        self.sessions
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(session)
            .filter(|grant| grant.scope == *scope)
            .cloned()
    }

    fn is_device_paused(&self, host_id: &str, device_id: &str) -> bool {
        self.paused_devices
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&(host_id.to_owned(), device_id.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProxyRouteKind {
    Health,
    Rpc,
    UploadPreflight,
    UploadBody,
    Artifact,
    /// `GET /sessions/<session>/requests/<id>/diagnostics`; the session must be the caller's.
    Diagnostics,
}

fn normalize_proxy_route(raw_path: &str) -> Option<&str> {
    let lower = raw_path.to_ascii_lowercase();
    if raw_path.contains("..")
        || raw_path.contains('\\')
        || raw_path.contains('\0')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return None;
    }
    if raw_path == "/agent-device" {
        return Some("/");
    }
    if let Some(rest) = raw_path.strip_prefix("/agent-device/") {
        return Some(&raw_path[raw_path.len() - rest.len() - 1..]);
    }
    Some(raw_path)
}

fn classify_route(method: &Method, path: &str) -> Option<ProxyRouteKind> {
    if *method == Method::GET && path == "/health" {
        return Some(ProxyRouteKind::Health);
    }
    if *method == Method::POST && path == "/rpc" {
        return Some(ProxyRouteKind::Rpc);
    }
    if *method == Method::POST && path == "/upload/preflight" {
        return Some(ProxyRouteKind::UploadPreflight);
    }
    if *method == Method::POST && (path == "/upload" || path == "/upload/finalize") {
        return Some(ProxyRouteKind::UploadBody);
    }
    if *method == Method::PUT
        && let Some(id) = path.strip_prefix("/upload/direct/")
        && !id.is_empty()
        && !id.contains('/')
    {
        return Some(ProxyRouteKind::UploadBody);
    }
    if *method == Method::GET {
        if path == "/artifacts" || path == "/artifacts/" {
            return Some(ProxyRouteKind::Artifact);
        }
        if let Some(rest) = path.strip_prefix("/artifacts/")
            && !rest.is_empty()
            && !rest.contains('/')
        {
            return Some(ProxyRouteKind::Artifact);
        }
        let segs: Vec<&str> = path.split('/').collect();
        if segs.len() == 6
            && segs[1] == "sessions"
            && !segs[2].is_empty()
            && segs[3] == "requests"
            && !segs[4].is_empty()
            && segs[5] == "diagnostics"
        {
            return Some(ProxyRouteKind::Diagnostics);
        }
    }
    None
}

fn extract_header_tokens(headers: &HeaderMap) -> (Option<&str>, Option<&str>) {
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            let prefix = raw.get(..7)?;
            if prefix.eq_ignore_ascii_case("bearer ") {
                Some(raw[7..].trim())
            } else {
                None
            }
        })
        .filter(|s| !s.is_empty());
    let header_tok = headers
        .get("x-agent-device-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    (bearer, header_tok)
}

fn reconcile_client_token<'a>(
    bearer: Option<&'a str>,
    header_tok: Option<&'a str>,
    body_tok: Option<&'a str>,
) -> Option<&'a str> {
    let mut chosen: Option<&'a str> = None;
    for candidate in [bearer, header_tok, body_tok].into_iter().flatten() {
        if let Some(prev) = chosen {
            if !ct_eq(prev.as_bytes(), candidate.as_bytes()) {
                return None;
            }
        } else {
            chosen = Some(candidate);
        }
    }
    chosen
}

fn unauthorized_response(is_rpc: bool, rpc_id: Value) -> Response {
    let payload = if is_rpc {
        json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": {
                "code": -32001,
                "message": "Agent device access denied or revoked",
                "data": { "code": "UNAUTHORIZED", "message": "Agent device access denied or revoked" }
            }
        })
    } else {
        json!({
            "ok": false,
            "code": "UNAUTHORIZED",
            "error": "Agent device access denied or revoked"
        })
    };
    (StatusCode::UNAUTHORIZED, axum::Json(payload)).into_response()
}

/// A valid token asking for a session, device or method its project was not granted.
fn forbidden_response(is_rpc: bool, rpc_id: Value, message: &str) -> Response {
    let payload = if is_rpc {
        json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": {
                "code": -32001,
                "message": message,
                "data": { "code": "UNAUTHORIZED", "message": message }
            }
        })
    } else {
        json!({ "ok": false, "code": "UNAUTHORIZED", "error": message })
    };
    (StatusCode::FORBIDDEN, axum::Json(payload)).into_response()
}

fn build_upstream_url(base_url: &str, normalized_path: &str, uri: &Uri) -> String {
    match uri.query() {
        Some(q) if !q.is_empty() => format!("{base_url}{normalized_path}?{q}"),
        _ => format!("{base_url}{normalized_path}"),
    }
}

fn copy_safe_request_headers(
    incoming: &HeaderMap,
    upstream_token: &str,
    force_json_content_type: bool,
) -> reqwest::header::HeaderMap {
    let mut out = reqwest::header::HeaderMap::new();
    for (name, value) in incoming {
        let lower = name.as_str().to_ascii_lowercase();
        let allow = matches!(
            lower.as_str(),
            "content-type"
                | "accept"
                | "content-range"
                | "x-artifact-type"
                | "x-artifact-filename"
                | "x-artifact-hash"
                | "x-artifact-hash-algorithm"
                | "x-request-id"
        ) || (lower.starts_with("x-agent-device-")
            && !matches!(
                lower.as_str(),
                "x-agent-device-token" | "x-agent-device-tenant" | "x-agent-device-lease-id"
            ));
        if allow
            && let Ok(hname) = reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes())
            && let Ok(hval) = reqwest::header::HeaderValue::from_bytes(value.as_bytes())
        {
            out.insert(hname, hval);
        }
    }
    if force_json_content_type {
        out.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
    }
    if let Ok(bearer) = reqwest::header::HeaderValue::from_str(&format!("Bearer {upstream_token}"))
    {
        out.insert(reqwest::header::AUTHORIZATION, bearer);
    }
    if let Ok(tok) = reqwest::header::HeaderValue::from_str(upstream_token) {
        out.insert(
            reqwest::header::HeaderName::from_static("x-agent-device-token"),
            tok,
        );
    }
    out
}

fn copy_safe_response_headers(upstream_headers: &reqwest::header::HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in upstream_headers {
        let lower = name.as_str().to_ascii_lowercase();
        let allow = matches!(
            lower.as_str(),
            "content-type"
                | "content-disposition"
                | "content-length"
                | "cache-control"
                | "etag"
                | "range"
                | "x-upload-offset"
                | "x-request-id"
        ) || (lower.starts_with("x-agent-device-") && lower != "x-agent-device-token");
        if allow
            && let Ok(hname) = HeaderName::from_bytes(name.as_str().as_bytes())
            && let Ok(hval) = HeaderValue::from_bytes(value.as_bytes())
        {
            out.insert(hname, hval);
        }
    }
    out
}

async fn handle_proxy_request(
    State(state): State<Arc<AgentProxyState>>,
    req: Request<Body>,
) -> Response {
    let method = req.method().clone();
    let uri = req.uri().clone();
    let Some(normalized) = normalize_proxy_route(uri.path()) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let normalized = normalized.to_owned();
    let Some(kind) = classify_route(&method, &normalized) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };

    let Some(upstream) = state.current_upstream() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({ "ok": false, "error": "Agent device daemon is not running" })),
        )
            .into_response();
    };

    let headers = req.headers().clone();
    let upstream_url = build_upstream_url(&upstream.base_url, &normalized, &uri);

    match kind {
        ProxyRouteKind::Health => {
            let fwd_headers = copy_safe_request_headers(&headers, &upstream.token, false);
            forward_reqwest(state.http.get(&upstream_url).headers(fwd_headers)).await
        }
        ProxyRouteKind::Rpc => {
            let Ok(bytes) = to_bytes(req.into_body(), MAX_RPC_BODY_BYTES).await else {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    axum::Json(json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32600, "message": "Proxy request body is too large" }
                    })),
                )
                    .into_response();
            };
            let Ok(mut payload) = serde_json::from_slice::<Value>(&bytes) else {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": "Parse error" }
                    })),
                )
                    .into_response();
            };
            let rpc_id = payload.get("id").cloned().unwrap_or(Value::Null);
            let (bearer, header_tok) = extract_header_tokens(&headers);
            let body_tok = payload
                .get("params")
                .and_then(|p| p.get("token"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(client_tok) = reconcile_client_token(bearer, header_tok, body_tok) else {
                return unauthorized_response(true, rpc_id);
            };
            let Some(scope) = state.authorize_token(client_tok) else {
                return unauthorized_response(true, rpc_id);
            };
            let method = payload.get("method").and_then(Value::as_str);
            if !method.is_some_and(|m| SESSION_COMMAND_METHODS.contains(&m)) {
                return forbidden_response(
                    true,
                    rpc_id,
                    "This agent-device method is not available through GOAT's device proxy.",
                );
            }
            let Some(params) = payload.get_mut("params").and_then(Value::as_object_mut) else {
                return forbidden_response(true, rpc_id, NOT_OPEN_FOR_PROJECT);
            };
            let session = params
                .get("session")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let Some(grant) = state.owned_session(&scope, &session) else {
                return forbidden_response(true, rpc_id, NOT_OPEN_FOR_PROJECT);
            };
            if state.is_device_paused(&grant.scope.host_id, &grant.device_id) {
                return forbidden_response(true, rpc_id, DEVICE_PAUSED_MESSAGE);
            }
            if let Err(message) = pin_session_request(params, &session, &grant) {
                return forbidden_response(true, rpc_id, message);
            }
            params.insert("token".to_owned(), Value::String(upstream.token.clone()));
            let Ok(rewritten_body) = serde_json::to_vec(&payload) else {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Failed encoding RPC body",
                )
                    .into_response();
            };
            let fwd_headers = copy_safe_request_headers(&headers, &upstream.token, true);
            let sent = state
                .http
                .post(&upstream_url)
                .headers(fwd_headers)
                .body(rewritten_body)
                .send()
                .await;
            let Ok(resp) = sent else {
                return upstream_unreachable();
            };
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let resp_headers = copy_safe_response_headers(resp.headers());
            let body = Body::from_stream(recording_rpc_stream(state.clone(), scope, resp));
            let mut out = (status, body).into_response();
            *out.headers_mut() = resp_headers;
            out
        }
        ProxyRouteKind::UploadPreflight => {
            let (bearer, header_tok) = extract_header_tokens(&headers);
            let Some(client_tok) = reconcile_client_token(bearer, header_tok, None) else {
                return unauthorized_response(false, Value::Null);
            };
            if state.authorize_token(client_tok).is_none() {
                return unauthorized_response(false, Value::Null);
            }
            let client_tok = client_tok.to_owned();
            let Ok(bytes) = to_bytes(req.into_body(), MAX_UPLOAD_PREFLIGHT_BYTES).await else {
                return (StatusCode::PAYLOAD_TOO_LARGE, "Preflight body too large").into_response();
            };
            let fwd_headers = copy_safe_request_headers(&headers, &upstream.token, false);
            let Ok(resp) = state
                .http
                .post(&upstream_url)
                .headers(fwd_headers)
                .body(bytes)
                .send()
                .await
            else {
                return (
                    StatusCode::BAD_GATEWAY,
                    axum::Json(
                        json!({ "ok": false, "error": "Upstream agent-device daemon unreachable" }),
                    ),
                )
                    .into_response();
            };
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut resp_headers = copy_safe_response_headers(resp.headers());
            let Ok(body_bytes) = resp.bytes().await else {
                return (StatusCode::BAD_GATEWAY, "Failed reading upstream response")
                    .into_response();
            };
            let Some(proxy_base) = state.current_proxy_base_url() else {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    axum::Json(
                        json!({ "ok": false, "error": "Agent device proxy is not running" }),
                    ),
                )
                    .into_response();
            };
            let Ok(mut parsed) = serde_json::from_slice::<Value>(&body_bytes) else {
                return (
                    StatusCode::BAD_GATEWAY,
                    axum::Json(
                        json!({ "ok": false, "error": "Invalid upstream preflight response" }),
                    ),
                )
                    .into_response();
            };
            rewrite_preflight_response(&mut parsed, &upstream.base_url, &proxy_base, &client_tok);
            let Ok(encoded) = serde_json::to_vec(&parsed) else {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Failed encoding preflight response",
                )
                    .into_response();
            };
            if !upstream.token.is_empty()
                && String::from_utf8_lossy(&encoded).contains(&upstream.token)
            {
                return (
                    StatusCode::BAD_GATEWAY,
                    axum::Json(
                        json!({ "ok": false, "error": "Upstream preflight response rejected" }),
                    ),
                )
                    .into_response();
            }
            resp_headers.remove(axum::http::header::CONTENT_LENGTH);
            resp_headers
                .entry(axum::http::header::CONTENT_TYPE)
                .or_insert_with(|| HeaderValue::from_static("application/json"));
            let mut out = (status, encoded).into_response();
            *out.headers_mut() = resp_headers;
            out
        }
        ProxyRouteKind::UploadBody | ProxyRouteKind::Artifact | ProxyRouteKind::Diagnostics => {
            let (bearer, header_tok) = extract_header_tokens(&headers);
            let Some(client_tok) = reconcile_client_token(bearer, header_tok, None) else {
                return unauthorized_response(false, Value::Null);
            };
            let Some(scope) = state.authorize_token(client_tok) else {
                return unauthorized_response(false, Value::Null);
            };
            if kind == ProxyRouteKind::Diagnostics {
                let session = normalized.split('/').nth(2).unwrap_or_default();
                if state.owned_session(&scope, session).is_none() {
                    return forbidden_response(false, Value::Null, NOT_OPEN_FOR_PROJECT);
                }
            }
            if kind == ProxyRouteKind::Artifact {
                // The inventory lists every project's artifacts; a download needs an id this project was returned.
                let id = normalized.strip_prefix("/artifacts/").unwrap_or_default();
                let owned = state
                    .artifacts
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .owned_by(id, &scope);
                if !owned {
                    return forbidden_response(false, Value::Null, NOT_THIS_PROJECTS_ARTIFACT);
                }
            }
            let reqwest_method = reqwest::Method::from_bytes(method.as_str().as_bytes())
                .unwrap_or(reqwest::Method::GET);
            let fwd_headers = copy_safe_request_headers(&headers, &upstream.token, false);
            let mut builder = state
                .http
                .request(reqwest_method, &upstream_url)
                .headers(fwd_headers);
            if kind == ProxyRouteKind::UploadBody {
                builder = builder.body(reqwest::Body::wrap_stream(
                    req.into_body().into_data_stream(),
                ));
            }
            forward_reqwest(builder).await
        }
    }
}

fn rewrite_upload_url_value(raw: &str, upstream_base: &str, proxy_base: &str) -> Option<String> {
    if let Some(rest) = raw.strip_prefix(upstream_base)
        && rest.starts_with("/upload/")
    {
        return Some(format!("{proxy_base}{rest}"));
    }
    let parsed = reqwest::Url::parse(raw).ok()?;
    if !parsed.path().starts_with("/upload/") {
        return None;
    }
    let mut rewritten = format!("{proxy_base}{}", parsed.path());
    if let Some(q) = parsed.query() {
        rewritten.push('?');
        rewritten.push_str(q);
    }
    Some(rewritten)
}

/// Rewrite `agent-device@0.21.36` `/upload/preflight` payload:
/// rewrites `upload.url` to `proxy_base` and replaces `upload.headers` with safe `content-type`
/// plus project-scoped client proxy auth headers, never forwarding upstream daemon headers.
fn rewrite_preflight_response(
    value: &mut Value,
    upstream_base: &str,
    proxy_base: &str,
    client_token: &str,
) {
    let Some(root) = value.as_object_mut() else {
        return;
    };
    if let Some(raw_flat) = root
        .get("uploadUrl")
        .and_then(Value::as_str)
        .map(str::to_owned)
        && let Some(rewritten) = rewrite_upload_url_value(&raw_flat, upstream_base, proxy_base)
    {
        root.insert("uploadUrl".to_owned(), Value::String(rewritten));
    }
    let Some(upload) = root.get_mut("upload").and_then(Value::as_object_mut) else {
        return;
    };
    let rewritten_url = upload
        .get("url")
        .and_then(Value::as_str)
        .and_then(|raw| rewrite_upload_url_value(raw, upstream_base, proxy_base));
    if let Some(url) = rewritten_url.as_ref() {
        upload.insert("url".to_owned(), Value::String(url.clone()));
    }
    let mut next_headers = serde_json::Map::new();
    if let Some(existing) = upload.get("headers").and_then(Value::as_object) {
        for (k, v) in existing {
            if k.eq_ignore_ascii_case("content-type")
                && let Some(ct) = v.as_str()
            {
                next_headers.insert("content-type".to_owned(), Value::String(ct.to_owned()));
                break;
            }
        }
    }
    if rewritten_url.is_some() {
        next_headers.insert(
            "authorization".to_owned(),
            Value::String(format!("Bearer {client_token}")),
        );
        next_headers.insert(
            "x-agent-device-token".to_owned(),
            Value::String(client_token.to_owned()),
        );
    }
    upload.insert("headers".to_owned(), Value::Object(next_headers));
}

fn upstream_unreachable() -> Response {
    (
        StatusCode::BAD_GATEWAY,
        axum::Json(json!({
            "ok": false,
            "error": "Upstream agent-device daemon unreachable"
        })),
    )
        .into_response()
}

/// Forward an RPC response (one JSON body, or NDJSON progress records and the final response) line by line, recording
/// the artifacts of each complete line before it reaches the client: the CLI downloads them right after reading it.
fn recording_rpc_stream(
    state: Arc<AgentProxyState>,
    scope: ProxyTokenScope,
    resp: reqwest::Response,
) -> impl futures_util::Stream<Item = Result<axum::body::Bytes, std::io::Error>> {
    use futures_util::StreamExt as _;
    let upstream = resp.bytes_stream().boxed();
    futures_util::stream::unfold(
        (upstream, Vec::<u8>::new(), false),
        move |(mut upstream, mut pending, done)| {
            let (state, scope) = (state.clone(), scope.clone());
            async move {
                if done {
                    return None;
                }
                let record = |lines: &[u8]| {
                    state
                        .artifacts
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .record_lines(&scope, lines);
                };
                loop {
                    match upstream.next().await {
                        Some(Ok(chunk)) => {
                            pending.extend_from_slice(&chunk);
                            if let Some(end) = pending.iter().rposition(|b| *b == b'\n') {
                                let lines: Vec<u8> = pending.drain(..=end).collect();
                                record(&lines);
                                return Some((Ok(lines.into()), (upstream, pending, false)));
                            }
                        }
                        Some(Err(err)) => {
                            return Some((
                                Err(std::io::Error::other(err)),
                                (upstream, pending, true),
                            ));
                        }
                        None if pending.is_empty() => return None,
                        None => {
                            let rest = std::mem::take(&mut pending);
                            record(&rest);
                            return Some((Ok(rest.into()), (upstream, pending, true)));
                        }
                    }
                }
            }
        },
    )
}

async fn forward_reqwest(builder: reqwest::RequestBuilder) -> Response {
    let Ok(resp) = builder.send().await else {
        return upstream_unreachable();
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let headers = copy_safe_response_headers(resp.headers());
    let stream = resp.bytes_stream();
    let mut out = (status, Body::from_stream(stream)).into_response();
    *out.headers_mut() = headers;
    out
}

#[cfg(test)]
#[path = "agent_proxy_tests.rs"]
mod tests;
