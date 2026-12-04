//! Allowlisted HTTP, MJPEG, WebRTC, and WebSocket reverse proxy for `/api/device-hub/{*path}`.
//!
//! Port of GOAT 1 `DeviceHubProxy.ts` (`916b5ccc1b2`).

use std::sync::OnceLock;

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as AxumWsMsg, WebSocket};
use axum::extract::{FromRequestParts as _, Path as AxumPath, State, WebSocketUpgrade};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, UPGRADE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt, stream};
use regex::Regex;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as TungMsg;

use super::LOCAL_DEVICE_HOST_ID;
use super::mjpeg::{
    SIGNAL_MAX_BYTES, STILL_FRAME_DELAY, repeat_still_frame_channel, signal_session_id,
};
use super::proxy::{
    ProxyState, TicketUse, VerifiedMediaAuth, attach_origin_cors, authenticate_media_or_bearer,
    device_error_response, preflight_response, text_response, unauthorized_response,
};

const WS_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const DROPPED_REQUEST_HEADERS: &[&str] = &[
    "host",
    "connection",
    "upgrade",
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-extensions",
    "sec-websocket-protocol",
    "cookie",
    "authorization",
    "dpop",
    "content-length",
    "accept-encoding",
    "x-forwarded-proto",
    "transfer-encoding",
    "keep-alive",
    "te",
    "trailer",
    "proxy-connection",
];

const DROPPED_RESPONSE_HEADERS: &[&str] = &[
    "content-encoding",
    "transfer-encoding",
    "connection",
    "set-cookie",
    "keep-alive",
    "proxy-connection",
];

fn allowed_paths() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^/api/devices$",
            r"^/vendor/serve-sim/api$",
            r"^/vendor/serve-sim/api/screenshot$",
            r"^/vendor/serve-sim/api/event-log(/events)?$",
            r"^/vendor/serve-sim/helper/[^/]+/(stream\.mjpeg|stream\.avcc|config|health|ax|foreground)$",
            r"^/vendor/serve-sim/helper/[^/]+/panel/(1|3)/stream\.avcc$",
            r"^/vendor/serve-sim/helper/[^/]+/webrtc/(offer|close)$",
            r"^/vendor/serve-sim/appstate$",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("valid allowed path regex"))
        .collect()
    })
}

fn mutable_paths() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^/vendor/serve-sim/api/screenshot$",
            r"^/vendor/serve-sim/helper/[^/]+/webrtc/(offer|close)$",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("valid mutable path regex"))
        .collect()
    })
}

fn allowed_ws_paths() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [r"^/api/devices/ws$", r"^/vendor/serve-sim/helper/ws$"]
            .into_iter()
            .map(|p| Regex::new(p).expect("valid ws path regex"))
            .collect()
    })
}

fn webrtc_signal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/webrtc/(offer|close)$").expect("valid webrtc regex"))
}

fn has_unsafe_path_segment(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    path.split('/').any(|seg| seg == "." || seg == "..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || path.contains('\\')
}

fn is_ws_upgrade_headers(headers: &HeaderMap) -> bool {
    headers
        .get_all(UPGRADE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("websocket"))
        })
}

fn matches_any(patterns: &[Regex], path: &str) -> bool {
    patterns.iter().any(|re| re.is_match(path))
}

pub(crate) async fn proxy_device_hub(
    State(state): State<ProxyState>,
    AxumPath(tail): AxumPath<String>,
    req: Request<Body>,
) -> Response {
    let (mut parts, body) = req.into_parts();
    if parts.method == Method::OPTIONS {
        return preflight_response(
            &state.http_guard,
            &parts.headers,
            "GET, HEAD, POST, OPTIONS",
        );
    }

    let hub_path = format!("/{}", tail.trim_start_matches('/'));
    if has_unsafe_path_segment(&hub_path) {
        return text_response(
            &state.http_guard,
            &parts.headers,
            StatusCode::NOT_FOUND,
            "Not Found",
        );
    }

    let is_upgrade = is_ws_upgrade_headers(&parts.headers);
    let path_allowed = if is_upgrade {
        matches_any(allowed_ws_paths(), &hub_path)
    } else {
        matches_any(allowed_paths(), &hub_path) || matches_any(mutable_paths(), &hub_path)
    };
    if !path_allowed {
        return text_response(
            &state.http_guard,
            &parts.headers,
            StatusCode::NOT_FOUND,
            "Not Found",
        );
    }

    let read_only = matches!(parts.method, Method::GET | Method::HEAD);
    if !is_upgrade
        && !matches_any(
            if read_only {
                allowed_paths()
            } else {
                mutable_paths()
            },
            &hub_path,
        )
    {
        return text_response(
            &state.http_guard,
            &parts.headers,
            StatusCode::METHOD_NOT_ALLOWED,
            "Method Not Allowed",
        );
    }

    let require_origin = is_upgrade || !read_only;
    let closes_own_peer = !is_upgrade
        && parts.method == Method::POST
        && webrtc_signal_re()
            .captures(&hub_path)
            .is_some_and(|caps| &caps[1] == "close");
    let ticket_use = if closes_own_peer {
        TicketUse::CloseOwn
    } else {
        TicketUse::Admit
    };
    let Some(auth) = authenticate_media_or_bearer(
        &state,
        &parts.headers,
        parts.uri.query(),
        require_origin,
        ticket_use,
    ) else {
        return unauthorized_response(&state.http_guard, &parts.headers);
    };

    // Strip wsTicket and hostId from upstream query parameters.
    let mut host_id: Option<String> = None;
    let mut screenshot_device: Option<String> = None;
    let mut upstream_params: Vec<(String, String)> = Vec::new();
    if let Some(q) = parts.uri.query() {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            match k.as_ref() {
                "wsTicket" => continue,
                "hostId" => host_id = Some(v.into_owned()),
                _ => {
                    let val = v.into_owned();
                    if k == "device" {
                        screenshot_device = Some(val.clone());
                    }
                    upstream_params.push((k.into_owned(), val));
                }
            }
        }
    }
    if host_id
        .as_deref()
        .is_some_and(|h| h != LOCAL_DEVICE_HOST_ID)
    {
        return text_response(
            &state.http_guard,
            &parts.headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "Device hub is not running",
        );
    }

    let Some(hub_origin) = state.service.hub_origin().await else {
        return text_response(
            &state.http_guard,
            &parts.headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "Device hub is not running",
        );
    };

    // Intercept screenshot route to preserve `xcrun simctl io` fallback and PNG extraction.
    if let Some(ref dev_id) = screenshot_device
        && matches!(
            hub_path.as_str(),
            "/vendor/serve-sim/api/screenshot" | "/vendor/serve-emu/api/screenshot"
        )
    {
        return match state.service.screenshot(host_id.as_deref(), dev_id).await {
            Ok(shot) => {
                let mut resp = (StatusCode::OK, shot.bytes).into_response();
                let h = resp.headers_mut();
                h.insert(CONTENT_TYPE, HeaderValue::from_static(shot.mime_type));
                h.insert(
                    CACHE_CONTROL,
                    HeaderValue::from_static("no-store, no-transform"),
                );
                attach_origin_cors(&state.http_guard, &parts.headers, &mut resp);
                resp
            }
            Err(err) => device_error_response(&state.http_guard, &parts.headers, err),
        };
    }

    let search = if upstream_params.is_empty() {
        String::new()
    } else {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &upstream_params {
            ser.append_pair(k, v);
        }
        format!("?{}", ser.finish())
    };
    let upstream_url = format!("{hub_origin}{hub_path}{search}");

    if is_upgrade {
        let ws_upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
            Ok(ws) => ws,
            Err(err) => return err.into_response(),
        };
        let ws_url = if let Some(rest) = upstream_url.strip_prefix("http://") {
            format!("ws://{rest}")
        } else if let Some(rest) = upstream_url.strip_prefix("https://") {
            format!("wss://{rest}")
        } else {
            upstream_url
        };
        let stop_rx = auth.stop_rx;
        return ws_upgrade.on_upgrade(move |socket| proxy_websocket(socket, ws_url, stop_rx));
    }

    if let Some(caps) = webrtc_signal_re().captures(&hub_path) {
        let signal_kind = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        return handle_webrtc_signal(
            &state,
            &parts.method,
            &parts.headers,
            body,
            &hub_origin,
            &hub_path,
            &upstream_url,
            screenshot_device.as_deref(),
            signal_kind,
            auth,
        )
        .await;
    }

    let req_bytes = if read_only {
        None
    } else {
        match axum::body::to_bytes(body, 4 * 1024 * 1024).await {
            Ok(b) => Some(b),
            Err(_) => {
                return text_response(
                    &state.http_guard,
                    &parts.headers,
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Payload Too Large",
                );
            }
        }
    };

    proxy_http_request(
        &state,
        &parts.method,
        &parts.headers,
        &hub_origin,
        &upstream_url,
        req_bytes,
        auth.stop_rx,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn handle_webrtc_signal(
    state: &ProxyState,
    method: &Method,
    headers: &HeaderMap,
    body: Body,
    hub_origin: &str,
    hub_path: &str,
    upstream_url: &str,
    device_param: Option<&str>,
    signal_kind: &str,
    auth: VerifiedMediaAuth,
) -> Response {
    let bytes = match axum::body::to_bytes(body, SIGNAL_MAX_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return text_response(
                &state.http_guard,
                headers,
                StatusCode::PAYLOAD_TOO_LARGE,
                "Payload Too Large",
            );
        }
    };

    let peer_session_id = signal_session_id(&bytes);
    let is_offer = signal_kind == "offer" && *method == Method::POST;
    let base_path = hub_path
        .strip_suffix("/offer")
        .or_else(|| hub_path.strip_suffix("/close"))
        .unwrap_or(hub_path);
    let key = peer_session_id.as_ref().map(|id| {
        format!(
            "{}\0{}\0{}\0{}\0{}",
            auth.owner,
            hub_origin,
            base_path,
            device_param.unwrap_or(""),
            id
        )
    });

    let peer_guard = match key.as_deref() {
        Some(k) => Some(state.peers.peer_lock(k).lock_owned().await),
        None => None,
    };

    // An expired ticket may only close a peer it still holds (the key carries its owner): never another owner's
    // session, never an unknown one, and nothing reaches the hub otherwise.
    if auth.close_only && !key.as_deref().is_some_and(|k| state.peers.has_watcher(k)) {
        drop(peer_guard);
        if let Some(k) = key.as_deref() {
            state.peers.prune_lock(k);
        }
        return unauthorized_response(&state.http_guard, headers);
    }

    if is_offer && !state.peers.reserve(&auth.owner) {
        // Refused at the cap: release and prune this request's lock, or retries with fresh session ids grow the map.
        drop(peer_guard);
        if let Some(k) = key.as_deref() {
            state.peers.prune_lock(k);
        }
        return text_response(
            &state.http_guard,
            headers,
            StatusCode::TOO_MANY_REQUESTS,
            "Too Many Requests",
        );
    }

    let response = proxy_http_request(
        state,
        method,
        headers,
        hub_origin,
        upstream_url,
        Some(bytes),
        auth.stop_rx.clone(),
    )
    .await;

    let accepted = *method == Method::POST && response.status().is_success();
    let prune_key = match (accepted, key, peer_session_id) {
        (true, Some(k), Some(sid)) if is_offer => {
            let close_url = upstream_url.replacen("/offer", "/close", 1);
            state.peers.opened(
                auth.owner,
                k,
                close_url,
                sid,
                auth.stop_rx,
                state.http.clone(),
            );
            None
        }
        (true, Some(k), Some(_)) => {
            state.peers.closed(&k);
            Some(k)
        }
        (_, k, _) => {
            if is_offer {
                state.peers.release(&auth.owner);
            }
            k
        }
    };
    drop(peer_guard);
    if let Some(k) = prune_key {
        state.peers.prune_lock(&k);
    }
    response
}

async fn proxy_http_request(
    state: &ProxyState,
    method: &Method,
    req_headers: &HeaderMap,
    hub_origin: &str,
    upstream_url: &str,
    body_bytes: Option<Bytes>,
    mut stop_rx: watch::Receiver<bool>,
) -> Response {
    let Ok(req_method) = reqwest::Method::from_bytes(method.as_str().as_bytes()) else {
        return text_response(
            &state.http_guard,
            req_headers,
            StatusCode::METHOD_NOT_ALLOWED,
            "Method Not Allowed",
        );
    };
    let mut builder = state.http.request(req_method, upstream_url);
    for (name, value) in req_headers {
        let lower = name.as_str().to_ascii_lowercase();
        if DROPPED_REQUEST_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if lower == "origin" {
            builder = builder.header("origin", hub_origin);
            continue;
        }
        if let Ok(v) = value.to_str() {
            builder = builder.header(name.as_str(), v);
        }
    }
    if let Some(bytes) = body_bytes {
        builder = builder.body(bytes);
    }

    let upstream_resp = match builder.send().await {
        Ok(r) => r,
        Err(err) => {
            let kind = if err.is_timeout() {
                "timeout"
            } else if err.is_connect() {
                "connect"
            } else {
                "transport"
            };
            tracing::warn!(
                route = crate::http_guard::log_route_label("/api/device-hub/upstream"),
                error_kind = kind,
                "device hub upstream request failed"
            );
            return text_response(
                &state.http_guard,
                req_headers,
                StatusCode::BAD_GATEWAY,
                "Bad Gateway",
            );
        }
    };

    let status =
        StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp_headers = HeaderMap::new();
    let mut is_mjpeg = false;
    for (name, value) in upstream_resp.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if DROPPED_RESPONSE_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if lower == "content-type"
            && value.to_str().is_ok_and(|ct| {
                ct.to_ascii_lowercase()
                    .starts_with("multipart/x-mixed-replace")
            })
        {
            is_mjpeg = true;
        }
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_headers.append(hn, hv);
        }
    }
    resp_headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-transform"),
    );

    let (chunk_tx, chunk_rx) = mpsc::channel::<Result<Vec<u8>, std::io::Error>>(8);
    let mut pump_stop = stop_rx.clone();
    tokio::spawn(async move {
        let mut resp = upstream_resp;
        loop {
            tokio::select! {
                () = chunk_tx.closed() => break,
                changed = pump_stop.changed() => {
                    if changed.is_err() || *pump_stop.borrow() { break; }
                }
                chunk = resp.chunk() => {
                    match chunk {
                        Ok(Some(bytes)) => {
                            if chunk_tx.send(Ok(bytes.to_vec())).await.is_err() { break; }
                        }
                        Ok(None) => break,
                        Err(err) => {
                            let _ = chunk_tx.send(Err(std::io::Error::other(err))).await;
                            break;
                        }
                    }
                }
            }
        }
    });

    let final_rx = if is_mjpeg {
        repeat_still_frame_channel(chunk_rx, stop_rx, STILL_FRAME_DELAY)
    } else {
        let (out_tx, out_rx) = mpsc::channel(8);
        tokio::spawn(async move {
            let mut rx = chunk_rx;
            loop {
                tokio::select! {
                    () = out_tx.closed() => break,
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() { break; }
                    }
                    item = rx.recv() => {
                        match item {
                            Some(chunk) => {
                                if out_tx.send(chunk).await.is_err() { break; }
                            }
                            None => break,
                        }
                    }
                }
            }
        });
        out_rx
    };

    let body_stream = stream::unfold(final_rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let mut response = Response::builder()
        .status(status)
        .body(Body::from_stream(body_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    *response.headers_mut() = resp_headers;
    attach_origin_cors(&state.http_guard, req_headers, &mut response);
    response
}

async fn proxy_websocket(
    mut client: WebSocket,
    upstream_url: String,
    mut stop_rx: watch::Receiver<bool>,
) {
    let Ok(Ok((upstream, _))) = tokio::time::timeout(
        WS_CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async(&upstream_url),
    )
    .await
    else {
        let _ = client.close().await;
        return;
    };

    let (mut client_tx, mut client_rx) = client.split();
    let (mut up_tx, mut up_rx) = upstream.split();

    loop {
        tokio::select! {
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() { break; }
            }
            from_client = client_rx.next() => {
                match from_client {
                    Some(Ok(AxumWsMsg::Text(text))) => {
                        if up_tx.send(TungMsg::Text(text.as_str().to_owned().into())).await.is_err() { break; }
                    }
                    Some(Ok(AxumWsMsg::Binary(bytes))) => {
                        if up_tx.send(TungMsg::Binary(bytes.to_vec().into())).await.is_err() { break; }
                    }
                    Some(Ok(AxumWsMsg::Ping(bytes))) => {
                        if up_tx.send(TungMsg::Ping(bytes.to_vec().into())).await.is_err() { break; }
                    }
                    Some(Ok(AxumWsMsg::Pong(bytes))) => {
                        if up_tx.send(TungMsg::Pong(bytes.to_vec().into())).await.is_err() { break; }
                    }
                    Some(Ok(AxumWsMsg::Close(_))) | Some(Err(_)) | None => break,
                }
            }
            from_up = up_rx.next() => {
                match from_up {
                    Some(Ok(TungMsg::Text(text))) => {
                        if client_tx.send(AxumWsMsg::Text(text.as_str().to_owned().into())).await.is_err() { break; }
                    }
                    Some(Ok(TungMsg::Binary(bytes))) => {
                        if client_tx.send(AxumWsMsg::Binary(bytes.to_vec().into())).await.is_err() { break; }
                    }
                    Some(Ok(TungMsg::Ping(bytes))) => {
                        if client_tx.send(AxumWsMsg::Ping(bytes.to_vec().into())).await.is_err() { break; }
                    }
                    Some(Ok(TungMsg::Pong(bytes))) => {
                        if client_tx.send(AxumWsMsg::Pong(bytes.to_vec().into())).await.is_err() { break; }
                    }
                    Some(Ok(TungMsg::Frame(_))) => {}
                    Some(Ok(TungMsg::Close(_))) | Some(Err(_)) | None => break,
                }
            }
        }
    }
    let _ = up_tx.close().await;
    let _ = client_tx.close().await;
}
