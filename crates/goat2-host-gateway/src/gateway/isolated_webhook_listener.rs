//! Optional webhook ingress listener bound apart from the host control router (B-02 Stage 1).
//!
//! GOAT2_WEBHOOK_LISTEN_ADDR serves only /v1/hooks/{webhook_id}[/{secret}] (POST, and GET for a webhook that
//! answers address checks), the webhooks of installed apps ([AppWebhooks]) and GET /healthz, so a machine can publish
//! webhook ingress without /api/*, share links, websocket RPC, or
//! admin routes. Unset means no listener. A bad address is logged without the value and does
//! not stop the host.
//!
//! It lives in this crate (and reaches the host as `goat2_host_core::gateway::isolated_webhook_listener` through
//! the facade's `pub use goat2_host_gateway::gateway::*`) because goat2-host-core only shrinks
//! (`host-core-src-lines` ratchet, PART_HOT W4). It needs no `Host`: the caller passes the shared store and the
//! host's approval values and tracks the returned task.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::gateway::connections::BoundedConnections;
use crate::gateway::edge::{edge_ack_for, edge_error_code, edge_response};
use crate::gateway::store::GatewayStore;
use crate::gateway::webhooks::{
    EarlyRefusal, InboundWebhookRequest, MAX_PAYLOAD_BYTES_CAP, WebhookGatewayError,
    WebhookIngressGateway, WebhookIngressReceipt, has_valid_percent_encoding, inbound_request,
};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path as HookId, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::{IncomingStream, Listener};
use axum::{Json, RequestExt, Router};
use goat2_contracts::WebhookIngressDecision;
use goat2_contracts::public_webhook::PUBLIC_WEBHOOK_RETRY_AFTER_SECS;
use serde_json::json;
use tokio::sync::Semaphore;

use crate::secrets::approval_values::ApprovalValues;

/// Exact GET /healthz body. Key order is fixed so callers can match the bytes.
pub const LISTENER_HEALTH_BODY: &str = r#"{"service":"goat2-webhook-listener","ready":true}"#;

/// Connections at once; the next one waits.
const MAX_CONNECTIONS: usize = 256;
/// A connection carries one request and ends after this long, whatever it does.
const CONNECTION_LIFE: Duration = Duration::from_secs(60);
/// Requests read and verified at once; one past it answers a retryable 503. Bounds the memory their bodies take.
const MAX_IN_FLIGHT: usize = 32;
/// The time a sender has for the body, so a slow one does not keep its place.
const BODY_TIME: Duration = Duration::from_secs(20);

/// Parsed GOAT2_WEBHOOK_LISTEN_ADDR. IP literals only, so parsing never resolves DNS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookListenAddr {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(PathBuf),
}

#[derive(Clone)]
struct ListenerState {
    gateway: Arc<WebhookIngressGateway>,
    max_body_bytes: usize,
    in_flight: Arc<Semaphore>,
}

/// The address a TCP connection comes from.
#[derive(Clone, Copy)]
struct PeerIp(IpAddr);

impl Connected<IncomingStream<'_, BoundedConnections<tokio::net::TcpListener>>> for PeerIp {
    fn connect_info(
        stream: IncomingStream<'_, BoundedConnections<tokio::net::TcpListener>>,
    ) -> Self {
        Self(stream.remote_addr().ip())
    }
}

/// Parse host:port (IP literal) or unix:/absolute/path.
pub fn parse_webhook_listen_addr(raw: &str) -> Result<WebhookListenAddr, &'static str> {
    if let Some(path) = raw.strip_prefix("unix:") {
        return parse_unix_listen_path(path);
    }
    raw.parse::<SocketAddr>()
        .map(WebhookListenAddr::Tcp)
        .map_err(|_| "listen address must be an ip:port or unix:/absolute/path")
}

#[cfg(unix)]
fn parse_unix_listen_path(path: &str) -> Result<WebhookListenAddr, &'static str> {
    let candidate = Path::new(path);
    if path.starts_with('/')
        && !path.starts_with("//")
        && candidate.is_absolute()
        && candidate.file_name().is_some()
    {
        return Ok(WebhookListenAddr::Unix(candidate.to_path_buf()));
    }
    Err("unix listen path must be absolute")
}

#[cfg(not(unix))]
fn parse_unix_listen_path(_path: &str) -> Result<WebhookListenAddr, &'static str> {
    Err("unix listen sockets are not supported on this platform")
}

/// The routes of the webhooks of installed apps, with their state. They come from the caller, because this crate does
/// not know apps.
pub type AppWebhooks = Router;

/// Router for the isolated listener. Takes no Host, so tests can drive it directly.
///
/// /v1/bots/{id}/messages attaches here only when B-08 lands, served with host-terminated TLS.
pub fn isolated_webhook_router(
    gateway: Arc<WebhookIngressGateway>,
    max_body_bytes: usize,
    apps: AppWebhooks,
) -> Router {
    let state = ListenerState {
        gateway,
        max_body_bytes,
        in_flight: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
    };
    router_of(state, apps)
}

fn router_of(state: ListenerState, apps: AppWebhooks) -> Router {
    let max_body_bytes = state.max_body_bytes;
    let hooks = || post(ingress).get(address_check).fallback(not_found);
    let places = Arc::clone(&state.in_flight);
    let apps = apps.layer(axum::middleware::from_fn_with_state(places, in_a_place));
    Router::new()
        .route("/v1/hooks/{webhook_id}", hooks())
        .route("/v1/hooks/{webhook_id}/{secret}", hooks())
        .route("/healthz", get(healthz).fallback(not_found))
        .with_state(state)
        .merge(apps)
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .layer(axum::middleware::map_response(no_store))
        .layer(axum::middleware::map_response(last_of_connection))
}

/// A webhook of an app takes one of the places too, and hears who sent it as on the host's own port.
async fn in_a_place(
    State(places): State<Arc<Semaphore>>,
    mut request: Request,
    next: Next,
) -> Response {
    let Ok(_place) = places.try_acquire_owned() else {
        return busy();
    };
    if let Some(&ConnectInfo(PeerIp(ip))) = request.extensions().get() {
        let from = ConnectInfo(SocketAddr::from((ip, 0)));
        request.extensions_mut().insert(from);
    }
    next.run(request).await
}

/// Marks a response as not to be kept by any cache. For routers whose URLs or answers can hold a secret.
pub async fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// One request per connection, so a connection's limited life never cuts into a later request.
async fn last_of_connection(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

/// Start the listener when GOAT2_WEBHOOK_LISTEN_ADDR is set and return its task for the host to track. Never
/// returns an error to the host: an unset, invalid or unbindable address only logs (value-free) and returns None.
pub fn spawn_from_env(
    store: Arc<GatewayStore>,
    approval_values: Arc<ApprovalValues>,
    apps: AppWebhooks,
) -> Option<tokio::task::JoinHandle<()>> {
    let raw = match std::env::var("GOAT2_WEBHOOK_LISTEN_ADDR") {
        Ok(raw) => raw,
        Err(std::env::VarError::NotPresent) => return None,
        Err(std::env::VarError::NotUnicode(_)) => {
            tracing::warn!(
                "isolated webhook listener address is not unicode; listener not started"
            );
            return None;
        }
    };
    let parsed = match parse_webhook_listen_addr(&raw) {
        Ok(parsed) => parsed,
        Err(_) => {
            tracing::warn!("isolated webhook listener address is invalid; listener not started");
            return None;
        }
    };
    spawn_listener(store, approval_values, apps, parsed)
}

fn spawn_listener(
    store: Arc<GatewayStore>,
    approval_values: Arc<ApprovalValues>,
    apps: AppWebhooks,
    parsed: WebhookListenAddr,
) -> Option<tokio::task::JoinHandle<()>> {
    let gateway = match WebhookIngressGateway::with_store(
        Arc::new(goat2_host_kit::primitives::now_ms),
        store,
    ) {
        Ok(gateway) => gateway.with_approval_values(approval_values),
        Err(_) => {
            tracing::warn!("isolated webhook listener gateway init failed");
            return None;
        }
    };
    let max_body_bytes = MAX_PAYLOAD_BYTES_CAP as usize;
    let router = isolated_webhook_router(Arc::new(gateway), max_body_bytes, apps);
    match parsed {
        WebhookListenAddr::Tcp(addr) => {
            let listener = match bind_tcp(addr) {
                Ok(listener) => listener,
                Err(err) => {
                    tracing::warn!(
                        error_kind = %err.kind(),
                        "isolated webhook listener bind failed"
                    );
                    return None;
                }
            };
            Some(tokio::spawn(serve_tcp(listener, router)))
        }
        #[cfg(unix)]
        WebhookListenAddr::Unix(path) => {
            let listener = match bind_unix_listener(&path) {
                Ok(listener) => listener,
                Err(err) => {
                    tracing::warn!(
                        error_kind = %err.kind(),
                        "isolated webhook listener bind failed"
                    );
                    return None;
                }
            };
            Some(tokio::spawn(async move {
                let service = router.into_make_service();
                stopped(axum::serve(bounded(listener), service).await);
            }))
        }
    }
}

fn bounded<L: Listener>(listener: L) -> BoundedConnections<L> {
    BoundedConnections::new(listener, MAX_CONNECTIONS, CONNECTION_LIFE)
}

async fn serve_tcp(listener: tokio::net::TcpListener, router: Router) {
    let service = router.into_make_service_with_connect_info::<PeerIp>();
    stopped(axum::serve(bounded(listener), service).await);
}

fn stopped(result: std::io::Result<()>) {
    if let Err(err) = result {
        tracing::warn!(error_kind = %err.kind(), "isolated webhook listener stopped");
    }
}

fn bind_tcp(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let listener = std::net::TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(listener)
}

/// Bind a unix socket at path with mode 0o600. A leftover socket file is removed. Anything else
/// already at that path is left in place and the bind fails.
#[cfg(unix)]
fn bind_unix_listener(path: &Path) -> std::io::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            // Remove only a confirmed stale socket (nothing listening: connection refused). A live listener is
            // AddrInUse; any other connect error is returned as is.
            match std::os::unix::net::UnixStream::connect(path) {
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "webhook listen socket is in use",
                    ));
                }
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionRefused => {}
                Err(err) => return Err(err),
            }
            std::fs::remove_file(path)?;
        }
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "webhook listen path exists and is not a socket",
            ));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

async fn healthz() -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        LISTENER_HEALTH_BODY,
    )
        .into_response()
}

async fn not_found(uri: axum::http::Uri) -> StatusCode {
    if uri.path().starts_with("/v1/hooks/") && !readable_address(&uri) {
        return StatusCode::BAD_REQUEST;
    }
    StatusCode::NOT_FOUND
}

type Peer = Option<Extension<ConnectInfo<PeerIp>>>;

/// What a request says before its body is read.
struct Head {
    params: HashMap<String, String>,
    headers: HeaderMap,
    query: Option<String>,
    source_ip: Option<String>,
}

impl Head {
    fn new(params: HashMap<String, String>, peer: Peer, request: &Request) -> Self {
        Self {
            params,
            headers: request.headers().clone(),
            query: request.uri().query().map(str::to_owned),
            source_ip: peer.map(|Extension(ConnectInfo(PeerIp(ip)))| ip.to_string()),
        }
    }

    /// The gateway's request, or None for one that is a 400 (see [inbound_request]).
    fn inbound(&self, body: Vec<u8>) -> Option<InboundWebhookRequest> {
        let headers = &self.headers;
        let mut inbound = inbound_request(
            self.webhook_id().to_owned(),
            self.params.get("secret").cloned(),
            headers.iter().map(|(n, v)| (n.as_str(), v.to_str().ok())),
            self.query.as_deref(),
            body,
        )?;
        inbound.source_ip = self.source_ip.clone();
        Some(inbound)
    }

    fn webhook_id(&self) -> &str {
        self.params.get("webhook_id").map_or("", String::as_str)
    }

    /// Answer a request that can not be verified, and keep it for the webhook's owner.
    async fn refuse(
        &self,
        state: &ListenerState,
        method: &'static str,
        status: StatusCode,
        reason: &'static str,
    ) -> Response {
        let gateway = Arc::clone(&state.gateway);
        let webhook_id = self.webhook_id().to_owned();
        let headers: std::collections::BTreeMap<String, String> = (self.headers.iter())
            .map(|(name, value)| {
                let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
                (name.as_str().to_owned(), value)
            })
            .collect();
        let kept = tokio::task::spawn_blocking(move || {
            gateway.audit_early_refusal(&EarlyRefusal {
                webhook_id: &webhook_id,
                http_status: status.as_u16(),
                method,
                body_bytes: declared_length(&headers),
                headers,
                reason,
            });
        });
        if kept.await.is_err() {
            tracing::warn!("refused webhook request not recorded");
        }
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            return payload_too_large();
        }
        status.into_response()
    }
}

/// The body length a refused request announced; its body was not read.
fn declared_length(headers: &std::collections::BTreeMap<String, String>) -> u64 {
    headers
        .get("content-length")
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}

const MALFORMED: &str = "the request has a malformed address or a repeated or unreadable header";

async fn ingress(
    State(state): State<ListenerState>,
    HookId(params): HookId<HashMap<String, String>>,
    peer: Peer,
    request: Request,
) -> Response {
    // A saturated listener does no work at all for the request, not even to keep it.
    let Ok(_place) = Arc::clone(&state.in_flight).try_acquire_owned() else {
        return busy();
    };
    let readable = readable_address(request.uri());
    let head = Head::new(params, peer, &request);
    // Headers are refused before the body is read; the request is built from them again once it is.
    if !readable || head.inbound(Vec::new()).is_none() {
        return head
            .refuse(&state, "POST", StatusCode::BAD_REQUEST, MALFORMED)
            .await;
    }
    const TOO_LARGE: &str = "the body is larger than this listener takes";
    let limit = state.max_body_bytes;
    if content_length_exceeds(&head.headers, limit) {
        return head
            .refuse(&state, "POST", StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE)
            .await;
    }
    let body = axum::body::to_bytes(request.into_limited_body(), limit);
    let bytes = match tokio::time::timeout(BODY_TIME, body).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => {
            return head
                .refuse(&state, "POST", StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE)
                .await;
        }
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let Some(inbound) = head.inbound(bytes.to_vec()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let gateway = Arc::clone(&state.gateway);
    let joined = tokio::task::spawn_blocking(move || receive_synced(&gateway, &inbound)).await;
    match joined.unwrap_or(Err(WebhookGatewayError::Storage("listener"))) {
        Ok(WebhookIngressReceipt {
            challenge: Some(reply),
            ..
        }) => reply.into_response(),
        result => edge_http(&result.map(|receipt| receipt.decision)),
    }
}

/// GET on a webhook's address: answered only for one that was given a verify token, 404 otherwise.
async fn address_check(
    State(state): State<ListenerState>,
    HookId(params): HookId<HashMap<String, String>>,
    peer: Peer,
    request: Request,
) -> Response {
    let Ok(_place) = Arc::clone(&state.in_flight).try_acquire_owned() else {
        return busy();
    };
    if !readable_address(request.uri()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(inbound) = Head::new(params, peer, &request).inbound(Vec::new()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let gateway = Arc::clone(&state.gateway);
    let joined = tokio::task::spawn_blocking(move || gateway.answer_get_challenge(&inbound)).await;
    match joined.unwrap_or(Err(WebhookGatewayError::Storage("listener"))) {
        Ok(reply) => reply.into_response(),
        Err(WebhookGatewayError::UnknownEndpoint) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => edge_http(&Err(err)),
    }
}

fn readable_address(uri: &axum::http::Uri) -> bool {
    has_valid_percent_encoding(uri.path()) && uri.query().is_none_or(has_valid_percent_encoding)
}

fn busy() -> Response {
    let retry = HeaderValue::from(PUBLIC_WEBHOOK_RETRY_AFTER_SECS);
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, retry)],
        Json(json!({"error": "busy", "retryable": true})),
    )
        .into_response()
}

fn receive_synced(
    gateway: &WebhookIngressGateway,
    inbound: &InboundWebhookRequest,
) -> Result<WebhookIngressReceipt, WebhookGatewayError> {
    gateway.sync_endpoint_from_store(&inbound.webhook_id)?;
    gateway.receive(inbound)
}

fn content_length_exceeds(headers: &HeaderMap, cap: usize) -> bool {
    let Some(value) = headers.get(header::CONTENT_LENGTH) else {
        return false;
    };
    let Ok(text) = value.to_str() else {
        return false;
    };
    let Ok(len) = text.parse::<u64>() else {
        return false;
    };
    len > cap as u64
}

fn payload_too_large() -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        Json(json!({"error": "payload_too_large", "retryable": false})),
    )
        .into_response()
}

fn edge_http(result: &Result<WebhookIngressDecision, WebhookGatewayError>) -> Response {
    let mapped = edge_response(edge_ack_for(result), edge_error_code(result));
    let status = StatusCode::from_u16(mapped.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = (status, Json(mapped.body)).into_response();
    if let Some(secs) = mapped.retry_after_secs
        && let Ok(value) = HeaderValue::try_from(secs.to_string())
    {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

#[cfg(test)]
#[path = "isolated_webhook_listener_tests.rs"]
mod tests;
