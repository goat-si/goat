//! Authenticated paired-phone WebSocket endpoints for live simulator/emulator device preview:
//! - `GET /ws/device-stream`: unified text-JSON live stream & input bridge (compatible with
//!   `PenTransportManager`'s non-speech text-only sockets) translating to loopback `serve-sim`
//!   tagged binary (`0x03`/`0x04`/`0x06`/`0x07`, `0x82`/`0x83`) or `serve-emu` text-JSON.
//! - `GET /api/device-hub/vendor/serve-emu/ws`: tightly allowlisted text-JSON WebSocket proxy to
//!   loopback `serve-emu/ws` with live `remoteLiveAccess.devices` and pairing revocation.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message as AxumWsMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{LiveAccessMode, LiveAccessSurface};
use goat2_host_kit::live_access::{
    LiveAccessFence, LiveAccessListener, LiveAccessState, LiveAccessTicket,
};
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::ws::phone::{PhoneAddr, PhoneDeliveryClient};

#[path = "phone_device_preview_ws_writer.rs"]
mod writer;

use self::writer::{
    ClientStopKind, DeviceStreamWriter, LatestDeviceFrame, PendingInputSequence, flush_held_inputs,
    flush_pending_sequence_releases, is_raw_image_bytes, is_text_video_frame,
    send_unauthorized_and_close, track_serve_emu_touch,
};
use super::input::DeviceInputPlatform;
use super::ws_codec::{
    HeldInputState, MAX_WS_CLIENT_FRAME_BYTES, encode_unified_client_message, is_release_frame,
    translate_upstream_binary, translate_upstream_text, validate_serve_emu_client_text,
};
use super::{
    PhoneDevicePreviewState, UPSTREAM_CONNECT_TIMEOUT, admit_device_live_access,
    attach_security_headers, check_ticket, error_json, is_valid_hub_device_id,
    owner_device_preview_admitted, resolve_loopback_target,
};

pub(super) const MAX_DEVICE_PREVIEW_WS_SESSIONS: usize = 8;
const MAX_WS_UPSTREAM_FRAME_BYTES: usize = 4 * 1024 * 1024;
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const WS_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const WS_PONG_TIMEOUT: Duration = Duration::from_secs(15);
const WS_KEEPALIVE_PAYLOAD: &[u8] = b"goat2-device-preview";
const RELAY_IOS_PRIME_TIMEOUT: Duration = Duration::from_secs(2);

type UpstreamWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn validate_serve_emu_ws_query(raw_query: Option<&str>) -> Result<String, Box<Response>> {
    let Some(raw) = raw_query.filter(|q| !q.is_empty()) else {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Missing required device query parameter.",
        )));
    };
    let mut device: Option<String> = None;
    let mut host_id: Option<String> = None;
    let mut video: Option<String> = None;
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
            "video" => {
                if video.is_some() || v.as_ref() != "0" {
                    return Err(Box::new(error_json(
                        StatusCode::BAD_REQUEST,
                        "invalid_query",
                        "Only video=0 is allowed on phone serve-emu input WebSocket.",
                    )));
                }
                video = Some(v.into_owned());
            }
            _ => {
                return Err(Box::new(error_json(
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "Unsupported query parameter on phone serve-emu WebSocket.",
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
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    ser.append_pair("device", &device);
    if let Some(host_id) = host_id {
        ser.append_pair("hostId", &host_id);
    }
    if let Some(video) = video {
        ser.append_pair("video", &video);
    }
    Ok(ser.finish())
}

struct DeviceStreamQuery {
    device: String,
    host_id: Option<String>,
    platform: DeviceInputPlatform,
}

fn validate_device_stream_query(
    raw_query: Option<&str>,
) -> Result<DeviceStreamQuery, Box<Response>> {
    let Some(raw) = raw_query.filter(|q| !q.is_empty()) else {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Missing required device and platform query parameters.",
        )));
    };
    let mut device: Option<String> = None;
    let mut host_id: Option<String> = None;
    let mut platform: Option<DeviceInputPlatform> = None;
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
                        "Only hostId=local is allowed on phone device stream.",
                    )));
                }
                host_id = Some(v.into_owned());
            }
            "platform" => {
                let parsed = match v.as_ref() {
                    "ios" => DeviceInputPlatform::Ios,
                    "android" => DeviceInputPlatform::Android,
                    _ => {
                        return Err(Box::new(error_json(
                            StatusCode::BAD_REQUEST,
                            "invalid_query",
                            "platform query parameter must be ios or android.",
                        )));
                    }
                };
                if platform.is_some() {
                    return Err(Box::new(error_json(
                        StatusCode::BAD_REQUEST,
                        "invalid_query",
                        "Duplicate platform query parameter.",
                    )));
                }
                platform = Some(parsed);
            }
            _ => {
                return Err(Box::new(error_json(
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "Unsupported query parameter on phone device stream.",
                )));
            }
        }
    }
    let (Some(device), Some(platform)) = (device, platform) else {
        return Err(Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Both device and platform query parameters are required.",
        )));
    };
    Ok(DeviceStreamQuery {
        device,
        host_id,
        platform,
    })
}

async fn prime_ios_simulator_helper(
    http: &reqwest::Client,
    port: u16,
    ui_token: &str,
    device: &str,
    host_id: Option<&str>,
) {
    let encoded: String = url::form_urlencoded::byte_serialize(device.as_bytes()).collect();
    let suffix = match host_id {
        Some(h) => format!("?hostId={h}"),
        None => String::new(),
    };
    let prime_url = format!(
        "http://127.0.0.1:{port}/api/device-hub/vendor/serve-sim/helper/{encoded}/stream.mjpeg{suffix}"
    );
    let _ = tokio::time::timeout(
        RELAY_IOS_PRIME_TIMEOUT,
        http.get(prime_url)
            .header(AUTHORIZATION, format!("Bearer {ui_token}"))
            .send(),
    )
    .await;
}

async fn connect_loopback_ws(
    port: u16,
    ui_token: &str,
    path_and_query: &str,
) -> Result<UpstreamWs, Box<Response>> {
    let url = format!("ws://127.0.0.1:{port}{path_and_query}");
    let mut req = url.into_client_request().map_err(|_| {
        Box::new(error_json(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "Failed to build loopback WebSocket request.",
        ))
    })?;
    let auth_header = format!("Bearer {ui_token}").parse().map_err(|_| {
        Box::new(error_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "Invalid internal bearer token.",
        ))
    })?;
    req.headers_mut().insert(AUTHORIZATION, auth_header);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_UPSTREAM_FRAME_BYTES))
        .max_frame_size(Some(MAX_WS_UPSTREAM_FRAME_BYTES));
    let (ws, _) = tokio::time::timeout(
        UPSTREAM_CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async_with_config(req, Some(config), false),
    )
    .await
    .map_err(|_| {
        Box::new(error_json(
            StatusCode::BAD_GATEWAY,
            "upstream_unreachable",
            "Timed out connecting to local device WebSocket endpoint.",
        ))
    })?
    .map_err(|_| {
        Box::new(error_json(
            StatusCode::BAD_GATEWAY,
            "upstream_unreachable",
            "Failed to connect to local device WebSocket endpoint.",
        ))
    })?;
    Ok(ws)
}

fn acquire_ws_permit(
    state: &PhoneDevicePreviewState,
) -> Result<OwnedSemaphorePermit, Box<Response>> {
    state.ws_slots.clone().try_acquire_owned().map_err(|_| {
        Box::new(error_json(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_device_streams",
            "Too many concurrent phone device preview WebSocket streams.",
        ))
    })
}

async fn send_client_bounded(
    client_tx: &mut futures_util::stream::SplitSink<WebSocket, AxumWsMsg>,
    msg: AxumWsMsg,
    timeout: Duration,
) -> bool {
    matches!(
        tokio::time::timeout(timeout, client_tx.send(msg)).await,
        Ok(Ok(()))
    )
}

async fn send_upstream_bounded(
    upstream_tx: &mut futures_util::stream::SplitSink<UpstreamWs, TungMsg>,
    msg: TungMsg,
    timeout: Duration,
) -> bool {
    matches!(
        tokio::time::timeout(timeout, upstream_tx.send(msg)).await,
        Ok(Ok(()))
    )
}

/// `GET /api/device-hub/vendor/serve-emu/ws` — authenticated Android emulator text-JSON input WS.
pub(super) async fn get_serve_emu_ws(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let sanitized_query = match validate_serve_emu_ws_query(query.as_deref()) {
        Ok(q) => q,
        Err(resp) => return *resp,
    };
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::Control) {
        Ok(t) => t,
        Err(resp) => return *resp,
    };
    let Ok(ws) = ws else {
        return error_json(
            StatusCode::UPGRADE_REQUIRED,
            "websocket_upgrade_required",
            "WebSocket upgrade is required for serve-emu stream.",
        );
    };
    let permit = match acquire_ws_permit(&state) {
        Ok(p) => p,
        Err(resp) => return *resp,
    };
    let (port, ui_token) = match resolve_loopback_target(&state) {
        Ok(target) => target,
        Err(resp) => return *resp,
    };
    let path_and_query = format!("/api/device-hub/vendor/serve-emu/ws?{sanitized_query}");
    let upstream = match connect_loopback_ws(port, &ui_token, &path_and_query).await {
        Ok(ws) => ws,
        Err(resp) => return *resp,
    };
    if !owner_device_preview_admitted(&state.auth, &client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "owner_phone_device_preview_required",
            "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
        );
    }
    if let Err(resp) = check_ticket(&ticket) {
        return *resp;
    }
    let mut resp = ws
        .max_message_size(MAX_WS_CLIENT_FRAME_BYTES)
        .max_frame_size(MAX_WS_CLIENT_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            run_serve_emu_bridge(state, client, ticket, socket, upstream).await;
        });
    attach_security_headers(&mut resp);
    resp
}

async fn run_serve_emu_bridge(
    state: PhoneDevicePreviewState,
    client: Arc<PhoneDeliveryClient>,
    ticket: LiveAccessTicket,
    socket: WebSocket,
    upstream: UpstreamWs,
) {
    let (mut client_tx, mut client_rx) = socket.split();
    let (mut upstream_tx, mut upstream_rx) = upstream.split();
    let mut gate_rx = state.auth.gate.subscribe();
    let mut membership_rx = state.auth.phones.watch_membership();
    let mut live_rx = state.host.live_access().map(|f| f.subscribe());
    let mut ping_interval =
        tokio::time::interval_at(Instant::now() + WS_PING_INTERVAL, WS_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut awaiting_pong_since: Option<Instant> = None;
    let mut held_touch: Option<(f64, f64)> = None;
    let mut unauthorized = false;
    let mut upstream_closed = false;

    let still_ok = || owner_device_preview_admitted(&state.auth, &client) && ticket.check().is_ok();
    if !still_ok() {
        send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
        return;
    }

    loop {
        let pong_deadline = awaiting_pong_since.map(|sent| sent + WS_PONG_TIMEOUT);
        tokio::select! {
            _ = gate_rx.changed() => {
                if !still_ok() { unauthorized = true; break; }
            }
            _ = membership_rx.changed() => {
                if !still_ok() { unauthorized = true; break; }
            }
            _ = async {
                match live_rx.as_mut() {
                    Some(rx) => rx.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            } => {
                if !still_ok() { unauthorized = true; break; }
            }
            _ = ping_interval.tick() => {
                if !still_ok() { unauthorized = true; break; }
                if awaiting_pong_since.is_none() {
                    if !send_client_bounded(
                        &mut client_tx,
                        AxumWsMsg::Ping(WS_KEEPALIVE_PAYLOAD.to_vec().into()),
                        WS_WRITE_TIMEOUT,
                    )
                    .await
                    {
                        break;
                    }
                    awaiting_pong_since = Some(Instant::now());
                }
            }
            _ = async {
                match pong_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => {
                break;
            }
            msg = client_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                if !still_ok() { unauthorized = true; break; }
                match msg {
                    AxumWsMsg::Text(text) => {
                        if let Some(validated) = validate_serve_emu_client_text(text.as_str()) {
                            track_serve_emu_touch(&mut held_touch, &validated);
                            if !send_upstream_bounded(&mut upstream_tx, TungMsg::Text(validated.into()), WS_WRITE_TIMEOUT).await {
                                upstream_closed = true;
                                break;
                            }
                        }
                    }
                    AxumWsMsg::Pong(_) => {
                        awaiting_pong_since = None;
                    }
                    AxumWsMsg::Ping(data) => {
                        let ok = send_client_bounded(&mut client_tx, AxumWsMsg::Pong(data), WS_WRITE_TIMEOUT).await;
                        if !ok {
                            break;
                        }
                    }
                    AxumWsMsg::Close(_) => {
                        break;
                    }
                    _ => {}
                }
            }
            msg = upstream_rx.next() => {
                let Some(Ok(msg)) = msg else { upstream_closed = true; break };
                if !still_ok() { unauthorized = true; break; }
                match msg {
                    TungMsg::Text(text) => {
                        let ok = text.len() <= MAX_WS_UPSTREAM_FRAME_BYTES
                            && send_client_bounded(&mut client_tx, AxumWsMsg::Text(text.to_string().into()), WS_WRITE_TIMEOUT).await;
                        if !ok {
                            break;
                        }
                    }
                    TungMsg::Ping(data) => {
                        let ok = send_upstream_bounded(&mut upstream_tx, TungMsg::Pong(data), WS_WRITE_TIMEOUT).await;
                        if !ok {
                            upstream_closed = true;
                            break;
                        }
                    }
                    TungMsg::Close(_) => {
                        upstream_closed = true;
                        let _ = send_client_bounded(&mut client_tx, AxumWsMsg::Close(None), WS_CLOSE_TIMEOUT).await;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    if !upstream_closed && let Some((x, y)) = held_touch.take() {
        let up = json!({ "type": "touch", "action": "up", "x": x, "y": y }).to_string();
        let _ = send_upstream_bounded(&mut upstream_tx, TungMsg::Text(up.into()), WS_CLOSE_TIMEOUT)
            .await;
    }
    if unauthorized {
        send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
    } else if !upstream_closed {
        let _ =
            send_upstream_bounded(&mut upstream_tx, TungMsg::Close(None), WS_CLOSE_TIMEOUT).await;
    }
}

struct StreamFenceGuard {
    fence: LiveAccessFence,
    live_rx: watch::Receiver<LiveAccessState>,
    saw_off: Arc<AtomicBool>,
    _listener: LiveAccessListener,
}

impl StreamFenceGuard {
    fn register(fence: LiveAccessFence) -> Self {
        let live_rx = fence.subscribe();
        let saw_off = Arc::new(AtomicBool::new(false));
        let f_cb = fence.clone();
        let saw_off_cb = saw_off.clone();
        let listener = fence.on_lowered(move |surface| {
            if surface == LiveAccessSurface::Devices
                && f_cb.state().mode(LiveAccessSurface::Devices) == LiveAccessMode::Off
            {
                saw_off_cb.store(true, Ordering::Release);
            }
        });
        if fence.state().mode(LiveAccessSurface::Devices) == LiveAccessMode::Off {
            saw_off.store(true, Ordering::Release);
        }
        Self {
            fence,
            live_rx,
            saw_off,
            _listener: listener,
        }
    }

    fn view_ok(&self, auth: &crate::ws::phone::PhoneAuth, client: &PhoneDeliveryClient) -> bool {
        owner_device_preview_admitted(auth, client)
            && !self.saw_off.load(Ordering::Acquire)
            && self.fence.state().mode(LiveAccessSurface::Devices) >= LiveAccessMode::View
    }
}

/// `GET /ws/device-stream` — unified text-JSON live device stream & input WebSocket.
pub(super) async fn get_device_stream(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let parsed = match validate_device_stream_query(query.as_deref()) {
        Ok(q) => q,
        Err(resp) => return *resp,
    };
    let Some(fence) = state.host.live_access() else {
        return error_json(
            StatusCode::FORBIDDEN,
            "live_access_off",
            "This machine does not share live access to devices with other devices.",
        );
    };
    // Register synchronous `on_lowered` Off latch & watch receiver BEFORE admission/upgrade so no
    // transient `Control -> Off -> View` / `Control -> Off -> Control` window can escape revocation.
    let fence_guard = StreamFenceGuard::register(fence);
    let view_ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::View) {
        Ok(t) => t,
        Err(resp) => return *resp,
    };
    let control_ticket =
        admit_device_live_access(state.host.as_ref(), LiveAccessMode::Control).ok();
    let Ok(ws) = ws else {
        return error_json(
            StatusCode::UPGRADE_REQUIRED,
            "websocket_upgrade_required",
            "WebSocket upgrade is required for device stream.",
        );
    };
    let permit = match acquire_ws_permit(&state) {
        Ok(p) => p,
        Err(resp) => return *resp,
    };
    let (port, ui_token) = match resolve_loopback_target(&state) {
        Ok(target) => target,
        Err(resp) => return *resp,
    };
    if parsed.platform == DeviceInputPlatform::Ios {
        prime_ios_simulator_helper(
            &state.http,
            port,
            &ui_token,
            &parsed.device,
            parsed.host_id.as_deref(),
        )
        .await;
    }
    if !fence_guard.view_ok(&state.auth, &client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "live_access_revoked",
            "Live access on this machine changed; open the live view again.",
        );
    }
    let upstream_path = {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        ser.append_pair("device", &parsed.device);
        if let Some(ref host_id) = parsed.host_id {
            ser.append_pair("hostId", host_id);
        }
        match parsed.platform {
            DeviceInputPlatform::Ios => {
                format!(
                    "/api/device-hub/vendor/serve-sim/helper/ws?{}",
                    ser.finish()
                )
            }
            DeviceInputPlatform::Android => {
                ser.append_pair("video", "0");
                format!("/api/device-hub/vendor/serve-emu/ws?{}", ser.finish())
            }
        }
    };
    let upstream = match connect_loopback_ws(port, &ui_token, &upstream_path).await {
        Ok(ws) => ws,
        Err(resp) => return *resp,
    };
    if !owner_device_preview_admitted(&state.auth, &client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "owner_phone_device_preview_required",
            "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
        );
    }
    if fence_guard.saw_off.load(Ordering::Acquire) {
        return error_json(
            StatusCode::FORBIDDEN,
            "live_access_revoked",
            "Live access on this machine changed; open the live view again.",
        );
    }
    if control_ticket.is_none()
        && let Err(resp) = check_ticket(&view_ticket)
    {
        return *resp;
    }
    if !fence_guard.view_ok(&state.auth, &client) {
        return error_json(
            StatusCode::FORBIDDEN,
            "live_access_off",
            "This machine does not share live access to devices with other devices.",
        );
    }
    let platform = parsed.platform;
    let mut resp = ws
        .max_message_size(MAX_WS_CLIENT_FRAME_BYTES)
        .max_frame_size(MAX_WS_CLIENT_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            run_unified_device_stream(
                state,
                client,
                platform,
                fence_guard,
                control_ticket,
                socket,
                upstream,
            )
            .await;
        });
    attach_security_headers(&mut resp);
    resp
}

async fn run_unified_device_stream(
    state: PhoneDevicePreviewState,
    client: Arc<PhoneDeliveryClient>,
    platform: DeviceInputPlatform,
    mut fence_guard: StreamFenceGuard,
    mut control_ticket: Option<LiveAccessTicket>,
    socket: WebSocket,
    upstream: UpstreamWs,
) {
    let (mut client_tx, mut client_rx) = socket.split();
    let (mut upstream_tx, mut upstream_rx) = upstream.split();
    let mut gate_rx = state.auth.gate.subscribe();
    let mut membership_rx = state.auth.phones.watch_membership();
    let mut upstream_input_unavailable = false;
    let mut held = HeldInputState::default();
    let mut pending_seq: Option<PendingInputSequence> = None;
    let mut ping_interval =
        tokio::time::interval_at(Instant::now() + WS_PING_INTERVAL, WS_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut awaiting_pong_since: Option<Instant> = None;

    if !fence_guard.view_ok(&state.auth, &client) {
        send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
        return;
    }
    if control_ticket.as_ref().is_some_and(|t| t.check().is_err()) {
        control_ticket = None;
    }

    let mut writer = DeviceStreamWriter::spawn(client_tx, platform);
    if platform == DeviceInputPlatform::Android {
        let connected = control_ticket.is_some();
        if !writer.try_send_ctrl(AxumWsMsg::Text(
            json!({ "type": "input", "connected": connected })
                .to_string()
                .into(),
        )) {
            let _ = send_upstream_bounded(&mut upstream_tx, TungMsg::Close(None), WS_CLOSE_TIMEOUT)
                .await;
            writer.finish(ClientStopKind::Close).await;
            return;
        }
    } else if control_ticket.is_none()
        && !writer.try_send_ctrl(AxumWsMsg::Text(
            json!({ "type": "input", "connected": false })
                .to_string()
                .into(),
        ))
    {
        let _ =
            send_upstream_bounded(&mut upstream_tx, TungMsg::Close(None), WS_CLOSE_TIMEOUT).await;
        writer.finish(ClientStopKind::Close).await;
        return;
    }

    let mut stop_kind = ClientStopKind::Close;
    let mut upstream_closed = false;

    loop {
        let pong_deadline = awaiting_pong_since.map(|sent| sent + WS_PONG_TIMEOUT);
        let seq_deadline = pending_seq.as_ref().map(|seq| seq.next_at);
        tokio::select! {
            biased;
            _ = &mut writer.done_rx => {
                stop_kind = ClientStopKind::None;
                break;
            }
            _ = gate_rx.changed() => {
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
            }
            _ = membership_rx.changed() => {
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
            }
            _ = fence_guard.live_rx.changed() => {
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
                if control_ticket.as_ref().is_some_and(|t| t.check().is_err()) {
                    control_ticket = None;
                    flush_pending_sequence_releases(&mut pending_seq, &mut upstream_tx).await;
                    flush_held_inputs(&mut held, platform, &mut upstream_tx).await;
                    if !writer.try_send_ctrl(AxumWsMsg::Text(
                        json!({ "type": "input", "connected": false }).to_string().into(),
                    )) {
                        break;
                    }
                }
            }
            _ = async {
                match seq_deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
                if control_ticket.as_ref().is_none_or(|t| t.check().is_err()) {
                    control_ticket = None;
                    flush_pending_sequence_releases(&mut pending_seq, &mut upstream_tx).await;
                    flush_held_inputs(&mut held, platform, &mut upstream_tx).await;
                    if !writer.try_send_ctrl(AxumWsMsg::Text(
                        json!({ "type": "input", "connected": false }).to_string().into(),
                    )) {
                        break;
                    }
                    continue;
                }
                if let Some(seq) = pending_seq.as_mut() {
                    if let Some(frame) = seq.frames.pop_front() {
                        seq.started = true;
                        if !send_upstream_bounded(&mut upstream_tx, frame, WS_WRITE_TIMEOUT).await {
                            upstream_closed = true;
                            break;
                        }
                        if seq.frames.is_empty() {
                            pending_seq = None;
                        } else {
                            seq.next_at = Instant::now() + seq.gap;
                        }
                    } else {
                        pending_seq = None;
                    }
                }
            }
            _ = ping_interval.tick() => {
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
                if awaiting_pong_since.is_none() {
                    if !writer.try_send_ctrl(AxumWsMsg::Ping(WS_KEEPALIVE_PAYLOAD.to_vec().into())) {
                        break;
                    }
                    awaiting_pong_since = Some(Instant::now());
                }
            }
            _ = async {
                match pong_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => {
                break;
            }
            msg = client_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
                match msg {
                    AxumWsMsg::Text(text) => {
                        let can_control = control_ticket.as_ref().is_some_and(|t| t.check().is_ok());
                        if !can_control {
                            control_ticket = None;
                            flush_pending_sequence_releases(&mut pending_seq, &mut upstream_tx).await;
                            flush_held_inputs(&mut held, platform, &mut upstream_tx).await;
                            if !writer.try_send_ctrl(AxumWsMsg::Text(
                                json!({ "type": "input", "connected": false }).to_string().into(),
                            )) {
                                break;
                            }
                            continue;
                        }
                        if let Some((frames, gap)) = encode_unified_client_message(platform, text.as_str(), &mut held) {
                            // Release any interrupted prior swipe before starting new input.
                            flush_pending_sequence_releases(&mut pending_seq, &mut upstream_tx).await;
                            if gap.is_zero() {
                                let mut failed = false;
                                for (i, frame) in frames.iter().enumerate() {
                                    if !fence_guard.view_ok(&state.auth, &client)
                                        || control_ticket.as_ref().is_none_or(|t| t.check().is_err())
                                    {
                                        if i > 0 {
                                            for owed in frames[i..].iter().filter(|m| is_release_frame(m)) {
                                                let _ = send_upstream_bounded(&mut upstream_tx, owed.clone(), WS_CLOSE_TIMEOUT).await;
                                            }
                                        }
                                        control_ticket = None;
                                        flush_held_inputs(&mut held, platform, &mut upstream_tx).await;
                                        if !fence_guard.view_ok(&state.auth, &client) {
                                            stop_kind = ClientStopKind::Unauthorized;
                                            failed = true;
                                            break;
                                        }
                                        if !writer.try_send_ctrl(AxumWsMsg::Text(
                                            json!({ "type": "input", "connected": false }).to_string().into(),
                                        )) {
                                            failed = true;
                                        }
                                        break;
                                    }
                                    if !send_upstream_bounded(&mut upstream_tx, frame.clone(), WS_WRITE_TIMEOUT).await {
                                        upstream_closed = true;
                                        failed = true;
                                        break;
                                    }
                                }
                                if failed {
                                    break;
                                }
                            } else {
                                let mut queue = VecDeque::from(frames);
                                if let Some(first) = queue.pop_front() {
                                    if !send_upstream_bounded(&mut upstream_tx, first, WS_WRITE_TIMEOUT).await {
                                        upstream_closed = true;
                                        break;
                                    }
                                    if !queue.is_empty() {
                                        pending_seq = Some(PendingInputSequence {
                                            frames: queue,
                                            gap,
                                            started: true,
                                            next_at: Instant::now() + gap,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    AxumWsMsg::Pong(_) => {
                        awaiting_pong_since = None;
                    }
                    AxumWsMsg::Ping(data) => {
                        let ok = writer.try_send_ctrl(AxumWsMsg::Pong(data));
                        if !ok {
                            break;
                        }
                    }
                    AxumWsMsg::Close(_) => {
                        break;
                    }
                    _ => {}
                }
            }
            msg = upstream_rx.next() => {
                let Some(Ok(msg)) = msg else { upstream_closed = true; break };
                if !fence_guard.view_ok(&state.auth, &client) {
                    stop_kind = ClientStopKind::Unauthorized;
                    break;
                }
                let can_control = control_ticket.as_ref().is_some_and(|t| t.check().is_ok());
                match msg {
                    TungMsg::Binary(bytes) => {
                        if bytes.len() > MAX_WS_UPSTREAM_FRAME_BYTES {
                            break;
                        }
                        if is_raw_image_bytes(&bytes) {
                            writer.set_latest_frame(LatestDeviceFrame::BinaryImage(bytes.to_vec()));
                        } else if let Some(out) = translate_upstream_binary(
                            platform,
                            &bytes,
                            can_control,
                            &mut upstream_input_unavailable,
                        ) && !writer.try_send_ctrl(AxumWsMsg::Text(out.into()))
                        {
                            break;
                        }
                    }
                    TungMsg::Text(text) => {
                        if text.len() > MAX_WS_UPSTREAM_FRAME_BYTES {
                            break;
                        }
                        if let Some(out) = translate_upstream_text(
                            text.as_str(),
                            can_control,
                            &mut upstream_input_unavailable,
                        ) {
                            if is_text_video_frame(&out) {
                                writer.set_latest_frame(LatestDeviceFrame::TextFrame(out));
                            } else if !writer.try_send_ctrl(AxumWsMsg::Text(out.into())) {
                                break;
                            }
                        }
                    }
                    TungMsg::Ping(data) => {
                        let ok = send_upstream_bounded(&mut upstream_tx, TungMsg::Pong(data), WS_WRITE_TIMEOUT).await;
                        if !ok {
                            upstream_closed = true;
                            break;
                        }
                    }
                    TungMsg::Close(_) => {
                        upstream_closed = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    // Unconditional teardown: never leave touches, swipes, or iOS HID keys stuck on ANY exit path.
    if !upstream_closed {
        flush_pending_sequence_releases(&mut pending_seq, &mut upstream_tx).await;
        flush_held_inputs(&mut held, platform, &mut upstream_tx).await;
        let _ =
            send_upstream_bounded(&mut upstream_tx, TungMsg::Close(None), WS_CLOSE_TIMEOUT).await;
    }
    writer.finish(stop_kind).await;
}
