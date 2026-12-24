//! Authenticated physical iOS control and viewer proxy.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{
        FromRequestParts, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{
        HeaderMap, Request, StatusCode,
        header::{AUTHORIZATION, CONNECTION, CONTENT_TYPE, ORIGIN, UPGRADE},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use tokio_tungstenite::tungstenite::{Message as UpMessage, client::IntoClientRequest};

use super::stream_end::{StreamEnd, StreamReport, log_stream_end, upstream_error_code};
use super::{
    PhysicalActionRequest, PhysicalInputCommand, PhysicalIosError, PhysicalIosService,
    PhysicalLiveTouchEvent, StopMediaOutcome, validate_udid,
};
use crate::{
    device::proxy::{
        MediaTicketStore, TicketUse, attach_no_store, attach_origin_cors, preflight_response,
    },
    device::{DeviceService, DeviceWaitAuth},
    http_guard::{self, HttpGuard, constant_time_token_eq},
};

static NEXT_INPUT_CONN_ID: AtomicU64 = AtomicU64::new(1);

/// Single-use, UDID-scoped TTL for `/api/device/physical-ios/input-ticket`.
pub const INPUT_TICKET_TTL: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalIosPrincipal {
    Operator,
    Agent { owner: String },
    MediaTicket { owner: String },
}

#[derive(Clone)]
pub struct PhysicalIosProxyState {
    mode: ProxyMode,
    http_guard: HttpGuard,
    tickets: MediaTicketStore,
    input_tickets: MediaTicketStore,
}
#[derive(Clone)]
enum ProxyMode {
    Standalone {
        service: Arc<PhysicalIosService>,
        operator_token: String,
        agent_token: Option<String>,
    },
    DeviceService(Arc<DeviceService>),
}
impl PhysicalIosProxyState {
    pub fn new(
        service: Arc<PhysicalIosService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
        operator_token: String,
        agent_token: Option<String>,
    ) -> Result<Self, &'static str> {
        if operator_token.is_empty()
            || agent_token.as_ref().is_some_and(|token| {
                token.is_empty() || constant_time_token_eq(token, &operator_token)
            })
        {
            return Err("invalid proxy credentials");
        }
        Ok(Self {
            mode: ProxyMode::Standalone {
                service,
                operator_token,
                agent_token,
            },
            http_guard,
            tickets,
            input_tickets: MediaTicketStore::new(INPUT_TICKET_TTL),
        })
    }

    pub fn from_device_service(
        device_service: Arc<DeviceService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
    ) -> Self {
        Self::from_device_service_with_input_tickets(
            device_service,
            http_guard,
            tickets,
            MediaTicketStore::new(INPUT_TICKET_TTL),
        )
    }

    pub fn from_device_service_with_input_tickets(
        device_service: Arc<DeviceService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
        input_tickets: MediaTicketStore,
    ) -> Self {
        Self {
            mode: ProxyMode::DeviceService(device_service),
            http_guard,
            tickets,
            input_tickets,
        }
    }

    /// Returns the dedicated operator-only input WebSocket ticket store.
    pub fn input_tickets(&self) -> &MediaTicketStore {
        &self.input_tickets
    }
}

fn authenticate(
    state: &PhysicalIosProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    require_origin_for_ticket: bool,
    allow_input_ticket: bool,
    expected_scope: Option<&str>,
) -> Result<(PhysicalIosPrincipal, Option<watch::Receiver<bool>>), StatusCode> {
    if headers.contains_key(AUTHORIZATION) {
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        match &state.mode {
            ProxyMode::Standalone {
                operator_token,
                agent_token,
                ..
            } => {
                if !operator_token.is_empty() && constant_time_token_eq(token, operator_token) {
                    return Ok((PhysicalIosPrincipal::Operator, None));
                }
                if agent_token
                    .as_ref()
                    .is_some_and(|t| constant_time_token_eq(token, t))
                {
                    return Ok((
                        PhysicalIosPrincipal::Agent {
                            owner: "agent".into(),
                        },
                        None,
                    ));
                }
            }
            ProxyMode::DeviceService(service) => {
                if !service.ui_token().is_empty()
                    && constant_time_token_eq(token, service.ui_token())
                {
                    return Ok((PhysicalIosPrincipal::Operator, None));
                }
                if let Some(owner) = service.verify_physical_ios_agent_token(token) {
                    return Ok((PhysicalIosPrincipal::Agent { owner }, None));
                }
            }
        }
        return Err(StatusCode::UNAUTHORIZED);
    }
    if allow_input_ticket
        && let Some(input_ticket) = query.and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "inputTicket")
                .map(|(_, v)| v.into_owned())
        })
    {
        let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
        if origin.is_none() || state.http_guard.allowed_origin_header(headers).is_none() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let auth = state
            .input_tickets
            .verify_for_scoped(
                &input_ticket,
                origin,
                true,
                Instant::now(),
                TicketUse::Admit,
                expected_scope,
            )
            .ok_or(StatusCode::UNAUTHORIZED)?;
        return Ok((PhysicalIosPrincipal::Operator, Some(auth.stop_rx)));
    }
    let ticket = query
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "wsTicket")
                .map(|(_, v)| v.into_owned())
        })
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
    // The ticket store permits unbound tickets, so enforce origin presence separately.
    if require_origin_for_ticket && origin.is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let auth = state
        .tickets
        .verify_for(
            &ticket,
            origin,
            require_origin_for_ticket,
            Instant::now(),
            TicketUse::Admit,
        )
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok((
        PhysicalIosPrincipal::MediaTicket { owner: auth.owner },
        Some(auth.stop_rx),
    ))
}

fn error_body(err: &PhysicalIosError) -> Value {
    let mut body = json!({"ok": false, "code": err.code(), "message": err.public_message()});
    // Additive: the sanitized device-side reason of an `upstream_error`.
    if let Some(detail) = err.public_detail() {
        body["detail"] = Value::String(detail);
    }
    if let Some(hint) = crate::device::physical_ios_recovery_hint(err.code()) {
        body["hint"] = Value::String(hint.to_owned());
    }
    // A fixed, allowlisted step for the person (Linux usbmuxd); additive, the code stays
    // `sidecar_unavailable` so older clients keep their generic answer.
    if let Some(recovery) = err.recovery() {
        body["recovery"] = Value::String(recovery.id().to_owned());
        body["hint"] = Value::String(recovery.hint().to_owned());
    }
    if err.retryable() {
        body["retryable"] = Value::Bool(true);
    }
    body
}
fn error_response(guard: &HttpGuard, headers: &HeaderMap, err: PhysicalIosError) -> Response {
    let body = error_body(&err);
    let mut response = (err.http_status(), Json(body)).into_response();
    if err.retryable() {
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("1"),
        );
    }
    attach_no_store(response.headers_mut());
    attach_origin_cors(guard, headers, &mut response);
    response
}
/// The `format` query parameter of `GET .../stream.hevc` (first occurrence), percent-free:
/// valid values are plain ASCII words, anything else fails normalization with 400.
fn stream_format_query(query: Option<&str>) -> Option<&str> {
    query?
        .split('&')
        .filter_map(|pair| pair.split_once('=').or(Some((pair, ""))))
        .find(|(key, _)| *key == "format")
        .map(|(_, value)| value)
}
/// A browser cannot read the HTTP answer that refuses a WebSocket, so a viewer that asks for it
/// (`refusals=frame`) gets the refusal as one text frame on an accepted socket.
fn wants_refusal_frame(query: Option<&str>) -> bool {
    query.is_some_and(|q| q.split('&').any(|pair| pair == "refusals=frame"))
}
/// The stream code of a refused open: a device without live video keeps its own code here, so the
/// viewer can tell it from a device service that is down.
fn stream_refusal_code(err: &PhysicalIosError) -> &'static str {
    match err {
        PhysicalIosError::SidecarUnavailable(reason) if reason == super::HEVC_UNAVAILABLE => {
            "video_stream_unavailable"
        }
        _ => err.code(),
    }
}
async fn send_stream_refusal(mut socket: WebSocket, err: PhysicalIosError) {
    let mut body = error_body(&err);
    body["code"] = Value::String(stream_refusal_code(&err).to_owned());
    let _ = tokio::time::timeout(STREAM_WS_DRAIN_TIMEOUT, async {
        if socket
            .send(Message::Text(body.to_string().into()))
            .await
            .is_ok()
        {
            let _ = socket.send(Message::Close(None)).await;
        }
    })
    .await;
}
fn json_result<T: serde::Serialize>(
    result: Result<T, PhysicalIosError>,
    guard: &HttpGuard,
    headers: &HeaderMap,
) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(e) => error_response(guard, headers, e),
    }
}
fn invalid() -> PhysicalIosError {
    PhysicalIosError::InvalidInput(String::new())
}
fn ws_valid(headers: &HeaderMap) -> bool {
    headers
        .get(UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.eq_ignore_ascii_case("websocket"))
        && headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|s| s.split(','))
            .any(|s| s.trim().eq_ignore_ascii_case("upgrade"))
        && headers
            .get("sec-websocket-key")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| !s.trim().is_empty())
}
async fn decorate(State(guard): State<HttpGuard>, req: Request<Body>, next: Next) -> Response {
    let headers = req.headers().clone();
    let mut response = next.run(req).await;
    attach_no_store(response.headers_mut());
    attach_origin_cors(&guard, &headers, &mut response);
    response
}
pub fn router(state: PhysicalIosProxyState) -> Router {
    let guard = state.http_guard.clone();
    Router::new()
        .route("/api/device/physical-ios/devices", any(dispatch))
        .route("/api/device/physical-ios/agent-token", any(dispatch))
        .route("/api/device/physical-ios/input-ticket", any(dispatch))
        .route("/api/device/physical-ios/{udid}/{action}", any(dispatch))
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            guard.clone(),
            http_guard::middleware,
        ))
        .layer(middleware::from_fn_with_state(guard, decorate))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InputTicketInput {
    udid: String,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AgentTokenInput {
    #[serde(default)]
    project_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockInput {
    ttl_secs: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseInput {
    lease_id: String,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PairWifiInput {
    #[serde(default)]
    wifi_host: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    /// The person allows an address of the tailnet.
    #[serde(default)]
    allow_tailnet: bool,
    /// The person wants a new trust in place of one the phone did not confirm.
    #[serde(default)]
    renew_trust: bool,
}
struct WaitAuthGuard<'a> {
    service: &'a DeviceService,
    udid: String,
}
impl Drop for WaitAuthGuard<'_> {
    fn drop(&mut self) {
        self.service.set_physical_ios_wait_auth(&self.udid, None);
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModeInput {
    allow_control: bool,
}
fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, PhysicalIosError> {
    serde_json::from_slice(body).map_err(|_| invalid())
}

async fn dispatch(State(state): State<PhysicalIosProxyState>, req: Request<Body>) -> Response {
    let (mut parts, body) = req.into_parts();
    let headers = parts.headers.clone();
    let path = parts.uri.path().to_owned();
    let suffix = path.strip_prefix("/api/device/physical-ios/").unwrap_or("");
    let method = parts.method.clone();
    let (id, action) = if suffix == "devices" || suffix == "agent-token" || suffix == "input-ticket"
    {
        ("", suffix)
    } else {
        match suffix.split_once('/') {
            Some(p) => p,
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    };
    let allowed = match action {
        "devices" | "stream.hevc" | "input" | "screenshot" | "apps" | "icons" => "GET, OPTIONS",
        "control-lock" => "POST, DELETE, OPTIONS",
        "observe" | "act" | "wait-stable" | "wait-auth" | "pair-wifi" | "pause" | "resume"
        | "control-mode" | "stop-all-streams" | "agent-token" | "input-ticket" => "POST, OPTIONS",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    if method == axum::http::Method::OPTIONS {
        return preflight_response(&state.http_guard, &headers, allowed);
    }
    if !allowed.split(", ").any(|m| method.as_str() == m) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let is_ws = action == "input" || action == "stream.hevc";
    if is_ws {
        if !ws_valid(&headers) {
            return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"code":"invalid_ws_upgrade","message":"Invalid WebSocket upgrade"}))).into_response();
        }
        if headers.contains_key(ORIGIN)
            && state.http_guard.allowed_origin_header(&headers).is_none()
        {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Forbidden);
        }
    }
    let allow_input_ticket = action == "input";
    let expected_input_scope = if allow_input_ticket {
        validate_udid(id).ok()
    } else {
        None
    };
    let (principal, ticket_stop) = match authenticate(
        &state,
        &headers,
        parts.uri.query(),
        is_ws,
        allow_input_ticket,
        expected_input_scope.as_deref(),
    ) {
        Ok(auth) => auth,
        Err(_) => {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
        }
    };
    let operator_only = action == "resume"
        || action == "control-mode"
        || action == "agent-token"
        || action == "input-ticket";
    let permitted = match &principal {
        PhysicalIosPrincipal::Operator => true,
        PhysicalIosPrincipal::Agent { .. } => !operator_only && action != "stream.hevc",
        PhysicalIosPrincipal::MediaTicket { .. } => matches!(action, "stream.hevc" | "screenshot"),
    };
    if !permitted {
        return error_response(
            &state.http_guard,
            &headers,
            if operator_only {
                PhysicalIosError::OperatorOnly
            } else {
                PhysicalIosError::Forbidden
            },
        );
    }
    if action == "input-ticket" {
        if matches!(&state.mode, ProxyMode::DeviceService(svc) if !svc.is_enabled_and_active()) {
            return error_response(
                &state.http_guard,
                &headers,
                PhysicalIosError::SidecarUnavailable("device support unavailable".into()),
            );
        }
        let Some(allowed_origin) = state
            .http_guard
            .allowed_origin_header(&headers)
            .and_then(|v| v.to_str().ok().map(str::to_owned))
            .and_then(|o| crate::http_guard::parse_canonical_origin(&o).ok())
        else {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Forbidden);
        };
        let bytes = match to_bytes(body, 64 * 1024).await {
            Ok(b) => b,
            Err(_) => return error_response(&state.http_guard, &headers, invalid()),
        };
        if !matches!(
            authenticate(&state, &headers, parts.uri.query(), false, false, None),
            Ok((ref current, _)) if current == &principal
        ) {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
        }
        if matches!(&state.mode, ProxyMode::DeviceService(svc) if !svc.is_enabled_and_active()) {
            return error_response(
                &state.http_guard,
                &headers,
                PhysicalIosError::SidecarUnavailable("device support unavailable".into()),
            );
        }
        let input: InputTicketInput = match parse(&bytes) {
            Ok(v) => v,
            Err(e) => return error_response(&state.http_guard, &headers, e),
        };
        let canonical_udid = match validate_udid(&input.udid) {
            Ok(u) => u,
            Err(e) => return error_response(&state.http_guard, &headers, e),
        };
        return match state.input_tickets.mint_with_options(
            Some(allowed_origin),
            INPUT_TICKET_TTL,
            true,
            Some(canonical_udid),
        ) {
            Ok(minted) => Json(json!({
                "ok": true,
                "ticket": minted.ticket,
                "expiresAtMs": minted.expires_at_ms,
                "expiresInSecs": minted.expires_in_secs,
            }))
            .into_response(),
            Err(status) => (
                status,
                Json(json!({
                    "ok": false,
                    "code": "ticket_failed",
                    "message": "Failed to issue input ticket",
                })),
            )
                .into_response(),
        };
    }
    if action == "agent-token" {
        let ProxyMode::DeviceService(device_service) = &state.mode else {
            return error_response(&state.http_guard, &headers, PhysicalIosError::NotFound);
        };
        if !device_service.is_enabled_and_active() {
            return error_response(
                &state.http_guard,
                &headers,
                PhysicalIosError::SidecarUnavailable("device support unavailable".into()),
            );
        }
        let bytes = match to_bytes(body, 1024 * 1024).await {
            Ok(b) => b,
            Err(_) => return error_response(&state.http_guard, &headers, invalid()),
        };
        if !matches!(authenticate(&state, &headers, parts.uri.query(), false, false, None), Ok((ref current, _)) if current == &principal)
        {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
        }
        if !device_service.is_enabled_and_active() {
            return error_response(
                &state.http_guard,
                &headers,
                PhysicalIosError::SidecarUnavailable("device support unavailable".into()),
            );
        }
        let input: AgentTokenInput = if bytes.is_empty() {
            AgentTokenInput::default()
        } else {
            match parse(&bytes) {
                Ok(v) => v,
                Err(e) => return error_response(&state.http_guard, &headers, e),
            }
        };
        return match device_service.issue_physical_ios_agent_token(input.project_id.as_deref()) {
            Ok(token) => Json(json!({"ok": true, "token": token, "projectId": input.project_id}))
                .into_response(),
            Err(_) => error_response(&state.http_guard, &headers, PhysicalIosError::Forbidden),
        };
    }
    let source = match &principal {
        PhysicalIosPrincipal::Agent { .. } => super::InputSource::Agent,
        PhysicalIosPrincipal::Operator | PhysicalIosPrincipal::MediaTicket { .. } => {
            super::InputSource::Operator
        }
    };
    let owner = match &principal {
        PhysicalIosPrincipal::Operator => "operator",
        PhysicalIosPrincipal::Agent { owner } | PhysicalIosPrincipal::MediaTicket { owner } => {
            owner
        }
    };
    let owner = owner.to_owned();
    let id = if action == "devices" {
        String::new()
    } else {
        match validate_udid(id) {
            Ok(id) => id,
            Err(e) => return error_response(&state.http_guard, &headers, e),
        }
    };
    let mut media_revocations = match &state.mode {
        ProxyMode::DeviceService(device_service) if is_ws => {
            Some(device_service.media_revocation_watch())
        }
        _ => None,
    };
    let service = match &state.mode {
        ProxyMode::Standalone { service, .. } => service.clone(),
        ProxyMode::DeviceService(device_service) => match device_service.resolve_physical_ios() {
            Ok(service) => service,
            Err(e) => return error_response(&state.http_guard, &headers, e),
        },
    };
    if is_ws {
        let mut revocations = service.subscribe_device_revocations(&id);
        let agent_epoch = service.agent_revocation_epoch();
        if matches!(principal, PhysicalIosPrincipal::Agent { .. })
            && !matches!(authenticate(&state, &headers, parts.uri.query(), true, allow_input_ticket, expected_input_scope.as_deref()), Ok((ref current, _)) if current == &principal)
        {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
        }
        if action == "input" {
            let policy = service.device_policy(&id);
            if policy.paused || !policy.allow_control {
                return error_response(
                    &state.http_guard,
                    &headers,
                    if policy.paused {
                        PhysicalIosError::DevicePaused
                    } else {
                        PhysicalIosError::ControlDisabled
                    },
                );
            }
        }
        let mut refusal = None;
        let stream = if action == "stream.hevc" {
            let format =
                match super::normalize_stream_format(stream_format_query(parts.uri.query())) {
                    Ok(format) => format,
                    Err(e) => return error_response(&state.http_guard, &headers, e),
                };
            match service.open_stream_for(&id, Some(format), source).await {
                Ok(v) => Some(v),
                Err(e) => {
                    log_stream_end(
                        &id,
                        StreamReport::refused(stream_refusal_code(&e)),
                        Duration::ZERO,
                    );
                    // Only an authenticated, permitted viewer gets this far.
                    if !matches!(principal, PhysicalIosPrincipal::MediaTicket { .. })
                        || !wants_refusal_frame(parts.uri.query())
                    {
                        return error_response(&state.http_guard, &headers, e);
                    }
                    refusal = Some(e);
                    None
                }
            }
        } else {
            None
        };
        // A person's input socket (operator or input ticket, never the agent's token) makes agent
        // phone mutations on this device yield while the person is active.
        let person = match (&state.mode, &principal) {
            (_, PhysicalIosPrincipal::Agent { .. }) => None,
            (ProxyMode::DeviceService(device_service), _) => Some(device_service.clone()),
            (ProxyMode::Standalone { .. }, _) => None,
        };
        let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await { Ok(v) => v, Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"code":"invalid_ws_upgrade","message":"Invalid WebSocket upgrade"}))).into_response() };
        if revocations.has_changed().unwrap_or(true)
            || media_revocations
                .as_ref()
                .is_some_and(|rx| rx.has_changed().unwrap_or(true))
            || matches!(&state.mode, ProxyMode::DeviceService(svc) if !svc.is_enabled_and_active())
            || ticket_stop.as_ref().is_some_and(|rx| *rx.borrow())
        {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Forbidden);
        }
        return upgrade.on_upgrade(move |socket| async move {
            if let Some(err) = refusal {
                send_stream_refusal(socket, err).await;
            } else if let Some((endpoint, viewer)) = stream {
                let _viewer = viewer;
                let started = Instant::now();
                let report = stream_socket(
                    socket,
                    endpoint,
                    ticket_stop,
                    &mut revocations,
                    &mut media_revocations,
                )
                .await;
                log_stream_end(&id, report, started.elapsed());
            } else {
                let conn_id = NEXT_INPUT_CONN_ID.fetch_add(1, Ordering::Relaxed);
                input_socket(
                    socket,
                    InputSocketContext {
                        service,
                        id,
                        owner,
                        agent_epoch,
                        source,
                        conn_id,
                        person,
                    },
                    ticket_stop,
                    &mut revocations,
                    &mut media_revocations,
                )
                .await;
            }
        });
    }
    if !matches!(authenticate(&state, &headers, parts.uri.query(), false, false, None), Ok((ref current, _)) if current == &principal)
    {
        return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
    }
    if matches!(&state.mode, ProxyMode::DeviceService(svc) if !svc.is_enabled_and_active()) {
        return error_response(
            &state.http_guard,
            &headers,
            PhysicalIosError::SidecarUnavailable("device support unavailable".into()),
        );
    }
    if action == "devices" {
        let result = service.list_devices().await.map(|devices| {
            if let ProxyMode::DeviceService(device_service) = &state.mode {
                device_service.record_physical_ios_devices(&service, &devices);
            }
            json!({"ok":true,"devices":devices})
        });
        return json_result(result, &state.http_guard, &headers);
    }
    if action == "screenshot" {
        let shot = match source {
            super::InputSource::Operator => {
                service.operator_screenshot(&id).await.map(|(png, _)| png)
            }
            super::InputSource::Agent => service.screenshot_png(&id).await,
        };
        return match shot {
            Ok(png) => ([(CONTENT_TYPE, "image/png")], png).into_response(),
            Err(e) => error_response(&state.http_guard, &headers, e),
        };
    }
    let bytes = match to_bytes(body, 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return error_response(&state.http_guard, &headers, invalid()),
    };
    let agent_epoch = service.agent_revocation_epoch();
    if !matches!(authenticate(&state, &headers, parts.uri.query(), false, false, None), Ok((ref current, _)) if current == &principal)
    {
        return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
    }
    if matches!(&state.mode, ProxyMode::DeviceService(svc) if !svc.is_enabled_and_active()) {
        return error_response(
            &state.http_guard,
            &headers,
            PhysicalIosError::SidecarUnavailable("device support unavailable".into()),
        );
    }
    let result: Result<Value, PhysicalIosError> = match action {
        "observe" => match parse(&bytes) {
            Ok(v) if source == super::InputSource::Agent => {
                service.observe_for_agent(&id, v).await.map(|x| json!(x))
            }
            Ok(v) => service.observe(&id, v).await.map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "act" => match parse(&bytes) {
            Ok(v) if source == super::InputSource::Operator => {
                service.operator_action(&id, v).await.map(|x| json!(x))
            }
            Ok(v) => service
                .execute_action_with_agent_epoch(&id, &owner, v, agent_epoch)
                .await
                .map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "wait-stable" => match parse(&bytes) {
            Ok(v) => service.wait_stable(&id, v).await.map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "wait-auth" => match parse(&bytes) {
            Ok(v) => {
                let raw_meta = serde_json::from_slice::<Value>(&bytes).ok();
                let reason = raw_meta
                    .as_ref()
                    .and_then(|val| val.get("reason"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Authentication required on device")
                    .to_owned();
                let thread_id = raw_meta
                    .as_ref()
                    .and_then(|val| val.get("threadId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let _wait_auth_guard = match &state.mode {
                    ProxyMode::DeviceService(svc) => {
                        svc.set_physical_ios_wait_auth(
                            &id,
                            Some(DeviceWaitAuth::new(reason, thread_id)),
                        );
                        Some(WaitAuthGuard {
                            service: svc.as_ref(),
                            udid: id.clone(),
                        })
                    }
                    ProxyMode::Standalone { .. } => None,
                };
                service.wait_auth(&id, v).await.map(|x| json!(x))
            }
            Err(e) => Err(e),
        },
        "apps" => service
            .list_apps(&id)
            .await
            .map(|x| json!({"ok":true,"apps":x})),
        "icons" => service
            .springboard_icons(&id)
            .await
            .map(|x| json!({"ok":true,"icons":x})),
        "control-lock" if method == axum::http::Method::POST => parse::<LockInput>(&bytes)
            .and_then(|v| {
                service.acquire_control_lock_with_agent_epoch(&id, &owner, v.ttl_secs, agent_epoch)
            })
            .map(|x| json!({"ok":true,"lease":x})),
        "control-lock" => parse::<ReleaseInput>(&bytes)
            .and_then(|v| service.release_control_lock(&id, &owner, &v.lease_id))
            .map(|_| json!({"ok":true})),
        "pair-wifi" => {
            let input: PairWifiInput = if bytes.is_empty() {
                PairWifiInput::default()
            } else {
                match parse(&bytes) {
                    Ok(v) => v,
                    Err(e) => return error_response(&state.http_guard, &headers, e),
                }
            };
            if input.enabled == Some(false) {
                // A person can always take the address back, on a paused phone too.
                let forgotten = match source {
                    super::InputSource::Operator => service.forget_tailnet_host(&id).await,
                    super::InputSource::Agent => Ok(()),
                };
                match forgotten {
                    Ok(()) if service.device_policy(&id).paused => {
                        Err(PhysicalIosError::DevicePaused)
                    }
                    done => done.map(|()| {
                        json!({"udid": id, "paired": false, "address": null, "enabled": false})
                    }),
                }
            } else if source != super::InputSource::Operator
                && (input.allow_tailnet
                    || input.renew_trust
                    || service.backend.pair_wifi_requests_usb_trust())
            {
                Err(PhysicalIosError::OperatorOnly)
            } else {
                let request = super::PairWifiRequest {
                    wifi_host: input.wifi_host,
                    allow_tailnet: input.allow_tailnet,
                    renew_trust: input.renew_trust,
                };
                service.pair_wifi_as_asked(&id, &request).await.map(
                    |x| json!({"udid":x.udid,"paired":x.paired,"address":x.address,"enabled":true}),
                )
            }
        }
        "pause" => {
            let res = service.pause(&id).await;
            if res.is_ok()
                && let ProxyMode::DeviceService(svc) = &state.mode
            {
                svc.update_physical_ios_policy(&id, Some(true), None);
            }
            res.map(|x| json!({"ok":true,"outcome":match x { StopMediaOutcome::Stopped => "stopped", StopMediaOutcome::TimedOut => "timed_out", StopMediaOutcome::Failed(_) => "failed" }}))
        }
        "resume" => {
            let res = service.resume(&id).await;
            if res.is_ok()
                && let ProxyMode::DeviceService(svc) = &state.mode
            {
                svc.resume_phone_device(&id).await;
                svc.update_physical_ios_policy(&id, Some(false), None);
            }
            res.map(|_| json!({"ok":true}))
        }
        "control-mode" => match parse::<ModeInput>(&bytes) {
            Ok(v) => {
                // Through the device service a person's Disable is also saved (it survives restart and
                // replug, plan 2026-12-09 S12); a standalone proxy only changes the running policy.
                let res = match &state.mode {
                    ProxyMode::DeviceService(svc) => {
                        svc.set_physical_ios_control(&service, &id, v.allow_control)
                            .await
                    }
                    _ => service.set_control_mode(&id, v.allow_control).await,
                };
                if res.is_ok()
                    && let ProxyMode::DeviceService(svc) = &state.mode
                {
                    svc.update_physical_ios_policy(&id, None, Some(v.allow_control));
                }
                res.map(|_| json!({"ok":true,"allowControl":v.allow_control}))
            }
            Err(e) => Err(e),
        },
        "stop-all-streams" => service
            .stop_all_streams(&id)
            .await
            .map(|_| json!({"ok":true})),
        _ => Err(PhysicalIosError::NotFound),
    };
    // Pause, resume and control-mode flip the policy before they can fail part-way (revocation,
    // HID release), so publish the authoritative policy to /api/device/state and SSE either way.
    if matches!(action, "pause" | "resume" | "control-mode")
        && let ProxyMode::DeviceService(device_service) = &state.mode
    {
        device_service.sync_physical_ios_policy(&service, &id);
    }
    json_result(result, &state.http_guard, &headers)
}

async fn ticket_revoked(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(rx) => {
            if !*rx.borrow() {
                let _ = rx.changed().await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}
async fn media_revoked(rx: &mut Option<watch::Receiver<u64>>) {
    match rx {
        Some(rx) => {
            let _ = rx.changed().await;
        }
        None => std::future::pending::<()>().await,
    }
}
const STREAM_WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const STREAM_WS_PONG_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_WS_UPSTREAM_PONG_TIMEOUT: Duration = Duration::from_secs(2);
const STREAM_WS_KEYFRAME_STALL_TIMEOUT: Duration = Duration::from_secs(3);
const STREAM_WS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const STREAM_WS_MAX_QUEUED_FRAMES: usize = 24;
const STREAM_WS_MAX_CONTROL_FRAMES: usize = 32;
const STREAM_WS_MAX_TEXT_FRAMES: usize = 64;
const PFWS_MAGIC: &[u8; 4] = b"PFWS";
const PFWS_VERSION: u8 = 1;
const PFWS_HEADER_LEN: usize = 16;
const MAX_CONSECUTIVE_KEYFRAME_REDIALS: u8 = 3;

/// Strips the 16-byte `PFWS` v1 binary envelope (`magic[4] | version[1] | flags[1] | reserved[2] |
/// control_epoch[8]`) prefixed by the sidecar `/stream` socket before `GHEV` payloads.
/// Raw non-`PFWS` frames pass through unchanged; truncated or unsupported `PFWS` frames are dropped.
fn unwrap_pfws_video_frame(bytes: axum::body::Bytes) -> Option<axum::body::Bytes> {
    if bytes.starts_with(PFWS_MAGIC) {
        if bytes.len() > PFWS_HEADER_LEN && bytes[4] == PFWS_VERSION {
            Some(bytes.slice(PFWS_HEADER_LEN..))
        } else {
            None
        }
    } else {
        Some(bytes)
    }
}

fn is_ghev_keyframe_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 16
        && bytes[..4] == super::hevc::WEBCODECS_MAGIC
        && bytes[4] == super::hevc::WEBCODECS_VERSION
        && (bytes[5] & super::hevc::WEBCODECS_FLAG_KEYFRAME) != 0
}

fn is_ghev_param_sets_only_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 16
        && bytes[..4] == super::hevc::WEBCODECS_MAGIC
        && bytes[4] == super::hevc::WEBCODECS_VERSION
        && (bytes[5] & super::hevc::WEBCODECS_FLAG_KEYFRAME) == 0
        && (bytes[5] & super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS) != 0
}

fn is_ghev_discontinuity_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 16
        && bytes[..4] == super::hevc::WEBCODECS_MAGIC
        && bytes[4] == super::hevc::WEBCODECS_VERSION
        && (bytes[5] & super::hevc::WEBCODECS_FLAG_DISCONTINUITY) != 0
}

fn is_ghev_frame_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 16
        && bytes[..4] == super::hevc::WEBCODECS_MAGIC
        && bytes[4] == super::hevc::WEBCODECS_VERSION
}

#[derive(Debug)]
enum OutboundAction {
    Send(Message),
    Close,
    Wait,
    Abort,
}

#[derive(Default)]
struct StreamOutboundQueue {
    control: VecDeque<Message>,
    text: VecDeque<Message>,
    video: VecDeque<Message>,
    awaiting_keyframe: bool,
    awaiting_keyframe_since: Option<tokio::time::Instant>,
    close_after_drain: bool,
    aborted: bool,
}

impl StreamOutboundQueue {
    fn new_awaiting_initial_keyframe() -> Self {
        Self {
            awaiting_keyframe: true,
            awaiting_keyframe_since: Some(tokio::time::Instant::now()),
            ..Self::default()
        }
    }

    fn push_control(&mut self, msg: Message) {
        if self.control.len() >= STREAM_WS_MAX_CONTROL_FRAMES {
            self.control.pop_front();
        }
        self.control.push_back(msg);
    }

    fn push_text(&mut self, msg: Message) {
        if self.text.len() >= STREAM_WS_MAX_TEXT_FRAMES {
            self.text.pop_front();
        }
        self.text.push_back(msg);
    }

    fn push_video(&mut self, bytes: axum::body::Bytes) -> bool {
        let is_ghev = is_ghev_frame_bytes(&bytes);
        let is_key = is_ghev_keyframe_bytes(&bytes);
        let is_param_only = is_ghev_param_sets_only_bytes(&bytes);
        let is_discontinuity = is_ghev_discontinuity_bytes(&bytes);
        if (self.awaiting_keyframe || is_discontinuity) && is_ghev && !is_key && !is_param_only {
            self.awaiting_keyframe = true;
            self.awaiting_keyframe_since
                .get_or_insert_with(tokio::time::Instant::now);
            return false;
        }
        if !is_ghev {
            self.awaiting_keyframe = false;
            self.awaiting_keyframe_since = None;
        }
        if is_key {
            self.awaiting_keyframe = false;
            self.awaiting_keyframe_since = None;
            // Preserve HAS_PARAM_SETS-only frames (e.g. hvcC config) and drop stale deltas/older keyframes.
            self.video.retain(|m| match m {
                Message::Binary(prev) => is_ghev_param_sets_only_bytes(prev),
                _ => true,
            });
            if self.video.len() >= STREAM_WS_MAX_QUEUED_FRAMES {
                self.video.pop_front();
            }
            self.video.push_back(Message::Binary(bytes));
            return true;
        }
        if self.video.len() >= STREAM_WS_MAX_QUEUED_FRAMES {
            if is_ghev && !is_param_only {
                if !self.awaiting_keyframe {
                    self.awaiting_keyframe = true;
                    self.awaiting_keyframe_since = Some(tokio::time::Instant::now());
                }
                self.video.retain(|m| match m {
                    Message::Binary(prev) => {
                        is_ghev_keyframe_bytes(prev) || is_ghev_param_sets_only_bytes(prev)
                    }
                    _ => true,
                });
                return false;
            }
            // Non-GHEV binary (e.g. MJPEG) or param-only overflow: evict oldest entry to keep queue bounded.
            self.video.pop_front();
        }
        self.video.push_back(Message::Binary(bytes));
        true
    }

    fn awaiting_keyframe_deadline(&self, timeout: Duration) -> Option<tokio::time::Instant> {
        self.awaiting_keyframe_since.map(|since| since + timeout)
    }

    fn reset_keyframe_wait(&mut self) {
        self.awaiting_keyframe = true;
        self.awaiting_keyframe_since = Some(tokio::time::Instant::now());
    }

    fn request_close(&mut self) {
        self.close_after_drain = true;
    }

    fn abort(&mut self) {
        self.aborted = true;
    }

    fn pop_next(&mut self) -> OutboundAction {
        if self.aborted {
            return OutboundAction::Abort;
        }
        if let Some(msg) = self.control.pop_front() {
            return OutboundAction::Send(msg);
        }
        if let Some(msg) = self.text.pop_front() {
            return OutboundAction::Send(msg);
        }
        if let Some(msg) = self.video.pop_front() {
            return OutboundAction::Send(msg);
        }
        if self.close_after_drain {
            return OutboundAction::Close;
        }
        OutboundAction::Wait
    }
}

fn build_upstream_request(
    endpoint: &super::SidecarWsEndpoint,
) -> Option<tokio_tungstenite::tungstenite::http::Request<()>> {
    let mut req = endpoint.url.as_str().into_client_request().ok()?;
    let auth = format!("Bearer {}", endpoint.bearer_token).parse().ok()?;
    req.headers_mut().insert(AUTHORIZATION, auth);
    if let Some(host) = endpoint.wifi_host.as_deref()
        && let Ok(val) = host.parse()
    {
        req.headers_mut().insert("x-goat-wifi-host", val);
        if let Some(port) = endpoint.tailnet_port {
            req.headers_mut().insert("x-goat-tailnet-port", port.into());
        }
    }
    Some(req)
}

async fn stream_socket(
    socket: WebSocket,
    endpoint: super::SidecarWsEndpoint,
    ticket: Option<watch::Receiver<bool>>,
    revocations: &mut super::Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
) -> StreamReport {
    stream_socket_with_keyframe_timeout(
        socket,
        endpoint,
        ticket,
        revocations,
        media_revocations,
        STREAM_WS_KEYFRAME_STALL_TIMEOUT,
    )
    .await
}

async fn stream_socket_with_keyframe_timeout(
    mut socket: WebSocket,
    endpoint: super::SidecarWsEndpoint,
    mut ticket: Option<watch::Receiver<bool>>,
    revocations: &mut super::Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
    keyframe_stall_timeout: Duration,
) -> StreamReport {
    let Some(req) = build_upstream_request(&endpoint) else {
        return StreamReport::new(StreamEnd::UpstreamConnectFailed);
    };
    let upstream = tokio::select! {
        _ = revocations.changed() => return StreamReport::new(StreamEnd::Revoked),
        _ = media_revoked(media_revocations) => return StreamReport::new(StreamEnd::Revoked),
        _ = ticket_revoked(&mut ticket) => return StreamReport::new(StreamEnd::Revoked),
        result = tokio::time::timeout(
            STREAM_WS_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async_with_config(req, None, true),
        ) => match result {
            Ok(Ok((ws, _))) => ws,
            _ => {
                let err = json!({
                    "ok": false,
                    "code": "sidecar_unavailable",
                    "message": "Failed to connect to physical iOS video stream"
                });
                let _ = socket.send(Message::Text(err.to_string().into())).await;
                let _ = socket.send(Message::Close(None)).await;
                return StreamReport::new(StreamEnd::UpstreamConnectFailed);
            }
        },
    };
    let (mut up_tx, mut rx) = upstream.split();
    let (mut client_tx, mut client_rx) = socket.split();

    let queue = Arc::new(StdMutex::new(
        StreamOutboundQueue::new_awaiting_initial_keyframe(),
    ));
    let notify = Arc::new(Notify::new());
    let (writer_abort_tx, mut writer_abort_rx) = watch::channel(false);

    // Dedicated cancel-safe writer task: client_tx.send(msg) is never cancelled by incoming frames.
    let writer_queue = queue.clone();
    let writer_notify = notify.clone();
    let mut writer_task = tokio::spawn(async move {
        loop {
            let notified = writer_notify.notified();
            let action = writer_queue
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_next();
            match action {
                OutboundAction::Send(msg) => {
                    tokio::select! {
                        biased;
                        _ = writer_abort_rx.changed() => break,
                        res = client_tx.send(msg) => {
                            if res.is_err() {
                                break;
                            }
                        }
                    }
                }
                OutboundAction::Close => {
                    tokio::select! {
                        biased;
                        _ = writer_abort_rx.changed() => {}
                        _ = client_tx.send(Message::Close(None)) => {}
                    }
                    break;
                }
                OutboundAction::Abort => break,
                OutboundAction::Wait => {
                    tokio::select! {
                        biased;
                        _ = writer_abort_rx.changed() => break,
                        () = notified => {}
                    }
                }
            }
        }
    });

    let mut ping_timer = tokio::time::interval(STREAM_WS_PING_INTERVAL);
    ping_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_timer.tick().await;
    let mut pong_deadline: Option<tokio::time::Instant> = None;
    let mut consecutive_keyframe_redials: u8 = 0;
    let mut report = StreamReport::new(StreamEnd::ClientClosed);

    let end = loop {
        let keyframe_deadline = queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .awaiting_keyframe_deadline(keyframe_stall_timeout);
        tokio::select! {
            biased;
            _ = revocations.changed() => break StreamEnd::Revoked,
            _ = media_revoked(media_revocations) => break StreamEnd::Revoked,
            _ = ticket_revoked(&mut ticket) => break StreamEnd::Revoked,
            _ = &mut writer_task => return report,
            _ = async {
                if let Some(deadline) = pong_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => break StreamEnd::ClientPongTimeout,
            _ = async {
                if let Some(deadline) = keyframe_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                if consecutive_keyframe_redials >= MAX_CONSECUTIVE_KEYFRAME_REDIALS {
                    let err = json!({
                        "ok": false,
                        "code": "stream_stalled",
                        "message": "Physical iOS video stream stalled waiting for keyframe"
                    });
                    queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_text(Message::Text(err.to_string().into()));
                    notify.notify_one();
                    break StreamEnd::KeyframeStalled;
                }
                consecutive_keyframe_redials = consecutive_keyframe_redials.saturating_add(1);
                report.redials = report.redials.saturating_add(1);
                // Viewer fell behind and dropped P-frames, and upstream did not emit a fresh IDR
                // in time. Re-dial upstream so agent-iphone immediately pushes cached VPS/SPS/PPS
                // + IDR without closing the browser WebSocket or burning its wsTicket.
                let close_ok = tokio::select! {
                    biased;
                    _ = revocations.changed() => false,
                    _ = media_revoked(media_revocations) => false,
                    _ = ticket_revoked(&mut ticket) => false,
                    _ = tokio::time::timeout(
                        STREAM_WS_UPSTREAM_PONG_TIMEOUT,
                        up_tx.send(UpMessage::Close(None)),
                    ) => true,
                };
                if !close_ok {
                    break StreamEnd::Revoked;
                }
                let Some(redial_req) = build_upstream_request(&endpoint) else {
                    break StreamEnd::RedialFailed;
                };
                match tokio::select! {
                    biased;
                    _ = revocations.changed() => None,
                    _ = media_revoked(media_revocations) => None,
                    _ = ticket_revoked(&mut ticket) => None,
                    res = tokio::time::timeout(
                        STREAM_WS_CONNECT_TIMEOUT,
                        tokio_tungstenite::connect_async_with_config(redial_req, None, true),
                    ) => Some(res),
                } {
                    None => break StreamEnd::Revoked,
                    Some(Ok(Ok((ws, _)))) => {
                        let (new_tx, new_rx) = ws.split();
                        up_tx = new_tx;
                        rx = new_rx;
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .reset_keyframe_wait();
                    }
                    Some(_) => break StreamEnd::RedialFailed,
                }
            }
            _ = ping_timer.tick() => {
                if pong_deadline.is_none() {
                    pong_deadline = Some(tokio::time::Instant::now() + STREAM_WS_PONG_TIMEOUT);
                    queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_control(Message::Ping(b"goat2-hevc-keepalive".to_vec().into()));
                    notify.notify_one();
                }
            }
            msg = client_rx.next() => match msg {
                Some(Ok(Message::Pong(_))) => { pong_deadline = None; }
                Some(Ok(Message::Ping(p))) => {
                    queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_control(Message::Pong(p));
                    notify.notify_one();
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break StreamEnd::ClientClosed,
                _ => {}
            },
            msg = rx.next() => {
                match msg {
                    Some(Ok(UpMessage::Binary(b))) => {
                        if let Some(payload) = unwrap_pfws_video_frame(b) {
                            let (queued, still_awaiting) = {
                                let mut q = queue.lock().unwrap_or_else(|p| p.into_inner());
                                let queued = q.push_video(payload);
                                (queued, q.awaiting_keyframe)
                            };
                            if queued {
                                report.frames = report.frames.saturating_add(1);
                                if !still_awaiting {
                                    consecutive_keyframe_redials = 0;
                                }
                                notify.notify_one();
                            }
                        }
                    }
                    Some(Ok(UpMessage::Text(t))) => {
                        report.code = upstream_error_code(&t).or(report.code);
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push_text(Message::Text(t.to_string().into()));
                        notify.notify_one();
                    }
                    Some(Ok(UpMessage::Ping(b))) => {
                        // Answer upstream keepalive Ping directly so agent-iphone never drops the
                        // proxy socket for missed Pongs, racing revocations so teardown is immediate.
                        let pong_ok = tokio::select! {
                            biased;
                            _ = revocations.changed() => false,
                            _ = media_revoked(media_revocations) => false,
                            _ = ticket_revoked(&mut ticket) => false,
                            _ = tokio::time::timeout(
                                STREAM_WS_UPSTREAM_PONG_TIMEOUT,
                                up_tx.send(UpMessage::Pong(b.clone())),
                            ) => true,
                        };
                        if !pong_ok {
                            break StreamEnd::Revoked;
                        }
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push_control(Message::Ping(b));
                        notify.notify_one();
                    }
                    Some(Ok(UpMessage::Pong(b))) => {
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push_control(Message::Pong(b));
                        notify.notify_one();
                    }
                    Some(Ok(UpMessage::Close(_))) | None => break StreamEnd::UpstreamClosed,
                    Some(Ok(UpMessage::Frame(_))) => continue,
                    Some(Err(_)) => break StreamEnd::UpstreamFailed,
                }
            }
        }
    };
    report.end = end;

    if end.drains() {
        queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .request_close();
        notify.notify_one();
        tokio::select! {
            biased;
            _ = revocations.changed() => {
                queue.lock().unwrap_or_else(|p| p.into_inner()).abort();
                let _ = writer_abort_tx.send(true);
                notify.notify_one();
                writer_task.abort();
            }
            _ = media_revoked(media_revocations) => {
                queue.lock().unwrap_or_else(|p| p.into_inner()).abort();
                let _ = writer_abort_tx.send(true);
                notify.notify_one();
                writer_task.abort();
            }
            _ = ticket_revoked(&mut ticket) => {
                queue.lock().unwrap_or_else(|p| p.into_inner()).abort();
                let _ = writer_abort_tx.send(true);
                notify.notify_one();
                writer_task.abort();
            }
            _ = tokio::time::timeout(STREAM_WS_DRAIN_TIMEOUT, &mut writer_task) => {}
        }
    } else {
        queue.lock().unwrap_or_else(|p| p.into_inner()).abort();
        let _ = writer_abort_tx.send(true);
        notify.notify_one();
        writer_task.abort();
    }
    report
}
struct InputSocketContext {
    service: Arc<PhysicalIosService>,
    id: String,
    owner: String,
    agent_epoch: u64,
    source: super::InputSource,
    conn_id: u64,
    person: Option<Arc<DeviceService>>,
}

async fn input_socket(
    mut socket: WebSocket,
    ctx: InputSocketContext,
    mut ticket: Option<watch::Receiver<bool>>,
    revocations: &mut super::Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
) {
    let InputSocketContext {
        service,
        id,
        owner,
        agent_epoch,
        source,
        conn_id,
        person,
    } = ctx;
    let mut abnormal_exit = false;
    let mut release_hid_after_lift = false;
    loop {
        tokio::select! {
            _ = revocations.changed() => { abnormal_exit = true; break; }
            _ = media_revoked(media_revocations) => { abnormal_exit = true; break; }
            _ = ticket_revoked(&mut ticket) => { abnormal_exit = true; break; }
            msg = socket.recv() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(_))) => break,
                    Some(Err(_)) | None => { abnormal_exit = true; break; }
                    _ => continue,
                };
                let policy = service.device_policy(&id);
                if policy.paused || !policy.allow_control {
                    abnormal_exit = true;
                    break;
                }
                if let Ok(live_event) = serde_json::from_str::<PhysicalLiveTouchEvent>(&text) {
                    let phase = live_event.phase();
                    if let Some(device_service) = person.as_ref()
                        && matches!(live_event, PhysicalLiveTouchEvent::TouchBegin { .. })
                    {
                        release_hid_after_lift |= device_service.note_human_device_input(&id, false);
                    }
                    let lifts = matches!(live_event, PhysicalLiveTouchEvent::TouchEnd { .. });
                    let result = tokio::select! {
                        _ = revocations.changed() => { abnormal_exit = true; break; }
                        _ = media_revoked(media_revocations) => { abnormal_exit = true; break; }
                        _ = ticket_revoked(&mut ticket) => { abnormal_exit = true; break; }
                        r = service.send_socket_touch(&id, &owner, live_event, agent_epoch, source, conn_id) => r,
                    };
                    // The first tap of a person's episode lets go of the agent's HID session, so the
                    // phone's own soft keyboard and AutoFill come up if that tap focused a text field.
                    if lifts && result.is_ok() && std::mem::take(&mut release_hid_after_lift) {
                        let _ = service.release_hid(&id).await;
                    }
                    let response = match result {
                        Ok(()) => json!({"ok":true,"phase":phase}),
                        Err(e) => json!({"ok":false,"code":e.code(),"message":e.public_message()}),
                    };
                    tokio::select! {
                        _ = revocations.changed() => { abnormal_exit = true; break; }
                        _ = media_revoked(media_revocations) => { abnormal_exit = true; break; }
                        _ = ticket_revoked(&mut ticket) => { abnormal_exit = true; break; }
                        result = socket.send(Message::Text(response.to_string().into())) => {
                            if result.is_err() {
                                abnormal_exit = true;
                                break;
                            }
                        }
                    }
                    continue;
                }
                let req = serde_json::from_str::<PhysicalActionRequest>(&text).or_else(|_| serde_json::from_str::<PhysicalInputCommand>(&text).map(|command| PhysicalActionRequest { command, expected_observation_id: None, control_lease_id: None, call_guard: true, banner_guard: true, observe_after: false, settle_before_observe: true, observe_options: None, orientation: None }));
                if let (Some(device_service), Ok(req)) = (person.as_ref(), req.as_ref()) {
                    let typing = matches!(
                        req.command,
                        PhysicalInputCommand::TypeText { .. } | PhysicalInputCommand::KeyPress { .. }
                    );
                    device_service.note_human_device_input(&id, typing);
                }
                let result = match req {
                    Ok(req) => tokio::select! {
                        _ = revocations.changed() => { abnormal_exit = true; break; }
                        _ = media_revoked(media_revocations) => { abnormal_exit = true; break; }
                        _ = ticket_revoked(&mut ticket) => { abnormal_exit = true; break; }
                        r = async {
                            match source {
                                super::InputSource::Operator => service.operator_action(&id, req).await,
                                super::InputSource::Agent => service.execute_action_with_agent_epoch(&id, &owner, req, agent_epoch).await,
                            }
                        } => r,
                    },
                    Err(_) => Err(invalid()),
                };
                let response = match result { Ok(value) => json!({"ok":true,"result":value}), Err(e) => json!({"ok":false,"code":e.code(),"message":e.public_message()}) };
                tokio::select! {
                    _ = revocations.changed() => { abnormal_exit = true; break; }
                    _ = media_revoked(media_revocations) => { abnormal_exit = true; break; }
                    _ = ticket_revoked(&mut ticket) => { abnormal_exit = true; break; }
                    result = socket.send(Message::Text(response.to_string().into())) => {
                        if result.is_err() {
                            abnormal_exit = true;
                            break;
                        }
                    }
                }
            }
        }
    }
    service
        .cancel_active_live_touches_for_connection(&id, conn_id, abnormal_exit)
        .await;
}

#[cfg(test)]
mod stream_proxy_p0_tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn stream_socket_flushes_9022_text_before_close_and_preserves_keyframes_under_backpressure()
     {
        // Upstream fake sidecar WS: sends burst of GHEV deltas, a keyframe, a 9022 JSON text error,
        // and immediately closes. Under cancel-unsafe select!, 9022 or keyframes were dropped!
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (stream, _) = upstream_listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let key = super::super::hevc::encode_webcodecs_frame(
                1000,
                super::super::hevc::WEBCODECS_FLAG_KEYFRAME
                    | super::super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
                b"key-payload",
            );
            let delta = super::super::hevc::encode_webcodecs_frame(2000, 0, &[0xAB; 64 * 1024]);
            ws.send(UpMessage::Binary(key.into())).await.unwrap();
            for _ in 0..16 {
                ws.send(UpMessage::Binary(delta.clone().into()))
                    .await
                    .unwrap();
            }
            let err_json = r#"{"ok":false,"code":"sensor_conflict_9022","message":"Device camera/media sensor is busy (error 9022); call stop-all-streams"}"#;
            ws.send(UpMessage::Text(err_json.into())).await.unwrap();
            ws.send(UpMessage::Close(None)).await.unwrap();
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let app = Router::new().route(
            "/ws",
            axum::routing::get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| async move {
                    let (_hub, mut revocations) =
                        super::super::revocation::RevocationHub::for_test();
                    let mut media_revocations = None;
                    stream_socket(
                        socket,
                        super::super::SidecarWsEndpoint {
                            url: format!("ws://{upstream_addr}/stream.hevc"),
                            bearer_token: "tok".into(),
                            wifi_host: None,
                            tailnet_port: None,
                        },
                        None,
                        &mut revocations,
                        &mut media_revocations,
                    )
                    .await;
                })
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(proxy_listener, app).await.unwrap();
        });

        let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{proxy_addr}/ws"))
            .await
            .unwrap();
        // Pause briefly so upstream fills proxy queue + sends Text(9022) + Close before client reads.
        tokio::time::sleep(Duration::from_millis(80)).await;

        let mut saw_keyframe = false;
        let mut saw_9022_text = false;
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_secs(2), client_ws.next()).await
        {
            match msg {
                UpMessage::Binary(b) if is_ghev_keyframe_bytes(&b) => saw_keyframe = true,
                UpMessage::Text(t) if t.contains("sensor_conflict_9022") => saw_9022_text = true,
                UpMessage::Close(_) => break,
                _ => {}
            }
        }
        server.abort();
        let _ = upstream_task.await;
        assert!(saw_keyframe, "keyframe must not be lost under backpressure");
        assert!(
            saw_9022_text,
            "Text(sensor_conflict_9022) immediately followed by Close must be delivered intact"
        );
    }

    #[test]
    fn outbound_queue_preserves_hvcc_param_only_frames_and_bounds_non_ghev_binary() {
        let mut q = StreamOutboundQueue::default();
        let param_only = super::super::hevc::encode_webcodecs_frame(
            100,
            super::super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS
                | super::super::hevc::WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED,
            b"hvcc-config",
        );
        let key = super::super::hevc::encode_webcodecs_frame(
            200,
            super::super::hevc::WEBCODECS_FLAG_KEYFRAME
                | super::super::hevc::WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED,
            b"idr-slice",
        );
        let delta = super::super::hevc::encode_webcodecs_frame(300, 0, b"delta");

        q.push_video(param_only.clone().into());
        q.push_video(delta.into());
        // Fresh keyframe must drop stale delta while preserving HAS_PARAM_SETS-only frame.
        q.push_video(key.clone().into());
        assert_eq!(q.video.len(), 2);
        assert!(
            matches!(q.pop_next(), OutboundAction::Send(Message::Binary(b)) if b.as_ref() == param_only.as_slice())
        );
        assert!(
            matches!(q.pop_next(), OutboundAction::Send(Message::Binary(b)) if b.as_ref() == key.as_slice())
        );

        // Non-GHEV binary (e.g. MJPEG) must stay bounded at STREAM_WS_MAX_QUEUED_FRAMES.
        for i in 0..(STREAM_WS_MAX_QUEUED_FRAMES + 10) {
            q.push_video(axum::body::Bytes::from(vec![0xff, 0xd8, i as u8]));
        }
        assert_eq!(q.video.len(), STREAM_WS_MAX_QUEUED_FRAMES);
    }

    #[tokio::test]
    async fn stream_socket_answers_upstream_ping_and_redials_on_awaiting_keyframe_stall() {
        use std::sync::atomic::AtomicUsize;

        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let upstream_conns = Arc::new(AtomicUsize::new(0));
        let upstream_conns_srv = upstream_conns.clone();
        let saw_upstream_pong = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_upstream_pong_srv = saw_upstream_pong.clone();

        let upstream_task = tokio::spawn(async move {
            // Connection 1: send Ping (verify Pong reply!), then flood > MAX_QUEUED_FRAMES deltas
            // without any keyframe to force awaiting_keyframe stall, then stay silent until redial.
            let (stream1, _) = upstream_listener.accept().await.unwrap();
            upstream_conns_srv.fetch_add(1, Ordering::AcqRel);
            let mut ws1 = tokio_tungstenite::accept_async(stream1).await.unwrap();
            ws1.send(UpMessage::Ping(b"up-ping-1".to_vec().into()))
                .await
                .unwrap();
            if let Ok(Some(Ok(UpMessage::Pong(p)))) =
                tokio::time::timeout(Duration::from_secs(2), ws1.next()).await
                && p.as_ref() == b"up-ping-1"
            {
                saw_upstream_pong_srv.store(true, Ordering::Release);
            }
            // Send a GHEV DISCONTINUITY delta (as emitted by agent-iphone on RecvError::Lagged)
            // followed by plain deltas without any keyframe to enter awaiting_keyframe deterministically.
            let disc_delta = super::super::hevc::encode_webcodecs_frame(
                2000,
                super::super::hevc::WEBCODECS_FLAG_DISCONTINUITY,
                b"lagged-delta-frame",
            );
            let _ = ws1.send(UpMessage::Binary(disc_delta.into())).await;
            let delta = super::super::hevc::encode_webcodecs_frame(2001, 0, b"plain-delta-frame");
            let _ = ws1.send(UpMessage::Binary(delta.into())).await;

            // Connection 2: stream_socket must re-dial automatically after keyframe_stall_timeout
            // and deliver this fresh keyframe to the same client WebSocket.
            let (stream2, _) =
                tokio::time::timeout(Duration::from_secs(5), upstream_listener.accept())
                    .await
                    .expect("stream_socket must re-dial upstream on awaiting_keyframe stall")
                    .unwrap();
            upstream_conns_srv.fetch_add(1, Ordering::AcqRel);
            let mut ws2 = tokio_tungstenite::accept_async(stream2).await.unwrap();
            let recovered_key = super::super::hevc::encode_webcodecs_frame(
                9000,
                super::super::hevc::WEBCODECS_FLAG_KEYFRAME
                    | super::super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
                b"recovered-idr-frame",
            );
            ws2.send(UpMessage::Binary(recovered_key.into()))
                .await
                .unwrap();
            ws2.send(UpMessage::Close(None)).await.unwrap();
            drop(ws1);
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let app = Router::new().route(
            "/ws",
            axum::routing::get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| async move {
                    let (_hub, mut revocations) =
                        super::super::revocation::RevocationHub::for_test();
                    let mut media_revocations = None;
                    stream_socket_with_keyframe_timeout(
                        socket,
                        super::super::SidecarWsEndpoint {
                            url: format!("ws://{upstream_addr}/stream.hevc"),
                            bearer_token: "tok".into(),
                            wifi_host: None,
                            tailnet_port: None,
                        },
                        None,
                        &mut revocations,
                        &mut media_revocations,
                        Duration::from_millis(120),
                    )
                    .await;
                })
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(proxy_listener, app).await.unwrap();
        });

        let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{proxy_addr}/ws"))
            .await
            .unwrap();

        let mut saw_recovered_idr = false;
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_secs(3), client_ws.next()).await
        {
            match msg {
                UpMessage::Binary(b) if b.ends_with(b"recovered-idr-frame") => {
                    saw_recovered_idr = true;
                }
                UpMessage::Close(_) => break,
                _ => {}
            }
        }
        server.abort();
        let _ = upstream_task.await;
        assert!(
            saw_upstream_pong.load(Ordering::Acquire),
            "stream_socket must answer upstream Ping with Pong on up_tx"
        );
        assert_eq!(
            upstream_conns.load(Ordering::Acquire),
            2,
            "stream_socket must transparently re-dial upstream when stuck awaiting_keyframe"
        );
        assert!(
            saw_recovered_idr,
            "client WS must receive the fresh IDR keyframe after upstream re-dial"
        );
    }

    fn wrap_pfws(version: u8, control_epoch: u64, payload: &[u8]) -> axum::body::Bytes {
        let mut buf = Vec::with_capacity(PFWS_HEADER_LEN + payload.len());
        buf.extend_from_slice(PFWS_MAGIC);
        buf.push(version);
        buf.push(0); // flags
        buf.extend_from_slice(&0u16.to_be_bytes()); // reserved
        buf.extend_from_slice(&control_epoch.to_be_bytes());
        buf.extend_from_slice(payload);
        buf.into()
    }

    #[test]
    fn pfws_v1_unwraps_keyframe_and_delta_drops_malformed_and_preserves_raw_ghev() {
        let key = super::super::hevc::encode_webcodecs_frame(
            1000,
            super::super::hevc::WEBCODECS_FLAG_KEYFRAME
                | super::super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
            b"idr-bytes",
        );
        let delta = super::super::hevc::encode_webcodecs_frame(2000, 0, b"delta-bytes");

        let unwrapped_key = unwrap_pfws_video_frame(wrap_pfws(PFWS_VERSION, 7, &key))
            .expect("valid PFWS v1 keyframe");
        assert_eq!(unwrapped_key.as_ref(), key.as_slice());

        let unwrapped_delta = unwrap_pfws_video_frame(wrap_pfws(PFWS_VERSION, 7, &delta))
            .expect("valid PFWS v1 delta");
        assert_eq!(unwrapped_delta.as_ref(), delta.as_slice());

        // Raw GHEV passes through unchanged for backward compatibility.
        let raw = unwrap_pfws_video_frame(axum::body::Bytes::from(key.clone()))
            .expect("raw GHEV passes through");
        assert_eq!(raw.as_ref(), key.as_slice());

        // Malformed / unsupported PFWS headers are dropped cleanly.
        assert!(unwrap_pfws_video_frame(wrap_pfws(2, 7, &key)).is_none());
        assert!(unwrap_pfws_video_frame(wrap_pfws(PFWS_VERSION, 7, b"")).is_none());
        assert!(unwrap_pfws_video_frame(axum::body::Bytes::from_static(b"PFWS\x01\x00")).is_none());
    }

    #[tokio::test]
    async fn outbound_queue_non_ghev_binary_clears_initial_keyframe_wait() {
        let mut q = StreamOutboundQueue::new_awaiting_initial_keyframe();
        assert!(
            q.awaiting_keyframe_deadline(Duration::from_secs(3))
                .is_some()
        );
        let jpeg = axum::body::Bytes::from_static(b"\xff\xd8\xff\xe0mjpeg-frame");
        assert!(q.push_video(jpeg.clone()));
        assert!(
            q.awaiting_keyframe_deadline(Duration::from_secs(3))
                .is_none(),
            "non-GHEV binary frame must clear initial keyframe wait"
        );
        assert!(matches!(
            q.pop_next(),
            OutboundAction::Send(Message::Binary(b)) if b == jpeg
        ));
    }

    #[tokio::test]
    async fn stream_socket_unwraps_pfws_frames_and_bounds_consecutive_silent_keyframe_stalls() {
        use std::sync::atomic::AtomicUsize;

        // 1. PFWS v1 wrapped frames are unwrapped before forwarding; malformed PFWS v2 dropped.
        let key = super::super::hevc::encode_webcodecs_frame(
            1000,
            super::super::hevc::WEBCODECS_FLAG_KEYFRAME
                | super::super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
            b"pfws-idr",
        );
        let delta = super::super::hevc::encode_webcodecs_frame(2000, 0, b"pfws-delta");
        let pfws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pfws_addr = pfws_listener.local_addr().unwrap();
        let (key_send, delta_send) = (key.clone(), delta.clone());
        let pfws_upstream = tokio::spawn(async move {
            let (stream, _) = pfws_listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            ws.send(UpMessage::Binary(wrap_pfws(2, 1, b"bad-version")))
                .await
                .unwrap();
            ws.send(UpMessage::Binary(wrap_pfws(PFWS_VERSION, 9, &key_send)))
                .await
                .unwrap();
            ws.send(UpMessage::Binary(wrap_pfws(PFWS_VERSION, 9, &delta_send)))
                .await
                .unwrap();
            ws.send(UpMessage::Close(None)).await.unwrap();
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let app = Router::new().route(
            "/ws",
            axum::routing::get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| async move {
                    let (_hub, mut revocations) =
                        super::super::revocation::RevocationHub::for_test();
                    let mut media_revocations = None;
                    stream_socket(
                        socket,
                        super::super::SidecarWsEndpoint {
                            url: format!("ws://{pfws_addr}/stream"),
                            bearer_token: "tok".into(),
                            wifi_host: None,
                            tailnet_port: None,
                        },
                        None,
                        &mut revocations,
                        &mut media_revocations,
                    )
                    .await;
                })
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(proxy_listener, app).await.unwrap();
        });
        let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{proxy_addr}/ws"))
            .await
            .unwrap();
        let mut received = Vec::new();
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_secs(2), client_ws.next()).await
        {
            match msg {
                UpMessage::Binary(b) => received.push(b.to_vec()),
                UpMessage::Close(_) => break,
                _ => {}
            }
        }
        server.abort();
        let _ = pfws_upstream.await;
        assert_eq!(received, vec![key, delta]);

        // 2. Silent upstream stalls initial keyframe wait, redials up to MAX_CONSECUTIVE_KEYFRAME_REDIALS
        //    times, then emits `stream_stalled` text and closes gracefully.
        let silent_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let silent_addr = silent_listener.local_addr().unwrap();
        let conns = Arc::new(AtomicUsize::new(0));
        let conns_srv = conns.clone();
        let silent_upstream = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = silent_listener.accept().await {
                conns_srv.fetch_add(1, Ordering::AcqRel);
                if let Ok(ws) = tokio_tungstenite::accept_async(stream).await {
                    held.push(ws);
                }
            }
        });
        let stall_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stall_addr = stall_listener.local_addr().unwrap();
        let stall_app = Router::new().route(
            "/ws",
            axum::routing::get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| async move {
                    let (_hub, mut revocations) =
                        super::super::revocation::RevocationHub::for_test();
                    let mut media_revocations = None;
                    stream_socket_with_keyframe_timeout(
                        socket,
                        super::super::SidecarWsEndpoint {
                            url: format!("ws://{silent_addr}/stream"),
                            bearer_token: "tok".into(),
                            wifi_host: None,
                            tailnet_port: None,
                        },
                        None,
                        &mut revocations,
                        &mut media_revocations,
                        Duration::from_millis(50),
                    )
                    .await;
                })
            }),
        );
        let stall_server = tokio::spawn(async move {
            axum::serve(stall_listener, stall_app).await.unwrap();
        });
        let (mut stall_ws, _) = tokio_tungstenite::connect_async(format!("ws://{stall_addr}/ws"))
            .await
            .unwrap();
        let mut stalled_text = None;
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_secs(3), stall_ws.next()).await
        {
            match msg {
                UpMessage::Text(t) => stalled_text = Some(t.to_string()),
                UpMessage::Close(_) => break,
                _ => {}
            }
        }
        stall_server.abort();
        silent_upstream.abort();
        assert_eq!(
            conns.load(Ordering::Acquire),
            usize::from(MAX_CONSECUTIVE_KEYFRAME_REDIALS) + 1,
            "initial connect + 3 bounded consecutive redials"
        );
        let text = stalled_text.expect("stream_stalled JSON text frame must be delivered");
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["code"], "stream_stalled");
    }
}
