//! Optional webhook ingress listener bound apart from the host control router (B-02 Stage 1).
//!
//! GOAT2_WEBHOOK_LISTEN_ADDR serves only POST /v1/hooks/{webhook_id}[/{secret}] and GET /healthz,
//! so a machine can publish webhook ingress without /api/*, share links, websocket RPC, or
//! admin routes. Unset means no listener. A bad address is logged without the value and does
//! not stop the host.
//!
//! It lives in this crate (and reaches the host as `goat2_host_core::gateway::isolated_webhook_listener` through
//! the facade's `pub use goat2_host_gateway::gateway::*`) because goat2-host-core only shrinks
//! (`host-core-src-lines` ratchet, PART_HOT W4). It needs no `Host`: the caller passes the shared store and the
//! host's approval values and tracks the returned task.

use std::collections::HashMap;
use std::net::SocketAddr;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::gateway::edge::{edge_ack_for, edge_error_code, edge_response};
use crate::gateway::store::GatewayStore;
use crate::gateway::webhooks::{
    InboundWebhookRequest, MAX_PAYLOAD_BYTES_CAP, WebhookGatewayError, WebhookIngressGateway,
    has_valid_percent_encoding, inbound_request,
};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path as HookId, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, RequestExt, Router};
use goat2_contracts::WebhookIngressDecision;
use serde_json::json;

use crate::secrets::approval_values::ApprovalValues;

/// Exact GET /healthz body. Key order is fixed so callers can match the bytes.
pub const LISTENER_HEALTH_BODY: &str = r#"{"service":"goat2-webhook-listener","ready":true}"#;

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

/// Router for the isolated listener. Takes no Host, so tests can drive it directly.
///
/// /v1/bots/{id}/messages attaches here only when B-08 lands, served with host-terminated TLS.
pub fn isolated_webhook_router(
    gateway: Arc<WebhookIngressGateway>,
    max_body_bytes: usize,
) -> Router {
    let state = ListenerState {
        gateway,
        max_body_bytes,
    };
    Router::new()
        .route("/v1/hooks/{webhook_id}", post(ingress).fallback(not_found))
        .route(
            "/v1/hooks/{webhook_id}/{secret}",
            post(ingress).fallback(not_found),
        )
        .route("/healthz", get(healthz).fallback(not_found))
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .layer(axum::middleware::map_response(no_store))
        .with_state(state)
}

/// Marks a response as not to be kept by any cache. For routers whose URLs or answers can hold a secret.
pub async fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Start the listener when GOAT2_WEBHOOK_LISTEN_ADDR is set and return its task for the host to track. Never
/// returns an error to the host: an unset, invalid or unbindable address only logs (value-free) and returns None.
pub fn spawn_from_env(
    store: Arc<GatewayStore>,
    approval_values: Arc<ApprovalValues>,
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
    spawn_listener(store, approval_values, parsed)
}

fn spawn_listener(
    store: Arc<GatewayStore>,
    approval_values: Arc<ApprovalValues>,
    parsed: WebhookListenAddr,
) -> Option<tokio::task::JoinHandle<()>> {
    let gateway = match WebhookIngressGateway::with_store(Arc::new(system_clock_ms), store) {
        Ok(gateway) => gateway.with_approval_values(approval_values),
        Err(_) => {
            tracing::warn!("isolated webhook listener gateway init failed");
            return None;
        }
    };
    let router = isolated_webhook_router(Arc::new(gateway), MAX_PAYLOAD_BYTES_CAP as usize);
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
            let handle = tokio::spawn(async move {
                if let Err(err) = axum::serve(
                    listener,
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                {
                    tracing::warn!(
                        error_kind = %err.kind(),
                        "isolated webhook listener stopped"
                    );
                }
            });
            Some(handle)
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
            let handle = tokio::spawn(async move {
                if let Err(err) = axum::serve(listener, router.into_make_service()).await {
                    tracing::warn!(
                        error_kind = %err.kind(),
                        "isolated webhook listener stopped"
                    );
                }
            });
            Some(handle)
        }
    }
}

fn system_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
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
    if uri.path().starts_with("/v1/hooks/")
        && (!has_valid_percent_encoding(uri.path())
            || uri.query().is_some_and(|q| !has_valid_percent_encoding(q)))
    {
        return StatusCode::BAD_REQUEST;
    }
    StatusCode::NOT_FOUND
}

async fn ingress(
    State(state): State<ListenerState>,
    HookId(params): HookId<HashMap<String, String>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
) -> Response {
    if !has_valid_percent_encoding(request.uri().path())
        || request
            .uri()
            .query()
            .is_some_and(|q| !has_valid_percent_encoding(q))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let source_ip = peer.map(|Extension(ConnectInfo(addr))| addr.ip().to_string());
    let headers = request.headers().clone();
    let query = request.uri().query().map(str::to_owned);
    // Headers are refused before the body is read; the request is built from them again once it is.
    let build = |body| {
        inbound_request(
            params.get("webhook_id").cloned().unwrap_or_default(),
            params.get("secret").cloned(),
            headers.iter().map(|(n, v)| (n.as_str(), v.to_str().ok())),
            query.as_deref(),
            body,
        )
    };
    if build(Vec::new()).is_none() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if content_length_exceeds(&headers, state.max_body_bytes) {
        return payload_too_large();
    }
    let limit = state.max_body_bytes;
    let body = request.into_limited_body();
    let bytes = match axum::body::to_bytes(body, limit).await {
        Ok(bytes) => bytes,
        Err(_) => return payload_too_large(),
    };
    let Some(mut inbound) = build(bytes.to_vec()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    inbound.source_ip = source_ip;
    let gateway = Arc::clone(&state.gateway);
    let joined = tokio::task::spawn_blocking(move || verify_synced(&gateway, inbound)).await;
    match joined {
        Ok(result) => edge_http(&result),
        Err(_) => edge_http(&Err(WebhookGatewayError::Storage("listener"))),
    }
}

fn verify_synced(
    gateway: &WebhookIngressGateway,
    inbound: InboundWebhookRequest,
) -> Result<WebhookIngressDecision, WebhookGatewayError> {
    gateway.sync_endpoint_from_store(&inbound.webhook_id)?;
    gateway.verify_delivery(&inbound)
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
