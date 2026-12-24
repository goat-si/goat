//! Tightly scoped 13-route paired-phone device-preview sub-router (`P0-13`, Build 19 `P0-C7`).
//!
//! Proxies ONLY the 13 mobile-safe device-preview routes (9 original HTTP routes +
//! `POST /api/device/input`, `POST /api/device/close` limited to one thread and one local device
//! (phone_device_preview_close.rs), `GET /api/device-hub/vendor/serve-emu/ws`, `GET /ws/device-stream`)
//! to this running host's verified loopback HTTP/WS server (`127.0.0.1:<port>` with internal
//! `ui_token` Bearer auth) or fenced `WsHost::command(DeviceSettings::PhoneInput)`. Desktop-only
//! routes (`/api/device/{configure,open,erase,detail,events,pause,resume,adb/*,android/*}`,
//! `/api/device/physical-ios/{agent-token,input-ticket,{udid}/{stream.hevc,input,control-mode,...}}`,
//! `/api/device-hub/ticket`, `/api/device-hub/vendor/serve-sim/helper/ws`, `/api/device-hub/{*other}`)
//! are never mounted here and stay 404.
//!
//! Security invariants:
//! - Mounted behind `require_paired_phone` AND `require_owner_phone_device_preview_access`:
//!   strictly rejects any `Origin` header, `TemporaryWeb`, unlisted `account_verified` browsers,
//!   non-owner phones, and pairings lacking `orchestration:operate`.
//! - Fail-closed `remoteLiveAccess.devices` gate: refuses with 403 when `host.live_access()` is
//!   absent or below the required mode (`View` vs `Control`), verifying `LiveAccessTicket` BOTH
//!   immediately before sending upstream AND immediately after reading the upstream body.
//! - Structured `PhoneDeviceListRequest` (`deny_unknown_fields`) forbids `updateTool` (403).
//! - Strict UDID and query parameter allowlists; zero raw query forwarding.
//! - Strict 502 on truncated, errored, or oversized upstream reads; every response carries
//!   `Cache-Control: no-store`, `Pragma: no-cache`, `X-Content-Type-Options: nosniff`, and zero CORS.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, ORIGIN, PRAGMA};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use goat2_contracts::{LiveAccessMode, LiveAccessSurface, PhoneTrustLevel};
use goat2_host_kit::live_access::{LiveAccessDenied, LiveAccessTicket};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::account_http::read_bounded_body;
use crate::api::WsHost;
use crate::ws::phone::{PhoneAddr, PhoneAuth, PhoneDeliveryClient, live_host_bound_port};

#[path = "phone_device_preview_close.rs"]
mod close;
#[path = "phone_device_preview_input.rs"]
mod input;
#[path = "phone_device_preview_ws_codec.rs"]
mod ws_codec;
#[path = "phone_device_preview_ws.rs"]
mod ws_proxy;

const MAX_LIST_BODY_BYTES: usize = 16 * 1024;
const MAX_SHUTDOWN_BODY_BYTES: usize = 16 * 1024;
pub(super) const MAX_ACTION_BODY_BYTES: usize = 64 * 1024;
pub(super) const MAX_JSON_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCREENSHOT_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const UPSTREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(super) struct PhoneDevicePreviewState {
    pub(super) host: Arc<dyn WsHost>,
    pub(super) auth: PhoneAuth,
    data_dir: Option<PathBuf>,
    bound_port: Option<u16>,
    pub(super) http: reqwest::Client,
    pub(super) ws_slots: Arc<tokio::sync::Semaphore>,
}

fn build_loopback_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .tcp_nodelay(true)
        .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
        .timeout(UPSTREAM_REQUEST_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Builds the tightly scoped 13-route paired-phone device-preview sub-router.
pub(super) fn router(
    host: Arc<dyn WsHost>,
    auth: PhoneAuth,
    data_dir: Option<PathBuf>,
    bound_port: Option<u16>,
) -> Router {
    let state = PhoneDevicePreviewState {
        host,
        auth: auth.clone(),
        data_dir,
        bound_port: bound_port.filter(|&port| port != 0),
        http: build_loopback_client(),
        ws_slots: Arc::new(tokio::sync::Semaphore::new(
            ws_proxy::MAX_DEVICE_PREVIEW_WS_SESSIONS,
        )),
    };
    Router::new()
        .route("/api/device/state", get(get_state))
        .route("/api/device/list", post(post_list))
        .route("/api/device/action", post(post_action))
        .route("/api/device/input", post(input::post_input))
        .route("/api/device/close", post(close::post_close))
        .route("/api/device/shutdown", post(post_shutdown))
        .route("/ws/device-stream", get(ws_proxy::get_device_stream))
        .route(
            "/api/device/physical-ios/devices",
            get(get_physical_ios_devices),
        )
        .route(
            "/api/device/physical-ios/{udid}/screenshot",
            get(get_physical_ios_screenshot),
        )
        .route(
            "/api/device/physical-ios/{udid}/act",
            post(post_physical_ios_act),
        )
        .route(
            "/api/device-hub/vendor/serve-sim/api/screenshot",
            get(get_serve_sim_screenshot),
        )
        .route(
            "/api/device-hub/vendor/serve-emu/api/screenshot",
            get(get_serve_emu_screenshot),
        )
        .route(
            "/api/device-hub/vendor/serve-emu/ws",
            get(ws_proxy::get_serve_emu_ws),
        )
        .with_state(state)
        .route_layer(axum::middleware::from_fn_with_state(
            auth,
            require_owner_phone_device_preview_access,
        ))
}

pub(super) fn attach_security_headers(resp: &mut Response) {
    let headers = resp.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
}

pub(super) fn error_json(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let mut resp = (
        status,
        axum::Json(json!({
            "ok": false,
            "code": code,
            "reason": code,
            "message": message.into(),
        })),
    )
        .into_response();
    attach_security_headers(&mut resp);
    resp
}

fn live_access_denied_response(denied: LiveAccessDenied) -> Response {
    error_json(StatusCode::FORBIDDEN, denied.reason(), denied.message())
}

pub(super) fn owner_device_preview_admitted(
    auth: &PhoneAuth,
    delivery: &PhoneDeliveryClient,
) -> bool {
    if auth.gate.is_closed() {
        return false;
    }
    let PhoneDeliveryClient::Client(client) = delivery else {
        return false;
    };
    if client.account_verified {
        return false;
    }
    auth.phones
        .session_grant(&client.id, &client.noise_pub)
        .is_some_and(|(trust_level, scopes)| {
            trust_level == PhoneTrustLevel::Owner
                && scopes.iter().any(|s| s == "orchestration:operate")
        })
}

/// Middleware enforcing Origin rejection + listed `Owner` phone with `orchestration:operate`.
async fn require_owner_phone_device_preview_access(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if req.headers().contains_key(ORIGIN) {
        return error_json(
            StatusCode::FORBIDDEN,
            "forbidden_origin",
            "Browser Origin header is not allowed on phone device routes.",
        );
    }
    let allowed = req
        .extensions()
        .get::<axum::extract::ConnectInfo<PhoneAddr>>()
        .is_some_and(|axum::extract::ConnectInfo(PhoneAddr(delivery))| {
            owner_device_preview_admitted(&auth, delivery)
        });
    if !allowed {
        return error_json(
            StatusCode::FORBIDDEN,
            "owner_phone_device_preview_required",
            "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
        );
    }
    next.run(req).await
}

/// Fail-closed admission against `remoteLiveAccess.devices`.
pub(super) fn admit_device_live_access(
    host: &dyn WsHost,
    need: LiveAccessMode,
) -> Result<LiveAccessTicket, Box<Response>> {
    let Some(fence) = host.live_access() else {
        return Err(Box::new(error_json(
            StatusCode::FORBIDDEN,
            "live_access_off",
            "This machine does not share live access to devices with other devices.",
        )));
    };
    fence
        .admit(LiveAccessSurface::Devices, need)
        .map_err(|denied| Box::new(live_access_denied_response(denied)))
}

pub(super) fn check_ticket(ticket: &LiveAccessTicket) -> Result<(), Box<Response>> {
    ticket
        .check()
        .map_err(|denied| Box::new(live_access_denied_response(denied)))
}

pub(super) fn reject_any_query(query: Option<&str>) -> Result<(), Box<Response>> {
    if query.is_some_and(|q| !q.is_empty()) {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Query parameters are not allowed on this device endpoint.",
        )));
    }
    Ok(())
}

fn validate_physical_ios_udid(raw: &str) -> Result<String, Box<Response>> {
    if raw.is_empty()
        || raw.len() > 64
        || !raw.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        || !raw.bytes().any(|b| b.is_ascii_hexdigit())
    {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_udid",
            "Invalid physical iOS device UDID.",
        )));
    }
    Ok(raw.to_ascii_uppercase())
}

pub(super) fn is_valid_hub_device_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && !raw.contains("..")
        && !raw.starts_with('.')
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

pub(super) fn is_valid_retry_host_id(raw: &str) -> bool {
    raw == "local"
}

fn validate_hub_screenshot_query(raw_query: Option<&str>) -> Result<String, Box<Response>> {
    let Some(raw) = raw_query.filter(|q| !q.is_empty()) else {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Missing required device query parameter.",
        )));
    };
    let mut device: Option<String> = None;
    let mut host_id: Option<String> = None;
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "device" => {
                if device.is_some() || !is_valid_hub_device_id(v.as_ref()) {
                    return Err(Box::new(error_json(
                        StatusCode::BAD_REQUEST,
                        "invalid_query",
                        "Invalid device query parameter.",
                    )));
                }
                device = Some(v.into_owned());
            }
            "hostId" => {
                if host_id.is_some() || v.as_ref() != "local" {
                    return Err(Box::new(error_json(
                        StatusCode::BAD_REQUEST,
                        "invalid_query",
                        "Only hostId=local is allowed on phone device preview.",
                    )));
                }
                host_id = Some(v.into_owned());
            }
            _ => {
                return Err(Box::new(error_json(
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "Unsupported query parameter on phone device preview.",
                )));
            }
        }
    }
    let Some(device) = device else {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Missing required device query parameter.",
        )));
    };
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("device", &device);
    if let Some(host_id) = host_id {
        serializer.append_pair("hostId", &host_id);
    }
    Ok(serializer.finish())
}

pub(super) fn resolve_loopback_target(
    state: &PhoneDevicePreviewState,
) -> Result<(u16, String), Box<Response>> {
    let ui_token = state.host.ui_token();
    if ui_token.is_empty() {
        return Err(Box::new(error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "device_host_unavailable",
            "Local host loopback endpoint is unavailable.",
        )));
    }
    let port = state
        .bound_port
        .or_else(|| {
            state
                .data_dir
                .as_deref()
                .and_then(|dir| live_host_bound_port(dir, &ui_token))
        })
        .filter(|&port| port != 0)
        .ok_or_else(|| {
            Box::new(error_json(
                StatusCode::SERVICE_UNAVAILABLE,
                "device_host_unavailable",
                "Local host loopback endpoint is unavailable.",
            ))
        })?;
    Ok((port, ui_token))
}

pub(super) async fn read_validated_json_body(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
) -> Result<Vec<u8>, Box<Response>> {
    let bytes = read_bounded_body(headers, body, max_bytes)
        .await
        .map_err(|_| {
            Box::new(error_json(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Device request payload exceeds size limit.",
            ))
        })?;
    if bytes.is_empty() {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Device request body must be valid JSON.",
        )));
    }
    if serde_json::from_slice::<serde_json::Value>(&bytes).is_err() {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Device request body must be valid JSON.",
        )));
    }
    Ok(bytes.to_vec())
}

pub(super) async fn proxy_loopback(
    state: &PhoneDevicePreviewState,
    client: &PhoneDeliveryClient,
    ticket: &LiveAccessTicket,
    method: Method,
    path_and_query: &str,
    json_body: Option<Vec<u8>>,
    max_response_bytes: usize,
) -> Response {
    if !owner_device_preview_admitted(&state.auth, client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "owner_phone_device_preview_required",
            "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
        );
    }
    if let Err(resp) = check_ticket(ticket) {
        return *resp;
    }
    let (port, ui_token) = match resolve_loopback_target(state) {
        Ok(target) => target,
        Err(resp) => return *resp,
    };
    let url = format!("http://127.0.0.1:{port}{path_and_query}");
    let mut req = state
        .http
        .request(method, url)
        .header(AUTHORIZATION, format!("Bearer {ui_token}"));
    if let Some(body) = json_body {
        req = req.header(CONTENT_TYPE, "application/json").body(body);
    }
    // Pre-send ticket and live-pairing check right before hitting loopback upstream.
    if !owner_device_preview_admitted(&state.auth, client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "owner_phone_device_preview_required",
            "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
        );
    }
    if let Err(resp) = check_ticket(ticket) {
        return *resp;
    }
    let mut upstream = match req.send().await {
        Ok(resp) => resp,
        Err(_) => {
            return error_json(
                StatusCode::BAD_GATEWAY,
                "upstream_unreachable",
                "Failed to reach local device endpoint.",
            );
        }
    };
    let status = upstream.status();
    let content_type = upstream.headers().get(CONTENT_TYPE).cloned();
    let expected_len = upstream.content_length();
    if expected_len.is_some_and(|len| len > max_response_bytes as u64) {
        return error_json(
            StatusCode::BAD_GATEWAY,
            "upstream_response_too_large",
            "Upstream device response exceeded size limit.",
        );
    }
    let initial_cap = expected_len
        .and_then(|len| usize::try_from(len).ok())
        .unwrap_or(0)
        .min(64 * 1024);
    let mut out = Vec::with_capacity(initial_cap);
    loop {
        match upstream.chunk().await {
            Ok(Some(chunk)) => {
                if out.len().saturating_add(chunk.len()) > max_response_bytes {
                    return error_json(
                        StatusCode::BAD_GATEWAY,
                        "upstream_response_too_large",
                        "Upstream device response exceeded size limit.",
                    );
                }
                out.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => {
                return error_json(
                    StatusCode::BAD_GATEWAY,
                    "upstream_read_truncated",
                    "Upstream device response was truncated.",
                );
            }
        }
    }
    if let Some(expected) = expected_len
        && out.len() as u64 != expected
    {
        return error_json(
            StatusCode::BAD_GATEWAY,
            "upstream_read_truncated",
            "Upstream device response was truncated before Content-Length.",
        );
    }
    // Post-read ticket and live-pairing check: refuse if remoteLiveAccess.devices was lowered or
    // the phone pairing was revoked while the upstream request was in flight.
    if !owner_device_preview_admitted(&state.auth, client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "owner_phone_device_preview_required",
            "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
        );
    }
    if let Err(resp) = check_ticket(ticket) {
        return *resp;
    }
    let mut builder = Response::builder().status(status);
    if let Some(ct) = content_type {
        builder = builder.header(CONTENT_TYPE, ct);
    }
    let mut resp = builder.body(Body::from(out)).unwrap_or_else(|_| {
        error_json(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "Response build failed.",
        )
    });
    attach_security_headers(&mut resp);
    resp
}

fn deserialize_present_update_tool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let _ = serde_json::Value::deserialize(deserializer)?;
    Ok(true)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PhoneDeviceListRequest {
    #[serde(default)]
    inspect_only: bool,
    #[serde(default)]
    retry_host_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_update_tool")]
    update_tool: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ForwardDeviceListRequest {
    inspect_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_host_id: Option<String>,
}

async fn get_state(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    _headers: HeaderMap,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::GET,
        "/api/device/state",
        None,
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}

async fn post_list(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let raw = match read_bounded_body(&headers, body, MAX_LIST_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_json(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Device list request payload exceeds size limit.",
            );
        }
    };
    let parsed: PhoneDeviceListRequest = if raw.is_empty() {
        PhoneDeviceListRequest::default()
    } else {
        match serde_json::from_slice(&raw) {
            Ok(req) => req,
            Err(_) => {
                return error_json(
                    StatusCode::BAD_REQUEST,
                    "invalid_input",
                    "Invalid device list request payload.",
                );
            }
        }
    };
    if parsed.update_tool {
        return error_json(
            StatusCode::FORBIDDEN,
            "device_tool_update_forbidden",
            "Updating device host tools is desktop-only.",
        );
    }
    if let Some(ref retry_host_id) = parsed.retry_host_id
        && !is_valid_retry_host_id(retry_host_id)
    {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid retryHostId in device list request.",
        );
    }
    let forward_body = match serde_json::to_vec(&ForwardDeviceListRequest {
        inspect_only: parsed.inspect_only,
        retry_host_id: parsed.retry_host_id,
    }) {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "Failed to serialize device list request.",
            );
        }
    };
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::POST,
        "/api/device/list",
        Some(forward_body),
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}

async fn post_action(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::Control) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let bytes = match read_validated_json_body(&headers, body, MAX_ACTION_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(resp) => return *resp,
    };
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::POST,
        "/api/device/action",
        Some(bytes),
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}

async fn post_shutdown(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::Control) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let bytes = match read_validated_json_body(&headers, body, MAX_SHUTDOWN_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(resp) => return *resp,
    };
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::POST,
        "/api/device/shutdown",
        Some(bytes),
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}

async fn get_physical_ios_devices(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::GET,
        "/api/device/physical-ios/devices",
        None,
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}

async fn get_physical_ios_screenshot(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    AxumPath(udid): AxumPath<String>,
    RawQuery(query): RawQuery,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let udid = match validate_physical_ios_udid(&udid) {
        Ok(udid) => udid,
        Err(resp) => return *resp,
    };
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let path = format!("/api/device/physical-ios/{udid}/screenshot");
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::GET,
        &path,
        None,
        MAX_SCREENSHOT_RESPONSE_BYTES,
    )
    .await
}

async fn post_physical_ios_act(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    AxumPath(udid): AxumPath<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let udid = match validate_physical_ios_udid(&udid) {
        Ok(udid) => udid,
        Err(resp) => return *resp,
    };
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::Control) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let bytes = match read_validated_json_body(&headers, body, MAX_ACTION_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(resp) => return *resp,
    };
    let path = format!("/api/device/physical-ios/{udid}/act");
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::POST,
        &path,
        Some(bytes),
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}

async fn get_serve_sim_screenshot(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
) -> Response {
    let query = match validate_hub_screenshot_query(query.as_deref()) {
        Ok(query) => query,
        Err(resp) => return *resp,
    };
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let path_and_query = format!("/api/device-hub/vendor/serve-sim/api/screenshot?{query}");
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::GET,
        &path_and_query,
        None,
        MAX_SCREENSHOT_RESPONSE_BYTES,
    )
    .await
}

async fn get_serve_emu_screenshot(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
) -> Response {
    let query = match validate_hub_screenshot_query(query.as_deref()) {
        Ok(query) => query,
        Err(resp) => return *resp,
    };
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let path_and_query = format!("/api/device-hub/vendor/serve-emu/api/screenshot?{query}");
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::GET,
        &path_and_query,
        None,
        MAX_SCREENSHOT_RESPONSE_BYTES,
    )
    .await
}

#[cfg(test)]
#[path = "phone_device_preview_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "phone_device_preview_ws_tests.rs"]
mod ws_tests;

#[cfg(test)]
#[path = "phone_device_preview_ws_revocation_tests.rs"]
mod ws_revocation_tests;
