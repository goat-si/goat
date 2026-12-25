//! Authenticated `/api/device/*` control-plane routes, SSE state stream, and `MediaTicketStore`.
//!
//! Mounts `/api/device-hub/{*path}` reverse proxy from `hub_proxy.rs`.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, AUTHORIZATION, CACHE_CONTROL, ORIGIN, PRAGMA, VARY,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;

use crate::http_guard::{HttpGuard, constant_time_token_eq};

use super::hub_proxy::proxy_device_hub;
#[cfg(test)]
pub(crate) use super::media_tickets::MAX_MEDIA_TICKETS;
pub use super::media_tickets::{MediaTicketStore, MintedMediaTicket, TicketUse, VerifiedMediaAuth};
use super::mjpeg::WebRtcPeerRegistry;
use super::toolchain::DeviceToolKind;
use super::{
    DeviceActionInput, DeviceCloseInput, DeviceConfigureInput, DeviceError, DeviceOpenInput,
    DevicePlatform, DeviceService,
};

const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(25);

/// Device support turned off or the host shutting down (`DeviceService::configure` / `shutdown_all`, from any caller)
/// revokes every media and physical-iOS input ticket, so ticket streams, including the locally generated SSE and
/// `/input` WebSockets, end like bearer streams do (GOAT 1 ends media sockets on access denial:
/// `SessionSocketLifetime.ts` `watch`).
fn revoke_tickets_when_media_stops(state: &ProxyState) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        tracing::warn!(
            "device media router built outside a Tokio runtime; device disable will not revoke media tickets"
        );
        return;
    };
    let mut revocations = state.service.media_revocation_watch();
    let tickets = state.tickets.clone();
    let input_tickets = state.input_tickets.clone();
    handle.spawn(async move {
        while revocations.changed().await.is_ok() {
            tickets.revoke_all();
            input_tickets.revoke_all();
        }
    });
}

pub(crate) const DEFAULT_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
pub(crate) const DEFAULT_WS_PONG_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(crate) struct ProxyState {
    pub(crate) serve_emu_idle: super::serve_emu_idle::ServeEmuViewerTracker,
    pub(crate) adb_rate_limiter: super::android_routes::AdbRateLimiter,
    pub(crate) android_identity: super::android_routes::AndroidIdentityLookup,
    pub(crate) service: Arc<DeviceService>,
    pub(crate) http_guard: HttpGuard,
    pub(crate) tickets: MediaTicketStore,
    pub(crate) input_tickets: MediaTicketStore,
    pub(crate) peers: WebRtcPeerRegistry,
    pub(crate) http: reqwest::Client,
    pub(crate) ws_ping_interval: Duration,
    pub(crate) ws_pong_timeout: Duration,
}

pub(crate) fn build_hub_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .tcp_nodelay(true)
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(16)
        .build()
        .expect("build device hub HTTP client")
}

/// Build the Axum router serving `/api/device/*`, `/api/device-hub/ticket`, and `/api/device-hub/{*path}`.
pub fn router(service: Arc<DeviceService>, http_guard: HttpGuard) -> Router {
    let state = ProxyState {
        serve_emu_idle: Default::default(),
        adb_rate_limiter: Default::default(),
        android_identity: Default::default(),
        service,
        http_guard,
        tickets: MediaTicketStore::default(),
        input_tickets: MediaTicketStore::new(crate::physical_ios::INPUT_TICKET_TTL),
        peers: WebRtcPeerRegistry::new(),
        http: build_hub_http_client(),
        ws_ping_interval: DEFAULT_WS_PING_INTERVAL,
        ws_pong_timeout: DEFAULT_WS_PONG_TIMEOUT,
    };
    router_with_state(state)
}

pub(crate) fn router_with_state(state: ProxyState) -> Router {
    revoke_tickets_when_media_stops(&state);
    let physical_ios_state =
        crate::physical_ios::PhysicalIosProxyState::from_device_service_with_input_tickets(
            state.service.clone(),
            state.http_guard.clone(),
            state.tickets.clone(),
            state.input_tickets.clone(),
        );
    let router = Router::new();
    #[cfg(feature = "native-rust-ios")]
    let router = router
        .route(
            super::ANDROID_BRIDGE_PATH,
            get(super::android_bridge_http::get_direct_bridge),
        )
        .route(
            "/api/device/android/bridge/pair",
            post(super::android_bridge_http::post_pair)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/android/bridge/unpair",
            post(super::android_bridge_http::post_unpair)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        );
    router
        .route("/api/device/state", get(get_state).options(preflight_get))
        .route("/api/device/events", get(sse_events).options(preflight_get))
        .route("/api/device/list", post(post_list).options(preflight_post))
        .route(
            "/api/device/adb/pair",
            post(super::android_routes::post_adb_pair)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/adb/connect",
            post(super::android_routes::post_adb_connect)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/adb/disconnect",
            post(super::android_routes::post_adb_disconnect)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/android/resume",
            post(super::android_routes::post_android_resume)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/android/control-mode",
            post(super::android_routes::post_android_control_mode)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/pause",
            post(post_pause)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/resume",
            post(post_resume)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/configure",
            post(post_configure).options(preflight_post),
        )
        .route("/api/device/open", post(post_open).options(preflight_post))
        .route(
            "/api/device/close",
            post(post_close).options(preflight_post),
        )
        .route(
            "/api/device/shutdown",
            post(post_shutdown).options(preflight_post),
        )
        .route(
            "/api/device/erase",
            post(post_erase).options(preflight_post),
        )
        .route(
            "/api/device/detail",
            post(post_detail).options(preflight_post),
        )
        .route(
            "/api/device/action",
            post(post_action).options(preflight_post),
        )
        .route(
            "/api/device-hub/ticket",
            post(post_ticket).options(preflight_post),
        )
        .route("/api/device-hub/{*path}", any(proxy_device_hub))
        .with_state(state)
        .merge(crate::physical_ios::router(physical_ios_state))
}

pub(crate) fn attach_origin_cors(guard: &HttpGuard, headers: &HeaderMap, response: &mut Response) {
    if let Some(origin) = guard.allowed_origin_header(headers) {
        let h = response.headers_mut();
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        h.insert(VARY, HeaderValue::from_static("Origin"));
    }
}

pub(crate) fn attach_no_store(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
}

pub(crate) fn preflight_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    allow_methods: &'static str,
) -> Response {
    if headers.contains_key(ORIGIN) && guard.allowed_origin_header(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_no_store(response.headers_mut());
    attach_origin_cors(guard, headers, &mut response);
    let h = response.headers_mut();
    h.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allow_methods),
    );
    h.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    h.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    response
}

async fn preflight_get(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    preflight_response(&state.http_guard, &headers, "GET, OPTIONS")
}

pub(crate) async fn preflight_post(
    State(state): State<ProxyState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "POST, OPTIONS")
}

pub(crate) fn is_bearer_authorized(service: &DeviceService, headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|tok| constant_time_token_eq(tok, service.ui_token()))
}

pub(crate) fn authenticate_media_or_bearer(
    state: &ProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    require_origin: bool,
    ticket_use: TicketUse,
) -> Option<VerifiedMediaAuth> {
    if is_bearer_authorized(&state.service, headers) {
        return Some(VerifiedMediaAuth {
            owner: "bearer".to_owned(),
            stop_rx: state.service.media_stop_watch(),
            close_only: false,
        });
    }
    let ws_ticket = query.and_then(|q| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == "wsTicket")
            .map(|(_, v)| v.into_owned())
    })?;
    let presented_origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
    state.tickets.verify_for(
        &ws_ticket,
        presented_origin,
        require_origin,
        Instant::now(),
        ticket_use,
    )
}

pub(crate) fn json_ok<T: Serialize>(guard: &HttpGuard, headers: &HeaderMap, body: T) -> Response {
    let mut resp = (StatusCode::OK, Json(body)).into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

pub(crate) fn text_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    status: StatusCode,
    msg: &'static str,
) -> Response {
    let mut resp = (status, msg).into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

pub(crate) fn unauthorized_response(guard: &HttpGuard, headers: &HeaderMap) -> Response {
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "ok": false, "code": "unauthorized", "message": "Unauthorized" })),
    )
        .into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

pub(crate) fn device_error_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    err: DeviceError,
) -> Response {
    let status = match err.code {
        "device_not_found" => StatusCode::NOT_FOUND,
        "device_host_unavailable" | "device_platform_unavailable" => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        "invalid_input" | "device_action_unavailable" => StatusCode::BAD_REQUEST,
        _ => StatusCode::BAD_GATEWAY,
    };
    let mut resp = (
        status,
        Json(json!({
            "ok": false,
            "code": err.code,
            "reason": err.reason,
            "message": err.message,
            "retryable": err.retryable,
        })),
    )
        .into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

async fn get_state(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    json_ok(&state.http_guard, &headers, state.service.state().await)
}

async fn sse_events(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    let Some(auth) =
        authenticate_media_or_bearer(&state, &headers, uri.query(), false, TicketUse::Admit)
    else {
        return unauthorized_response(&state.http_guard, &headers);
    };
    let mut rx = state.service.subscribe();
    let initial = state.service.state().await;
    let mut stop_rx = auth.stop_rx;

    let (tx, stream_rx) = mpsc::channel::<Event>(32);
    tokio::spawn(async move {
        if let Ok(data) = serde_json::to_string(&initial)
            && tx
                .send(Event::default().event("state").data(data))
                .await
                .is_err()
        {
            return;
        }
        loop {
            tokio::select! {
                // A client that disconnects while no state changes must still release its stop receiver.
                () = tx.closed() => break,
                changed = stop_rx.changed() => {
                    if changed.is_err() || *stop_rx.borrow() { break; }
                }
                msg = rx.recv() => {
                    match msg {
                        Ok(next_state) => {
                            if let Ok(data) = serde_json::to_string(&next_state)
                                && tx.send(Event::default().event("state").data(data)).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let resync = state.service.state().await;
                            if let Ok(data) = serde_json::to_string(&resync)
                                && tx.send(Event::default().event("state").data(data)).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let event_stream = stream::unfold(stream_rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|evt| (Ok::<Event, Infallible>(evt), rx))
    });
    let mut resp = Sse::new(event_stream)
        .keep_alive(KeepAlive::new().interval(SSE_KEEPALIVE_INTERVAL))
        .into_response();
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-transform"),
    );
    resp
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListRequestBody {
    #[serde(default)]
    inspect_only: bool,
    #[serde(default)]
    retry_host_id: Option<String>,
    #[serde(default)]
    update_tool: Option<DeviceToolKind>,
}

async fn post_list(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Option<Json<ListRequestBody>>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let res = if let Some(tool) = req.update_tool {
        state.service.update_tool(tool).await
    } else {
        state
            .service
            .list(req.inspect_only, req.retry_host_id.as_deref())
            .await
    };
    match res {
        Ok(s) => json_ok(&state.http_guard, &headers, s),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ConfigureRequestBody {
    enabled: Option<bool>,
    enable_device_support: Option<bool>,
    agent_access_enabled: Option<bool>,
    enable_agent_device_access: Option<bool>,
    onboarding_completed: Option<bool>,
    device_onboarding_completed: Option<bool>,
    block_sensitive_apps: Option<bool>,
    phone_secure_screen_curtain: Option<bool>,
    protected_apps: Option<goat2_contracts::PhoneProtectedApps>,
    project_agent_access: Option<std::collections::BTreeMap<String, Option<bool>>>,
    /// Agents on other machines may use this machine's physical phones (local UI only: the remote
    /// `device_settings` configure has no such field).
    remote_agent_physical_devices: Option<bool>,
}

async fn post_configure(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(body): Json<ConfigureRequestBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    let input = DeviceConfigureInput {
        enabled: body.enable_device_support.or(body.enabled),
        agent_access_enabled: body
            .enable_agent_device_access
            .or(body.agent_access_enabled),
        onboarding_completed: body
            .onboarding_completed
            .or(body.device_onboarding_completed),
        block_sensitive_apps: body.block_sensitive_apps,
        phone_secure_screen_curtain: body.phone_secure_screen_curtain,
        protected_apps: body.protected_apps,
        project_agent_access: body.project_agent_access,
    };
    if let Err(err) = state.service.check_configure(&input) {
        return device_error_response(&state.http_guard, &headers, err);
    }
    if let Some(allowed) = body.remote_agent_physical_devices
        && let Err(err) = state
            .service
            .set_remote_agent_physical_devices(allowed)
            .await
    {
        return device_error_response(&state.http_guard, &headers, err);
    }
    if input.enabled == Some(false) {
        state.tickets.revoke_all();
        state.input_tickets.revoke_all();
    }
    match state.service.configure(input).await {
        Ok(s) => json_ok(&state.http_guard, &headers, s),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_open(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceOpenInput>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state.service.open(input).await {
        Ok(session) => json_ok(&state.http_guard, &headers, session),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DevicePauseResumeRequest {
    device_id: String,
    #[serde(default)]
    host_id: Option<String>,
}

async fn post_pause(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    if headers.contains_key(ORIGIN) && state.http_guard.allowed_origin_header(&headers).is_none() {
        return text_response(
            &state.http_guard,
            &headers,
            StatusCode::FORBIDDEN,
            "Forbidden origin",
        );
    }
    let Ok(req) = serde_json::from_slice::<DevicePauseResumeRequest>(&body) else {
        return device_error_response(
            &state.http_guard,
            &headers,
            DeviceError::invalid_input("Invalid device pause request payload."),
        );
    };
    let device_id = req.device_id.trim();
    if device_id.is_empty() {
        return device_error_response(
            &state.http_guard,
            &headers,
            DeviceError::invalid_input("Device ID is required."),
        );
    }
    match state
        .service
        .pause_device(req.host_id.as_deref(), device_id)
        .await
    {
        Ok(s) => json_ok(&state.http_guard, &headers, s),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_resume(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    if headers.contains_key(ORIGIN) && state.http_guard.allowed_origin_header(&headers).is_none() {
        return text_response(
            &state.http_guard,
            &headers,
            StatusCode::FORBIDDEN,
            "Forbidden origin",
        );
    }
    let Ok(req) = serde_json::from_slice::<DevicePauseResumeRequest>(&body) else {
        return device_error_response(
            &state.http_guard,
            &headers,
            DeviceError::invalid_input("Invalid device resume request payload."),
        );
    };
    let device_id = req.device_id.trim();
    if device_id.is_empty() {
        return device_error_response(
            &state.http_guard,
            &headers,
            DeviceError::invalid_input("Device ID is required."),
        );
    }
    match state
        .service
        .resume_device(req.host_id.as_deref(), device_id)
        .await
    {
        Ok(s) => json_ok(&state.http_guard, &headers, s),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_close(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceCloseInput>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state.service.close(input).await {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceTargetBody {
    #[serde(default)]
    host_id: Option<String>,
    device_id: String,
    #[serde(default)]
    #[allow(dead_code)]
    platform: Option<DevicePlatform>,
}

async fn post_shutdown(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceTargetBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state
        .service
        .shutdown_device_explicit(input.host_id.as_deref(), &input.device_id)
        .await
    {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_erase(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceTargetBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state
        .service
        .erase_device(input.host_id.as_deref(), &input.device_id)
        .await
    {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_detail(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceTargetBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state
        .service
        .detail(input.host_id.as_deref(), &input.device_id)
        .await
    {
        Ok(detail) => json_ok(&state.http_guard, &headers, detail),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_action(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceActionInput>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state.service.run_action(input).await {
        Ok(detail) => json_ok(&state.http_guard, &headers, detail),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_ticket(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    let origin = if headers.contains_key(ORIGIN) {
        let Some(allowed) = state.http_guard.allowed_origin_header(&headers) else {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "code": "invalid_origin" })),
            )
                .into_response();
        };
        allowed
            .to_str()
            .ok()
            .and_then(|o| crate::http_guard::parse_canonical_origin(o).ok())
    } else {
        None
    };

    match state.tickets.mint(origin) {
        Ok(minted) => json_ok(&state.http_guard, &headers, minted),
        Err(status) => {
            let mut resp = (
                status,
                Json(json!({ "ok": false, "code": "ticket_failed" })),
            )
                .into_response();
            attach_no_store(resp.headers_mut());
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            resp
        }
    }
}
