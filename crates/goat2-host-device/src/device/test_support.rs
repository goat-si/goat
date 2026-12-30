//! Test fakes for the device seam (`host::DeviceHost`): an in-process fake `expo-device-hub`
//! and `FakeDeviceHost`, which starts it the way `LocalDeviceHost` starts the real process.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMsg, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

#[cfg(test)]
#[cfg(feature = "native-rust-ios")]
pub mod bridge_phone;
mod fake_host;
mod faults;
mod hub_state;

pub use fake_host::{
    FakeDeviceHost, disable_device_support, enable_device_support, usb_control_default_off,
};
pub use faults::FakeAndroidTools;
pub use hub_state::{FakeHubDevice, FakeHubLog, FakeHubState, fake_png, real_png};

use super::DevicePlatform;

/// Interval between MJPEG parts on the fake hub's `stream.mjpeg` route.
pub const FAKE_MJPEG_FRAME_INTERVAL: Duration = Duration::from_millis(20);

fn fake_hub_router(state: Arc<FakeHubState>) -> Router {
    Router::new()
        .route("/readyz", get(|| async { "ok" }))
        .route("/api/devices", get(hub_list))
        .route("/api/devices/boot", post(hub_boot))
        .route("/api/devices/shutdown", post(hub_android_shutdown))
        .route("/api/devices/ws", get(hub_ws_echo))
        .route("/vendor/serve-sim/grid/api/start", post(hub_attach))
        .route("/vendor/serve-sim/grid/api/shutdown", post(hub_shutdown))
        .route("/vendor/serve-sim/api/screenshot", post(hub_screenshot))
        .route("/vendor/serve-emu/api/screenshot", post(hub_screenshot))
        .route("/vendor/serve-sim/helper/ws", get(hub_input_ws))
        .route("/vendor/serve-emu/ws", get(hub_input_ws))
        .route("/vendor/serve-emu/api/devices", get(hub_list))
        .route(
            "/vendor/serve-emu/api/stream-settings",
            get(|| async { Json(json!({ "transport": "webrtc" })) }).post(
                |Json(body): Json<Value>| async move { Json(json!({ "ok": true, "settings": body })) },
            ),
        )
        .route("/vendor/serve-emu/webrtc/offer", post(hub_emu_offer))
        .route("/vendor/serve-emu/webrtc/close", post(hub_emu_close))
        .route("/vendor/serve-sim/helper/{udid}/stream.avcc", get(hub_avcc))
        .route(
            "/vendor/serve-sim/helper/{udid}/stream.mjpeg",
            get(hub_mjpeg),
        )
        .route(
            "/vendor/serve-sim/helper/{udid}/webrtc/offer",
            post(hub_offer),
        )
        .route(
            "/vendor/serve-sim/helper/{udid}/webrtc/close",
            post(hub_close),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            hub_credential_probe,
        ))
        .with_state(state)
}

async fn hub_credential_probe(
    State(state): State<Arc<FakeHubState>>,
    req: Request,
    next: Next,
) -> Response {
    let leaked = req.headers().contains_key(AUTHORIZATION)
        || req.headers().contains_key(COOKIE)
        || req.uri().query().is_some_and(|q| {
            url::form_urlencoded::parse(q.as_bytes()).any(|(k, _)| k == "wsTicket")
        });
    let line = format!(
        "{} {}",
        req.method(),
        req.uri().path_and_query().map_or("", |pq| pq.as_str())
    );
    state.record(|log| {
        log.requests.push(line);
        if leaked {
            log.leaked_credentials += 1;
        }
    });
    next.run(req).await
}

async fn hub_list(State(state): State<Arc<FakeHubState>>) -> Json<Value> {
    let devices = state.devices();
    let pick = |platform: DevicePlatform| -> Vec<Value> {
        devices
            .iter()
            .filter(|d| d.platform == platform)
            .map(FakeHubDevice::to_hub_json)
            .collect()
    };
    if state.fail_android_list.load(Ordering::SeqCst) {
        return Json(json!({
            "simulators": pick(DevicePlatform::Ios),
            "emulators": [],
            "errors": [{ "message": "[android-utils] Failed to list devices:", "error": "fake" }],
        }));
    }
    if state.fail_simulator_list.load(Ordering::SeqCst) {
        let message = "[apple-utils] Failed to list devices:";
        return Json(json!({
            "simulators": [],
            "emulators": pick(DevicePlatform::Android),
            "errors": [{ "message": message }],
        }));
    }
    Json(json!({
        "simulators": pick(DevicePlatform::Ios),
        "emulators": pick(DevicePlatform::Android),
        "errors": [],
    }))
}

fn body_str(body: &Value, key: &str) -> String {
    body.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

async fn hub_boot(State(state): State<Arc<FakeHubState>>, Json(body): Json<Value>) -> Json<Value> {
    let id = body_str(&body, "id");
    state.record(|log| log.boots.push(id.clone()));
    if state.fail_boots.load(Ordering::SeqCst) {
        return Json(json!({ "ok": false, "error": format!("Unable to boot device {id}") }));
    }
    if state.boots_leave_stopped.load(Ordering::SeqCst) {
        return Json(json!({ "ok": true, "id": id }));
    }
    if let Some(serial) = match id.as_str() {
        "goat-dev" => Some("emulator-5554"),
        "Pixel_8_API_35" => Some("emulator-5556"),
        _ => None,
    } {
        let mut devices = state.devices.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(dev) = devices.iter_mut().find(|d| d.id == id) {
            (dev.id, dev.booted) = (serial.into(), true);
            return Json(json!({ "ok": true, "serial": dev.id }));
        }
    }
    Json(if state.set_booted(&id, true) {
        json!({ "ok": true, "id": id })
    } else {
        json!({ "ok": false, "error": format!("Unknown device {id}") })
    })
}

async fn hub_android_shutdown(
    State(state): State<Arc<FakeHubState>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let id = body_str(&body, "id");
    state.record(|log| log.shutdowns.push(id.clone()));
    let hold = state.android_shutdown_hold_ms.load(Ordering::SeqCst);
    if hold > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(hold)).await;
    }
    let mut devices = state.devices.lock().unwrap_or_else(|p| p.into_inner());
    let ok = devices.iter_mut().find(|d| d.id == id).is_some_and(|dev| {
        dev.booted = false;
        if dev.id == "emulator-5554" && dev.name == "goat-dev" {
            dev.id = "goat-dev".into();
        }
        true
    });
    Json(json!({ "ok": ok }))
}

async fn hub_attach(
    State(state): State<Arc<FakeHubState>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let udid = body_str(&body, "udid");
    state.record(|log| log.attaches.push(udid));
    Json(json!({ "ok": true }))
}

async fn hub_shutdown(
    State(state): State<Arc<FakeHubState>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let udid = body_str(&body, "udid");
    state.record(|log| log.shutdowns.push(udid.clone()));
    Json(json!({ "ok": state.set_booted(&udid, false) }))
}

async fn hub_screenshot(State(state): State<Arc<FakeHubState>>, uri: axum::http::Uri) -> Response {
    let device = query_device_param(&uri);
    state.record(|log| log.screenshots.push(device));
    let bytes = state
        .screenshot
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_else(|| fake_png(390, 844));
    ([(CONTENT_TYPE, "image/png")], bytes).into_response()
}

async fn hub_offer(
    State(state): State<Arc<FakeHubState>>,
    AxumPath(udid): AxumPath<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let session = body_str(&body, "sessionId");
    state.record(|log| log.webrtc_offers.push((udid, session)));
    Json(json!({ "type": "answer", "sdp": "v=0\r\ns=fake-hub\r\n" }))
}

async fn hub_close(
    State(state): State<Arc<FakeHubState>>,
    AxumPath(udid): AxumPath<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let session = body_str(&body, "sessionId");
    state.record(|log| log.webrtc_closes.push((udid, session)));
    Json(json!({ "ok": true }))
}

fn query_device_param(uri: &axum::http::Uri) -> String {
    uri.query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "device")
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_default()
}

async fn hub_emu_offer(
    State(state): State<Arc<FakeHubState>>,
    uri: axum::http::Uri,
    Json(body): Json<Value>,
) -> Json<Value> {
    let device = query_device_param(&uri);
    let session = body_str(&body, "sessionId");
    state.record(|log| log.webrtc_offers.push((device, session)));
    Json(json!({ "type": "answer", "sdp": "v=0\r\ns=fake-emu\r\n" }))
}

async fn hub_emu_close(
    State(state): State<Arc<FakeHubState>>,
    uri: axum::http::Uri,
    Json(body): Json<Value>,
) -> Json<Value> {
    let device = query_device_param(&uri);
    let session = body_str(&body, "sessionId");
    state.record(|log| log.webrtc_closes.push((device, session)));
    Json(json!({ "ok": true }))
}

async fn hub_avcc(State(state): State<Arc<FakeHubState>>) -> Response {
    state.active_streams.fetch_add(1, Ordering::SeqCst);
    let stop = state
        .stop
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .subscribe();
    let guard = StreamGuard(state);
    let frames =
        futures_util::stream::unfold((guard, 0u64, stop), |(guard, n, mut stop)| async move {
            if n > 0 {
                tokio::select! {
                    () = tokio::time::sleep(FAKE_MJPEG_FRAME_INTERVAL) => {}
                    _ = stop.changed() => return None,
                }
            }
            if *stop.borrow() {
                return None;
            }
            let seq = guard.0.frames_sent.fetch_add(1, Ordering::SeqCst);
            let payload = format!("avcc-nal-{seq}");
            let mut frame = Vec::with_capacity(5 + payload.len());
            frame.extend_from_slice(&((payload.len() + 1) as u32).to_be_bytes());
            frame.push(0x02);
            frame.extend_from_slice(payload.as_bytes());
            Some((
                Ok::<Bytes, Infallible>(Bytes::from(frame)),
                (guard, n + 1, stop),
            ))
        });
    (
        [(CONTENT_TYPE, "application/octet-stream")],
        Body::from_stream(frames),
    )
        .into_response()
}

async fn hub_ws_echo(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(|mut socket| async move {
        while let Some(Ok(msg)) = socket.recv().await {
            let reply = match msg {
                WsMsg::Text(text) => WsMsg::Text(format!("echo:{text}").into()),
                WsMsg::Binary(bytes) => WsMsg::Binary(bytes),
                WsMsg::Close(_) => break,
                _ => continue,
            };
            if socket.send(reply).await.is_err() {
                break;
            }
        }
    })
}

async fn hub_input_ws(
    State(state): State<Arc<FakeHubState>>,
    uri: axum::http::Uri,
    ws: WebSocketUpgrade,
) -> Response {
    let hook = state
        .before_input_upgrade
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(hook) = hook {
        hook();
    }
    let target = uri
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    let admit = uri.path().ends_with("/helper/ws") && !query_device_param(&uri).is_empty();
    let screen = state
        .sim_screen
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .to_string();
    ws.on_upgrade(move |mut socket| async move {
        if admit {
            let mut config = vec![0x82];
            config.extend_from_slice(screen.as_bytes());
            if socket.send(WsMsg::Binary(config.into())).await.is_err()
                || socket.send(WsMsg::Binary(vec![0x83].into())).await.is_err()
            {
                return;
            }
        }
        while let Some(Ok(msg)) = socket.recv().await {
            let (seen, reply) = match msg {
                WsMsg::Text(text) => (text.to_string(), WsMsg::Text(format!("echo:{text}").into())),
                WsMsg::Binary(bytes) => {
                    let seen = match bytes.split_first() {
                        Some((tag, rest)) => {
                            format!("bin:{tag:02x}:{}", String::from_utf8_lossy(rest))
                        }
                        None => "bin:".to_owned(),
                    };
                    (seen, WsMsg::Binary(bytes))
                }
                WsMsg::Close(_) => {
                    if !state.reset_on_close.load(Ordering::SeqCst) {
                        let _ = futures_util::SinkExt::close(&mut socket).await;
                    }
                    break;
                }
                _ => continue,
            };
            state.record(|log| log.ws_inputs.push((target.clone(), seen)));
            if socket.send(reply).await.is_err() {
                break;
            }
        }
    })
}

struct StreamGuard(Arc<FakeHubState>);

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.active_streams.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn hub_mjpeg(
    State(state): State<Arc<FakeHubState>>,
    AxumPath(udid): AxumPath<String>,
) -> Response {
    state.record(|log| log.mjpeg_streams.push(udid));
    state.active_streams.fetch_add(1, Ordering::SeqCst);
    let stop = state
        .stop
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .subscribe();
    let guard = StreamGuard(state);
    let frames =
        futures_util::stream::unfold((guard, 0u64, stop), |(guard, n, mut stop)| async move {
            if n > 0 {
                tokio::select! {
                    () = tokio::time::sleep(FAKE_MJPEG_FRAME_INTERVAL) => {}
                    _ = stop.changed() => return None,
                }
            }
            if *stop.borrow() {
                return None;
            }
            let seq = guard.0.frames_sent.fetch_add(1, Ordering::SeqCst);
            let jpeg = format!("fake-jpeg-{seq}");
            let part = format!(
                "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n{jpeg}\r\n",
                jpeg.len()
            );
            Some((
                Ok::<Bytes, Infallible>(Bytes::from(part)),
                (guard, n + 1, stop),
            ))
        });
    (
        [(CONTENT_TYPE, "multipart/x-mixed-replace; boundary=frame")],
        Body::from_stream(frames),
    )
        .into_response()
}
