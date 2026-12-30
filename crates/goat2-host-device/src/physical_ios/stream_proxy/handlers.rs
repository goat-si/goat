//! HTTP and WebSocket route dispatcher for `/api/device/physical-ios/*`.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{
        FromRequestParts, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{
        HeaderMap, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN},
    },
    response::{IntoResponse, Response},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::super::stream_end::{StreamReport, log_stream_end};
use super::super::{
    HEVC_UNAVAILABLE, InputSource, PairWifiRequest, PhysicalIosError, PhysicalIosService,
    StopMediaOutcome, normalize_stream_format, validate_udid,
};
use super::framing::STREAM_WS_DRAIN_TIMEOUT;
use super::input_ws::{InputSocketContext, input_socket, next_input_conn_id};
use super::stream_ws::stream_socket;
use super::{
    INPUT_TICKET_TTL, PhysicalIosPrincipal, PhysicalIosProxyState, ProxyMode, authenticate,
    error_body, error_response, invalid, json_result, ws_valid,
};
use crate::device::{DeviceService, DeviceWaitAuth, proxy::preflight_response};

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
        PhysicalIosError::SidecarUnavailable(reason) if reason == HEVC_UNAVAILABLE => {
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

fn invalid_ws_upgrade_response() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"ok":false,"code":"invalid_ws_upgrade","message":"Invalid WebSocket upgrade"})),
    )
        .into_response()
}

async fn handle_input_ticket(
    state: &PhysicalIosProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    principal: &PhysicalIosPrincipal,
    body: Body,
) -> Response {
    if let Err(err) = state.ensure_enabled() {
        return error_response(&state.http_guard, headers, err);
    }
    let Some(allowed_origin) = state
        .http_guard
        .allowed_origin_header(headers)
        .and_then(|v| v.to_str().ok().map(str::to_owned))
        .and_then(|o| crate::http_guard::parse_canonical_origin(&o).ok())
    else {
        return error_response(&state.http_guard, headers, PhysicalIosError::Forbidden);
    };
    let bytes = match to_bytes(body, 64 * 1024).await {
        Ok(b) => b,
        Err(_) => return error_response(&state.http_guard, headers, invalid()),
    };
    if let Err(err) = state.recheck_principal_and_enabled(headers, query, principal) {
        return error_response(&state.http_guard, headers, err);
    }
    let input: InputTicketInput = match parse(&bytes) {
        Ok(v) => v,
        Err(e) => return error_response(&state.http_guard, headers, e),
    };
    let canonical_udid = match validate_udid(&input.udid) {
        Ok(u) => u,
        Err(e) => return error_response(&state.http_guard, headers, e),
    };
    match state.input_tickets.mint_with_options(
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
    }
}

async fn handle_agent_token(
    state: &PhysicalIosProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    principal: &PhysicalIosPrincipal,
    body: Body,
) -> Response {
    let ProxyMode::DeviceService(device_service) = &state.mode else {
        return error_response(&state.http_guard, headers, PhysicalIosError::NotFound);
    };
    if let Err(err) = state.ensure_enabled() {
        return error_response(&state.http_guard, headers, err);
    }
    let bytes = match to_bytes(body, 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return error_response(&state.http_guard, headers, invalid()),
    };
    if let Err(err) = state.recheck_principal_and_enabled(headers, query, principal) {
        return error_response(&state.http_guard, headers, err);
    }
    let input: AgentTokenInput = if bytes.is_empty() {
        AgentTokenInput::default()
    } else {
        match parse(&bytes) {
            Ok(v) => v,
            Err(e) => return error_response(&state.http_guard, headers, e),
        }
    };
    match device_service.issue_physical_ios_agent_token(input.project_id.as_deref()) {
        Ok(token) => {
            Json(json!({"ok": true, "token": token, "projectId": input.project_id})).into_response()
        }
        Err(_) => error_response(&state.http_guard, headers, PhysicalIosError::Forbidden),
    }
}

struct WsUpgradeArgs<'a> {
    headers: &'a HeaderMap,
    action: &'a str,
    id: String,
    principal: PhysicalIosPrincipal,
    source: InputSource,
    owner: String,
    allow_input_ticket: bool,
    expected_input_scope: Option<&'a str>,
    ticket_stop: Option<watch::Receiver<bool>>,
    media_revocations: Option<watch::Receiver<u64>>,
    service: Arc<PhysicalIosService>,
}

async fn handle_ws_upgrade(
    state: &PhysicalIosProxyState,
    parts: &mut axum::http::request::Parts,
    args: WsUpgradeArgs<'_>,
) -> Response {
    let WsUpgradeArgs {
        headers,
        action,
        id,
        principal,
        source,
        owner,
        allow_input_ticket,
        expected_input_scope,
        ticket_stop,
        mut media_revocations,
        service,
    } = args;
    let mut revocations = service.subscribe_device_revocations(&id);
    let agent_epoch = service.agent_revocation_epoch();
    if matches!(principal, PhysicalIosPrincipal::Agent { .. })
        && !matches!(
            authenticate(
                state,
                headers,
                parts.uri.query(),
                true,
                allow_input_ticket,
                expected_input_scope,
            ),
            Ok((ref current, _)) if current == &principal
        )
    {
        return error_response(&state.http_guard, headers, PhysicalIosError::Unauthorized);
    }
    if action == "input" {
        let policy = service.device_policy(&id);
        if policy.paused || !policy.allow_control {
            return error_response(
                &state.http_guard,
                headers,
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
        let format = match normalize_stream_format(stream_format_query(parts.uri.query())) {
            Ok(format) => format,
            Err(e) => return error_response(&state.http_guard, headers, e),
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
                    return error_response(&state.http_guard, headers, e);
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
    let upgrade = match WebSocketUpgrade::from_request_parts(parts, state).await {
        Ok(v) => v,
        Err(_) => return invalid_ws_upgrade_response(),
    };
    if revocations.has_changed().unwrap_or(true)
        || media_revocations
            .as_ref()
            .is_some_and(|rx| rx.has_changed().unwrap_or(true))
        || state.ensure_enabled().is_err()
        || ticket_stop.as_ref().is_some_and(|rx| *rx.borrow())
    {
        return error_response(&state.http_guard, headers, PhysicalIosError::Forbidden);
    }
    upgrade.on_upgrade(move |socket| async move {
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
            let conn_id = next_input_conn_id();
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
    })
}

struct DeviceActionArgs<'a> {
    action: &'a str,
    method: &'a Method,
    id: &'a str,
    source: InputSource,
    owner: &'a str,
    agent_epoch: u64,
    bytes: &'a [u8],
}

async fn handle_device_action(
    state: &PhysicalIosProxyState,
    service: &Arc<PhysicalIosService>,
    args: DeviceActionArgs<'_>,
) -> Result<Value, PhysicalIosError> {
    let DeviceActionArgs {
        action,
        method,
        id,
        source,
        owner,
        agent_epoch,
        bytes,
    } = args;
    match action {
        "observe" => match parse(bytes) {
            Ok(v) if source == InputSource::Agent => {
                service.observe_for_agent(id, v).await.map(|x| json!(x))
            }
            Ok(v) => service.observe(id, v).await.map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "act" => match parse(bytes) {
            Ok(v) if source == InputSource::Operator => {
                service.operator_action(id, v).await.map(|x| json!(x))
            }
            Ok(v) => service
                .execute_action_with_agent_epoch(id, owner, v, agent_epoch)
                .await
                .map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "wait-stable" => match parse(bytes) {
            Ok(v) => service.wait_stable(id, v).await.map(|x| json!(x)),
            Err(e) => Err(e),
        },
        "wait-auth" => match parse(bytes) {
            Ok(v) => {
                let raw_meta = serde_json::from_slice::<Value>(bytes).ok();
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
                            id,
                            Some(DeviceWaitAuth::new(reason, thread_id)),
                        );
                        Some(WaitAuthGuard {
                            service: svc.as_ref(),
                            udid: id.to_owned(),
                        })
                    }
                    ProxyMode::Standalone { .. } => None,
                };
                service.wait_auth(id, v).await.map(|x| json!(x))
            }
            Err(e) => Err(e),
        },
        "apps" => service
            .list_apps(id)
            .await
            .map(|x| json!({"ok":true,"apps":x})),
        "icons" => service
            .springboard_icons(id)
            .await
            .map(|x| json!({"ok":true,"icons":x})),
        "control-lock" if *method == Method::POST => parse::<LockInput>(bytes)
            .and_then(|v| {
                service.acquire_control_lock_with_agent_epoch(id, owner, v.ttl_secs, agent_epoch)
            })
            .map(|x| json!({"ok":true,"lease":x})),
        "control-lock" => parse::<ReleaseInput>(bytes)
            .and_then(|v| service.release_control_lock(id, owner, &v.lease_id))
            .map(|_| json!({"ok":true})),
        "pair-wifi" => {
            let input: PairWifiInput = if bytes.is_empty() {
                PairWifiInput::default()
            } else {
                parse(bytes)?
            };
            if input.enabled == Some(false) {
                // A person can always take the address back, on a paused phone too.
                let forgotten = match source {
                    InputSource::Operator => service.forget_tailnet_host(id).await,
                    InputSource::Agent => Ok(()),
                };
                match forgotten {
                    Ok(()) if service.device_policy(id).paused => {
                        Err(PhysicalIosError::DevicePaused)
                    }
                    done => done.map(|()| {
                        json!({"udid": id, "paired": false, "address": null, "enabled": false})
                    }),
                }
            } else if source != InputSource::Operator
                && (input.allow_tailnet
                    || input.renew_trust
                    || service.backend.pair_wifi_requests_usb_trust())
            {
                Err(PhysicalIosError::OperatorOnly)
            } else {
                let request = PairWifiRequest {
                    wifi_host: input.wifi_host,
                    allow_tailnet: input.allow_tailnet,
                    renew_trust: input.renew_trust,
                };
                service.pair_wifi_as_asked(id, &request).await.map(
                    |x| json!({"udid":x.udid,"paired":x.paired,"address":x.address,"enabled":true}),
                )
            }
        }
        "pause" => {
            let res = service.pause(id).await;
            if res.is_ok()
                && let ProxyMode::DeviceService(svc) = &state.mode
            {
                svc.update_physical_ios_policy(id, Some(true), None);
            }
            res.map(|x| {
                json!({"ok":true,"outcome":match x {
                    StopMediaOutcome::Stopped => "stopped",
                    StopMediaOutcome::TimedOut => "timed_out",
                    StopMediaOutcome::Failed(_) => "failed",
                }})
            })
        }
        "resume" => {
            let res = service.resume(id).await;
            if res.is_ok()
                && let ProxyMode::DeviceService(svc) = &state.mode
            {
                svc.resume_phone_device(id).await;
                svc.update_physical_ios_policy(id, Some(false), None);
            }
            res.map(|_| json!({"ok":true}))
        }
        "control-mode" => match parse::<ModeInput>(bytes) {
            Ok(v) => {
                // Through the device service a person's Disable is also saved (it survives restart and
                // replug, plan 2026-12-09 S12); a standalone proxy only changes the running policy.
                let res = match &state.mode {
                    ProxyMode::DeviceService(svc) => {
                        svc.set_physical_ios_control(service, id, v.allow_control)
                            .await
                    }
                    _ => service.set_control_mode(id, v.allow_control).await,
                };
                if res.is_ok()
                    && let ProxyMode::DeviceService(svc) = &state.mode
                {
                    svc.update_physical_ios_policy(id, None, Some(v.allow_control));
                }
                res.map(|_| json!({"ok":true,"allowControl":v.allow_control}))
            }
            Err(e) => Err(e),
        },
        "stop-all-streams" => service
            .stop_all_streams(id)
            .await
            .map(|_| json!({"ok":true})),
        _ => Err(PhysicalIosError::NotFound),
    }
}

pub(super) async fn dispatch(
    State(state): State<PhysicalIosProxyState>,
    req: Request<Body>,
) -> Response {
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
    if method == Method::OPTIONS {
        return preflight_response(&state.http_guard, &headers, allowed);
    }
    if !allowed.split(", ").any(|m| method.as_str() == m) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let is_ws = action == "input" || action == "stream.hevc";
    if is_ws {
        if !ws_valid(&headers) {
            return invalid_ws_upgrade_response();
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
    let operator_only = matches!(
        action,
        "resume" | "control-mode" | "agent-token" | "input-ticket"
    );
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
        return handle_input_ticket(&state, &headers, parts.uri.query(), &principal, body).await;
    }
    if action == "agent-token" {
        return handle_agent_token(&state, &headers, parts.uri.query(), &principal, body).await;
    }
    let source = match &principal {
        PhysicalIosPrincipal::Agent { .. } => InputSource::Agent,
        PhysicalIosPrincipal::Operator | PhysicalIosPrincipal::MediaTicket { .. } => {
            InputSource::Operator
        }
    };
    let owner = match &principal {
        PhysicalIosPrincipal::Operator => "operator",
        PhysicalIosPrincipal::Agent { owner } | PhysicalIosPrincipal::MediaTicket { owner } => {
            owner
        }
    }
    .to_owned();
    let id = if action == "devices" {
        String::new()
    } else {
        match validate_udid(id) {
            Ok(id) => id,
            Err(e) => return error_response(&state.http_guard, &headers, e),
        }
    };
    let media_revocations = match &state.mode {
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
        return handle_ws_upgrade(
            &state,
            &mut parts,
            WsUpgradeArgs {
                headers: &headers,
                action,
                id,
                principal,
                source,
                owner,
                allow_input_ticket,
                expected_input_scope: expected_input_scope.as_deref(),
                ticket_stop,
                media_revocations,
                service,
            },
        )
        .await;
    }
    if let Err(err) = state.recheck_principal_and_enabled(&headers, parts.uri.query(), &principal) {
        return error_response(&state.http_guard, &headers, err);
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
            InputSource::Operator => service.operator_screenshot(&id).await.map(|(png, _)| png),
            InputSource::Agent => service.screenshot_png(&id).await,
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
    if let Err(err) = state.recheck_principal_and_enabled(&headers, parts.uri.query(), &principal) {
        return error_response(&state.http_guard, &headers, err);
    }
    let result = handle_device_action(
        &state,
        &service,
        DeviceActionArgs {
            action,
            method: &method,
            id: &id,
            source,
            owner: &owner,
            agent_epoch,
            bytes: &bytes,
        },
    )
    .await;
    // Pause, resume and control-mode flip the policy before they can fail part-way (revocation,
    // HID release), so publish the authoritative policy to /api/device/state and SSE either way.
    if matches!(action, "pause" | "resume" | "control-mode")
        && let ProxyMode::DeviceService(device_service) = &state.mode
    {
        device_service.sync_physical_ios_policy(&service, &id);
    }
    json_result(result, &state.http_guard, &headers)
}
