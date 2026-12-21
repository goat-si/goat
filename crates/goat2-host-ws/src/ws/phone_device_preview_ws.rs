//! Authenticated paired-phone WebSocket endpoints for live simulator/emulator device preview:
//! - `GET /ws/device-stream`: unified text-JSON live stream & input bridge (compatible with
//!   `PenTransportManager`'s non-speech text-only sockets) translating to loopback `serve-sim`
//!   tagged binary (`0x03`/`0x04`/`0x06`/`0x07`, `0x82`/`0x83`) or `serve-emu` text-JSON.
//! - `GET /api/device-hub/vendor/serve-emu/ws`: tightly allowlisted text-JSON WebSocket proxy to
//!   loopback `serve-emu/ws` with live `remoteLiveAccess.devices` and pairing revocation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message as AxumWsMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{LiveAccessMode, LiveAccessSurface};
use goat2_host_kit::live_access::LiveAccessTicket;
use serde_json::json;
use tokio::sync::OwnedSemaphorePermit;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::ws::phone::{PhoneAddr, PhoneDeliveryClient};

use super::input::DeviceInputPlatform;
use super::ws_codec::{
    MAX_WS_CLIENT_FRAME_BYTES, encode_unified_client_message, is_release_frame,
    translate_upstream_binary, translate_upstream_text, validate_serve_emu_client_text,
};
use super::{
    PhoneDevicePreviewState, UPSTREAM_CONNECT_TIMEOUT, admit_device_live_access, check_ticket,
    error_json, is_valid_hub_device_id, owner_device_preview_admitted, resolve_loopback_target,
};

pub(super) const MAX_DEVICE_PREVIEW_WS_SESSIONS: usize = 8;
const MAX_WS_UPSTREAM_FRAME_BYTES: usize = 4 * 1024 * 1024;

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
                if video.is_some() || !matches!(v.as_ref(), "0" | "1") {
                    return Err(Box::new(error_json(
                        StatusCode::BAD_REQUEST,
                        "invalid_query",
                        "video query parameter must be 0 or 1.",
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
    let (ws, _) = tokio::time::timeout(
        UPSTREAM_CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async(req),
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

async fn send_unauthorized_and_close(
    client_tx: &mut futures_util::stream::SplitSink<WebSocket, AxumWsMsg>,
    upstream_tx: &mut futures_util::stream::SplitSink<UpstreamWs, TungMsg>,
) {
    let _ = client_tx
        .send(AxumWsMsg::Text(r#"{"type":"unauthorized"}"#.into()))
        .await;
    let _ = client_tx
        .send(AxumWsMsg::Close(Some(CloseFrame {
            code: 1008,
            reason: "access_revoked".into(),
        })))
        .await;
    let _ = upstream_tx.send(TungMsg::Close(None)).await;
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
    ws.max_message_size(MAX_WS_CLIENT_FRAME_BYTES)
        .max_frame_size(MAX_WS_CLIENT_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            run_serve_emu_bridge(state, client, ticket, socket, upstream).await;
        })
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

    let still_ok = || owner_device_preview_admitted(&state.auth, &client) && ticket.check().is_ok();
    if !still_ok() {
        send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
        return;
    }

    loop {
        tokio::select! {
            _ = gate_rx.changed() => {
                if !still_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
            }
            _ = membership_rx.changed() => {
                if !still_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
            }
            _ = async {
                match live_rx.as_mut() {
                    Some(rx) => rx.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            } => {
                if !still_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
            }
            msg = client_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                if !still_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
                match msg {
                    AxumWsMsg::Text(text) => {
                        if let Some(validated) = validate_serve_emu_client_text(text.as_str())
                            && upstream_tx.send(TungMsg::Text(validated.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    AxumWsMsg::Ping(data) => match client_tx.send(AxumWsMsg::Pong(data)).await {
                        Ok(()) => {}
                        Err(_) => break,
                    },
                    AxumWsMsg::Close(_) => {
                        let _ = upstream_tx.send(TungMsg::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
            msg = upstream_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                if !still_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
                match msg {
                    TungMsg::Text(text) => {
                        if text.len() > MAX_WS_UPSTREAM_FRAME_BYTES {
                            break;
                        }
                        if client_tx.send(AxumWsMsg::Text(text.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    TungMsg::Ping(data) => match upstream_tx.send(TungMsg::Pong(data)).await {
                        Ok(()) => {}
                        Err(_) => break,
                    },
                    TungMsg::Close(_) => {
                        let _ = client_tx.send(AxumWsMsg::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
        }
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
    if let Err(resp) = check_ticket(&view_ticket) {
        return *resp;
    }
    let platform = parsed.platform;
    ws.max_message_size(MAX_WS_CLIENT_FRAME_BYTES)
        .max_frame_size(MAX_WS_CLIENT_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            run_unified_device_stream(
                state,
                client,
                platform,
                view_ticket,
                control_ticket,
                socket,
                upstream,
            )
            .await;
        })
}

async fn run_unified_device_stream(
    state: PhoneDevicePreviewState,
    client: Arc<PhoneDeliveryClient>,
    platform: DeviceInputPlatform,
    view_ticket: LiveAccessTicket,
    mut control_ticket: Option<LiveAccessTicket>,
    socket: WebSocket,
    upstream: UpstreamWs,
) {
    let (mut client_tx, mut client_rx) = socket.split();
    let (mut upstream_tx, mut upstream_rx) = upstream.split();
    let mut gate_rx = state.auth.gate.subscribe();
    let mut membership_rx = state.auth.phones.watch_membership();
    let fence = state.host.live_access();
    let mut live_rx = fence.as_ref().map(|f| f.subscribe());
    let saw_off = Arc::new(AtomicBool::new(false));
    let _lowered_listener = fence.as_ref().map(|f| {
        let f_cb = f.clone();
        let saw_off = saw_off.clone();
        f.on_lowered(move |surface| {
            if surface == LiveAccessSurface::Devices
                && f_cb.state().mode(LiveAccessSurface::Devices) == LiveAccessMode::Off
            {
                saw_off.store(true, Ordering::Release);
            }
        })
    });
    if fence
        .as_ref()
        .is_none_or(|f| f.state().mode(LiveAccessSurface::Devices) == LiveAccessMode::Off)
        || (control_ticket.is_none() && view_ticket.check().is_err())
    {
        saw_off.store(true, Ordering::Release);
    }
    let mut upstream_input_unavailable = false;

    let view_ok = || {
        owner_device_preview_admitted(&state.auth, &client)
            && !saw_off.load(Ordering::Acquire)
            && fence
                .as_ref()
                .is_some_and(|f| f.state().mode(LiveAccessSurface::Devices) >= LiveAccessMode::View)
    };
    if !view_ok() {
        send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
        return;
    }

    if platform == DeviceInputPlatform::Android {
        let connected = control_ticket.as_ref().is_some_and(|t| t.check().is_ok());
        let _ = client_tx
            .send(AxumWsMsg::Text(
                json!({ "type": "input", "connected": connected })
                    .to_string()
                    .into(),
            ))
            .await;
    } else if control_ticket.is_none() {
        let _ = client_tx
            .send(AxumWsMsg::Text(
                json!({ "type": "input", "connected": false })
                    .to_string()
                    .into(),
            ))
            .await;
    }

    loop {
        tokio::select! {
            _ = gate_rx.changed() => {
                if !view_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
            }
            _ = membership_rx.changed() => {
                if !view_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
            }
            _ = async {
                match live_rx.as_mut() {
                    Some(rx) => rx.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            } => {
                if !view_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
                if let Some(ref ticket) = control_ticket
                    && ticket.check().is_err()
                {
                    control_ticket = None;
                    if client_tx
                        .send(AxumWsMsg::Text(
                            json!({ "type": "input", "connected": false }).to_string().into(),
                        ))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            msg = client_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                if !view_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
                match msg {
                    AxumWsMsg::Text(text) => {
                        let can_control = control_ticket.as_ref().is_some_and(|t| t.check().is_ok());
                        if !can_control {
                            control_ticket = None;
                            let _ = client_tx
                                .send(AxumWsMsg::Text(
                                    json!({ "type": "input", "connected": false }).to_string().into(),
                                ))
                                .await;
                            continue;
                        }
                        if let Some((frames, gap)) = encode_unified_client_message(platform, text.as_str()) {
                            let total = frames.len();
                            let mut failed = false;
                            for (i, frame) in frames.iter().enumerate() {
                                if !view_ok()
                                    || control_ticket.as_ref().is_none_or(|t| t.check().is_err())
                                {
                                    if i > 0 {
                                        for owed in frames[i..].iter().filter(|m| is_release_frame(m)) {
                                            let _ = upstream_tx.send(owed.clone()).await;
                                        }
                                    }
                                    control_ticket = None;
                                    if !view_ok() {
                                        send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                                        return;
                                    }
                                    let _ = client_tx
                                        .send(AxumWsMsg::Text(
                                            json!({ "type": "input", "connected": false }).to_string().into(),
                                        ))
                                        .await;
                                    break;
                                }
                                if upstream_tx.send(frame.clone()).await.is_err() {
                                    failed = true;
                                    break;
                                }
                                if !gap.is_zero() && i + 1 < total {
                                    tokio::time::sleep(gap).await;
                                }
                            }
                            if failed {
                                break;
                            }
                        }
                    }
                    AxumWsMsg::Ping(data) => match client_tx.send(AxumWsMsg::Pong(data)).await {
                        Ok(()) => {}
                        Err(_) => break,
                    },
                    AxumWsMsg::Close(_) => {
                        let _ = upstream_tx.send(TungMsg::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
            msg = upstream_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                if !view_ok() {
                    send_unauthorized_and_close(&mut client_tx, &mut upstream_tx).await;
                    break;
                }
                let can_control = control_ticket.as_ref().is_some_and(|t| t.check().is_ok());
                match msg {
                    TungMsg::Binary(bytes) => {
                        if bytes.len() > MAX_WS_UPSTREAM_FRAME_BYTES {
                            break;
                        }
                        if let Some(out) = translate_upstream_binary(
                            platform,
                            &bytes,
                            can_control,
                            &mut upstream_input_unavailable,
                        ) && client_tx.send(AxumWsMsg::Text(out.into())).await.is_err()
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
                        ) && client_tx.send(AxumWsMsg::Text(out.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    TungMsg::Ping(data) => match upstream_tx.send(TungMsg::Pong(data)).await {
                        Ok(()) => {}
                        Err(_) => break,
                    },
                    TungMsg::Close(_) => {
                        let _ = client_tx.send(AxumWsMsg::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
}
