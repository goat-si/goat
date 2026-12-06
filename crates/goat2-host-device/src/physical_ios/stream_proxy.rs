//! Authenticated physical iOS control and viewer proxy.
use std::{sync::Arc, time::Instant};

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
use futures_util::StreamExt;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Message as UpMessage, client::IntoClientRequest};

use super::{
    PhysicalActionRequest, PhysicalInputCommand, PhysicalIosError, PhysicalIosService,
    StopMediaOutcome, validate_udid,
};
use crate::{
    device::proxy::{
        MediaTicketStore, TicketUse, attach_no_store, attach_origin_cors, preflight_response,
    },
    device::{DeviceService, DeviceWaitAuth},
    http_guard::{self, HttpGuard, constant_time_token_eq},
};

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
        })
    }

    pub fn from_device_service(
        device_service: Arc<DeviceService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
    ) -> Self {
        Self {
            mode: ProxyMode::DeviceService(device_service),
            http_guard,
            tickets,
        }
    }
}

fn authenticate(
    state: &PhysicalIosProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    require_origin_for_ticket: bool,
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

fn error_response(guard: &HttpGuard, headers: &HeaderMap, err: PhysicalIosError) -> Response {
    let mut body = json!({"ok": false, "code": err.code(), "message": err.public_message()});
    if let Some(hint) = crate::device::physical_ios_recovery_hint(err.code()) {
        body["hint"] = Value::String(hint.to_owned());
    }
    let mut response = (err.http_status(), Json(body)).into_response();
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
        .route("/api/device/physical-ios/{udid}/{action}", any(dispatch))
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            guard.clone(),
            http_guard::middleware,
        ))
        .layer(middleware::from_fn_with_state(guard, decorate))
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
    let (id, action) = if suffix == "devices" || suffix == "agent-token" {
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
        | "control-mode" | "stop-all-streams" | "agent-token" => "POST, OPTIONS",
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
    let (principal, ticket_stop) = match authenticate(&state, &headers, parts.uri.query(), is_ws) {
        Ok(auth) => auth,
        Err(_) => {
            return error_response(&state.http_guard, &headers, PhysicalIosError::Unauthorized);
        }
    };
    let operator_only = action == "resume" || action == "control-mode" || action == "agent-token";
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
        if !matches!(authenticate(&state, &headers, parts.uri.query(), false), Ok((ref current, _)) if current == &principal)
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
        let mut revocations = service.subscribe_revocations();
        let agent_epoch = service.agent_revocation_epoch();
        if matches!(principal, PhysicalIosPrincipal::Agent { .. })
            && !matches!(authenticate(&state, &headers, parts.uri.query(), true), Ok((ref current, _)) if current == &principal)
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
        let stream = if action == "stream.hevc" {
            let format =
                match super::normalize_stream_format(stream_format_query(parts.uri.query())) {
                    Ok(format) => format,
                    Err(e) => return error_response(&state.http_guard, &headers, e),
                };
            match service.open_stream_viewer(&id, Some(format)).await {
                Ok(v) => Some(v),
                Err(e) => return error_response(&state.http_guard, &headers, e),
            }
        } else {
            None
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
            if let Some((endpoint, viewer)) = stream {
                let _viewer = viewer;
                stream_socket(
                    socket,
                    endpoint,
                    ticket_stop,
                    &mut revocations,
                    &mut media_revocations,
                )
                .await;
            } else {
                input_socket(
                    socket,
                    service,
                    id,
                    owner,
                    agent_epoch,
                    &mut revocations,
                    &mut media_revocations,
                )
                .await;
            }
        });
    }
    if !matches!(authenticate(&state, &headers, parts.uri.query(), false), Ok((ref current, _)) if current == &principal)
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
        return match service.screenshot_png(&id).await {
            Ok(png) => ([(CONTENT_TYPE, "image/png")], png).into_response(),
            Err(e) => error_response(&state.http_guard, &headers, e),
        };
    }
    let bytes = match to_bytes(body, 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return error_response(&state.http_guard, &headers, invalid()),
    };
    let agent_epoch = service.agent_revocation_epoch();
    if !matches!(authenticate(&state, &headers, parts.uri.query(), false), Ok((ref current, _)) if current == &principal)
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
            Ok(v) => service.observe(&id, v).await.map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "act" => match parse(&bytes) {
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
                            Some(DeviceWaitAuth { reason, thread_id }),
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
                if service.device_policy(&id).paused {
                    Err(PhysicalIosError::DevicePaused)
                } else {
                    Ok(json!({"udid": id, "paired": false, "address": null, "enabled": false}))
                }
            } else {
                service
                    .pair_wifi_with_host(&id, input.wifi_host.as_deref())
                    .await
                    .map(|x| json!({"udid":x.udid,"paired":x.paired,"address":x.address,"enabled":true}))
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
                svc.update_physical_ios_policy(&id, Some(false), None);
            }
            res.map(|_| json!({"ok":true}))
        }
        "control-mode" => match parse::<ModeInput>(&bytes) {
            Ok(v) => {
                let res = service.set_control_mode(&id, v.allow_control).await;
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
async fn stream_socket(
    mut socket: WebSocket,
    endpoint: super::SidecarWsEndpoint,
    mut ticket: Option<watch::Receiver<bool>>,
    revocations: &mut watch::Receiver<u64>,
    media_revocations: &mut Option<watch::Receiver<u64>>,
) {
    let Ok(mut req) = endpoint.url.into_client_request() else {
        return;
    };
    let Ok(auth) = format!("Bearer {}", endpoint.bearer_token).parse() else {
        return;
    };
    req.headers_mut().insert(AUTHORIZATION, auth);
    if let Some(host) = endpoint.wifi_host.as_deref()
        && let Ok(val) = host.parse()
    {
        req.headers_mut().insert("x-goat-wifi-host", val);
    }
    let upstream = tokio::select! {
        _ = revocations.changed() => return,
        _ = media_revoked(media_revocations) => return,
        _ = ticket_revoked(&mut ticket) => return,
        result = tokio_tungstenite::connect_async_with_config(req, None, true) => match result { Ok((ws,_)) => ws, Err(_) => return },
    };
    let (_tx, mut rx) = upstream.split();
    loop {
        tokio::select! {
            _ = revocations.changed() => break,
            _ = media_revoked(media_revocations) => break,
            _ = ticket_revoked(&mut ticket) => break,
            msg = socket.recv() => match msg { Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break, _ => {} },
            msg = rx.next() => {
                let outgoing = match msg {
                    Some(Ok(UpMessage::Binary(b))) => Message::Binary(b),
                    Some(Ok(UpMessage::Text(t))) => Message::Text(t.to_string().into()),
                    Some(Ok(UpMessage::Ping(b))) => Message::Ping(b),
                    Some(Ok(UpMessage::Pong(b))) => Message::Pong(b),
                    Some(Ok(UpMessage::Frame(_))) => continue,
                    _ => break,
                };
                tokio::select! { _ = revocations.changed() => break, _ = media_revoked(media_revocations) => break, _ = ticket_revoked(&mut ticket) => break, result = socket.send(outgoing) => if result.is_err() { break; } }
            }
        }
    }
}
async fn input_socket(
    mut socket: WebSocket,
    service: Arc<PhysicalIosService>,
    id: String,
    owner: String,
    agent_epoch: u64,
    revocations: &mut watch::Receiver<u64>,
    media_revocations: &mut Option<watch::Receiver<u64>>,
) {
    loop {
        tokio::select! {
            _ = revocations.changed() => break,
            _ = media_revoked(media_revocations) => break,
            msg = socket.recv() => {
                let text = match msg { Some(Ok(Message::Text(t))) => t, Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break, _ => continue };
                let policy = service.device_policy(&id);
                if policy.paused || !policy.allow_control { break; }
                let req = serde_json::from_str::<PhysicalActionRequest>(&text).or_else(|_| serde_json::from_str::<PhysicalInputCommand>(&text).map(|command| PhysicalActionRequest { command, expected_observation_id: None, control_lease_id: None, call_guard: true, banner_guard: true, observe_after: false, settle_before_observe: true, observe_options: None, orientation: None }));
                let result = match req { Ok(req) => tokio::select! { _ = revocations.changed() => break, _ = media_revoked(media_revocations) => break, r = service.execute_action_with_agent_epoch(&id, &owner, req, agent_epoch) => r }, Err(_) => Err(invalid()) };
                let response = match result { Ok(value) => json!({"ok":true,"result":value}), Err(e) => json!({"ok":false,"code":e.code(),"message":e.public_message()}) };
                tokio::select! { _ = revocations.changed() => break, _ = media_revoked(media_revocations) => break, result = socket.send(Message::Text(response.to_string().into())) => if result.is_err() { break; } }
            }
        }
    }
}
