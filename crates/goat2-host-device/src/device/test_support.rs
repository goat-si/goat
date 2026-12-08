//! Test fakes for the device seam (`host::DeviceHost`): an in-process fake `expo-device-hub`, a fake
//! `agent-device` HTTP daemon, and `FakeDeviceHost`, which starts them the way `LocalDeviceHost` starts the real
//! processes (hub on `ensure_ready`, daemon on `ensure_agent_ready`, both stopped by `shutdown`).
//!
//! Compiled for this crate's tests and, with the `test-support` feature, for goat2-host tests. Each fake binds its
//! loopback listener before the call that starts it returns, so a test never arms a deadline against a fake that
//! has not started yet (AGENTS.md, tests with a fake child and a short deadline).

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMsg, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};
use tokio::task::JoinHandle;

use super::agent::{AgentCloseResult, AgentSessionTarget, agent_device_session};
use super::host::{DeviceHost, HostPhaseFn};
use super::local_host::{AgentDaemonEndpoint, LocalHostAgentReady, LocalHostReady};
use super::toolchain::{DeviceHelperPaths, DeviceToolKind};
use super::{
    DeviceConfigureInput, DeviceError, DeviceHostDiagnostics, DeviceHostKind, DeviceHostStatus,
    DeviceHostSummary, DevicePlatform, DevicePlatformAvailability, DeviceService,
    LOCAL_DEVICE_HOST_ID, LOCAL_DEVICE_HOST_LABEL,
};

/// Interval between MJPEG parts on the fake hub's `stream.mjpeg` route.
pub const FAKE_MJPEG_FRAME_INTERVAL: Duration = Duration::from_millis(20);

/// A loopback axum server that stops (graceful shutdown, then abort) when dropped.
struct FakeServer {
    origin: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl FakeServer {
    async fn bind(app: Router) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (shutdown, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Ok(Self {
            origin: format!("http://{addr}"),
            shutdown: Some(shutdown),
            task,
        })
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

fn fake_start_error(what: &str, err: std::io::Error) -> DeviceError {
    DeviceError::host_unavailable(
        LOCAL_DEVICE_HOST_ID,
        format!("Fake {what} could not bind a loopback port: {err}"),
    )
}

/// One device the fake hub lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeHubDevice {
    pub id: String,
    pub name: String,
    pub version: String,
    pub platform: DevicePlatform,
    pub booted: bool,
    pub physical: bool,
}

impl FakeHubDevice {
    /// A shut-down iOS Simulator.
    pub fn ios(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            version: "iOS 26.0".to_owned(),
            platform: DevicePlatform::Ios,
            booted: false,
            physical: false,
        }
    }

    /// A shut-down Android emulator.
    pub fn android(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            version: "Android 15".to_owned(),
            platform: DevicePlatform::Android,
            booted: false,
            physical: false,
        }
    }

    pub fn booted(mut self) -> Self {
        self.booted = true;
        self
    }

    pub fn physical(mut self) -> Self {
        self.physical = true;
        self
    }

    fn to_hub_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "version": self.version,
            "platform": self.platform.as_str(),
            "booted": self.booted,
            "physical": self.physical,
        })
    }
}

/// Requests the fake hub received, in arrival order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeHubLog {
    /// `METHOD path?query` of every request, as the hub received it.
    pub requests: Vec<String>,
    pub boots: Vec<String>,
    pub attaches: Vec<String>,
    pub shutdowns: Vec<String>,
    pub screenshots: Vec<String>,
    pub mjpeg_streams: Vec<String>,
    /// `(udid, sessionId)` of each WebRTC offer.
    pub webrtc_offers: Vec<(String, String)>,
    /// `(udid, sessionId)` of each WebRTC close.
    pub webrtc_closes: Vec<(String, String)>,
    /// Requests that reached the hub carrying `Authorization`, `Cookie` or a `wsTicket` query parameter.
    pub leaked_credentials: usize,
}

/// State of the fake `expo-device-hub`; outlives hub restarts so tests can read what it saw.
pub struct FakeHubState {
    devices: StdMutex<Vec<FakeHubDevice>>,
    log: StdMutex<FakeHubLog>,
    active_streams: AtomicUsize,
    frames_sent: AtomicUsize,
    stop: StdMutex<watch::Sender<bool>>,
}

impl FakeHubState {
    fn new(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        Arc::new(Self {
            devices: StdMutex::new(devices),
            log: StdMutex::new(FakeHubLog::default()),
            active_streams: AtomicUsize::new(0),
            frames_sent: AtomicUsize::new(0),
            stop: StdMutex::new(watch::channel(false).0),
        })
    }

    pub fn log(&self) -> FakeHubLog {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn devices(&self) -> Vec<FakeHubDevice> {
        self.devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// MJPEG responses the hub is still writing (a proxied stream that was cut drops to zero).
    pub fn active_streams(&self) -> usize {
        self.active_streams.load(Ordering::SeqCst)
    }

    /// MJPEG parts the hub has produced so far, over all streams. Each part carries `fake-jpeg-<seq>` with this
    /// hub-wide sequence number, so a part with `seq >= frames_sent()` read at some moment was produced after it.
    pub fn frames_sent(&self) -> usize {
        self.frames_sent.load(Ordering::SeqCst)
    }

    fn record(&self, f: impl FnOnce(&mut FakeHubLog)) {
        f(&mut self.log.lock().unwrap_or_else(|p| p.into_inner()));
    }

    fn set_booted(&self, id: &str, booted: bool) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let Some(dev) = devices.iter_mut().find(|d| d.id == id) else {
            return false;
        };
        dev.booted = booted;
        true
    }

    fn restart_streams(&self) {
        *self.stop.lock().unwrap_or_else(|p| p.into_inner()) = watch::channel(false).0;
    }

    fn stop_streams(&self) {
        let _ = self
            .stop
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(true);
    }
}

/// Smallest PNG header `operations::extract_png` accepts (IHDR + IEND).
pub fn fake_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&0u32.to_be_bytes());
    out
}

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
        .route("/vendor/serve-sim/helper/ws", get(hub_ws_echo))
        .route("/vendor/serve-emu/ws", get(hub_ws_echo))
        .route("/vendor/serve-emu/api/devices", get(hub_list))
        .route(
            "/vendor/serve-emu/api/stream-settings",
            get(|| async { Json(json!({ "transport": "webrtc" })) })
                .post(|Json(body): Json<Value>| async move { Json(json!({ "ok": true, "settings": body })) }),
        )
        .route("/vendor/serve-emu/webrtc/offer", post(hub_emu_offer))
        .route("/vendor/serve-emu/webrtc/close", post(hub_emu_close))
        .route(
            "/vendor/serve-sim/helper/{udid}/stream.avcc",
            get(hub_avcc),
        )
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
    let device = uri
        .query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "device")
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_default();
    state.record(|log| log.screenshots.push(device));
    ([(CONTENT_TYPE, "image/png")], fake_png(390, 844)).into_response()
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

/// Counts one live MJPEG response; dropped with the response body.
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

/// State of the fake `agent-device` HTTP daemon.
pub struct FakeAgentState {
    token: String,
    commands: StdMutex<Vec<Value>>,
}

impl FakeAgentState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            token: format!("fake-daemon-{}", uuid::Uuid::new_v4().simple()),
            commands: StdMutex::new(Vec::new()),
        })
    }

    /// The daemon's own bearer token (only the host and its proxy may hold it).
    pub fn token(&self) -> &str {
        &self.token
    }

    /// `params` of every authorized `/rpc` call, with the token removed.
    pub fn commands(&self) -> Vec<Value> {
        self.commands
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Session names the daemon was asked to close.
    pub fn closed_sessions(&self) -> Vec<String> {
        self.commands()
            .iter()
            .filter(|p| p.get("command").and_then(Value::as_str) == Some("close"))
            .filter_map(|p| p.get("session").and_then(Value::as_str).map(str::to_owned))
            .collect()
    }
}

fn fake_agent_router(state: Arc<FakeAgentState>) -> Router {
    Router::new()
        .route(
            "/health",
            get(|| async {
                Json(json!({
                    "ok": true,
                    "service": "agent-device",
                    "version": "fake",
                    "rpcProtocolVersion": 2,
                }))
            }),
        )
        .route("/rpc", post(agent_rpc))
        .route("/artifacts", get(agent_artifact))
        .route("/artifacts/{id}", get(agent_artifact))
        .with_state(state)
}

/// `GET /artifacts[/<id>]` of the fake daemon: like the real one, it serves any artifact to its own token.
async fn agent_artifact(
    State(state): State<Arc<FakeAgentState>>,
    headers: HeaderMap,
    id: Option<AxumPath<String>>,
) -> (StatusCode, String) {
    let token_ok = headers
        .get("x-agent-device-token")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == state.token);
    match (token_ok, id) {
        (false, _) => (StatusCode::UNAUTHORIZED, String::new()),
        (true, Some(AxumPath(id))) => (StatusCode::OK, format!("bytes-of-{id}")),
        (true, None) => (StatusCode::OK, "inventory".to_owned()),
    }
}

async fn agent_rpc(
    State(state): State<Arc<FakeAgentState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let expected = state.token.as_str();
    let bearer_ok = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|v| v == expected);
    let header_ok = headers
        .get("x-agent-device-token")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == expected);
    let mut params = body.get("params").cloned().unwrap_or(Value::Null);
    let body_ok = params
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|v| v == expected);
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    if !(bearer_ok && header_ok && body_ok) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32001, "message": "Invalid daemon token" },
            })),
        )
            .into_response();
    }
    if let Some(obj) = params.as_object_mut() {
        obj.remove("token");
    }
    // A screenshot returns one downloadable artifact named after its session, as the real daemon's `data.artifacts`;
    // the JSON-RPC id is echoed as given, as the real daemon does.
    let result = match (params["command"].as_str(), params["session"].as_str()) {
        (Some("screenshot"), Some(session)) => json!({
            "ok": true,
            "data": { "artifacts": [{ "artifactId": format!("art-{session}"), "field": "path", "fileName": "shot.png" }] }
        }),
        _ => json!({ "ok": true }),
    };
    let progress = params["meta"]["requestProgress"] == json!("command");
    state
        .commands
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(params);
    let response = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    if !progress {
        return (StatusCode::OK, Json(response)).into_response();
    }
    // meta.requestProgress = "command": NDJSON progress records, then the wrapped final response
    // (`{"type":"response","response":<jsonrpc>}`, matching agent-device request-progress-protocol.js).
    let lines = format!(
        "{}\n{}\n",
        json!({ "type": "progress", "event": { "phase": "capturing" } }),
        json!({ "type": "response", "response": response }),
    );
    (
        StatusCode::OK,
        [(CONTENT_TYPE, "application/x-ndjson")],
        lines,
    )
        .into_response()
}

/// `DeviceHost` backed by the in-process fake hub and fake daemon (no Node.js, no simulator).
pub struct FakeDeviceHost {
    http: reqwest::Client,
    ios_available: bool,
    android_available: bool,
    hub_state: Arc<FakeHubState>,
    agent_state: Arc<FakeAgentState>,
    hub: AsyncMutex<Option<FakeServer>>,
    agent: AsyncMutex<Option<FakeServer>>,
    hub_starts: AtomicUsize,
    hub_stops: AtomicUsize,
    agent_starts: AtomicUsize,
    agent_stops: AtomicUsize,
}

impl FakeDeviceHost {
    /// A host whose iOS platform is available and whose hub lists `devices`.
    pub fn new(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        Arc::new(Self::build(devices, true))
    }

    /// A host without an available iOS platform (as on a machine without Xcode).
    pub fn without_ios() -> Arc<Self> {
        Arc::new(Self::build(Vec::new(), false))
    }

    pub fn with_android(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        let mut host = Self::build(devices, true);
        host.android_available = true;
        Arc::new(host)
    }

    fn build(devices: Vec<FakeHubDevice>, ios_available: bool) -> Self {
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            ios_available,
            android_available: false,
            hub_state: FakeHubState::new(devices),
            agent_state: FakeAgentState::new(),
            hub: AsyncMutex::new(None),
            agent: AsyncMutex::new(None),
            hub_starts: AtomicUsize::new(0),
            hub_stops: AtomicUsize::new(0),
            agent_starts: AtomicUsize::new(0),
            agent_stops: AtomicUsize::new(0),
        }
    }

    pub fn hub(&self) -> &FakeHubState {
        &self.hub_state
    }

    pub fn agent(&self) -> &FakeAgentState {
        &self.agent_state
    }

    /// How many times the fake hub was started (a running hub is reused).
    pub fn hub_starts(&self) -> usize {
        self.hub_starts.load(Ordering::SeqCst)
    }

    /// How many times the fake hub was stopped (idle reclamation or shutdown).
    pub fn hub_stops(&self) -> usize {
        self.hub_stops.load(Ordering::SeqCst)
    }

    /// How many times the fake daemon was started (a running daemon is reused).
    pub fn agent_starts(&self) -> usize {
        self.agent_starts.load(Ordering::SeqCst)
    }

    /// How many times the fake daemon was stopped (idle reclamation or disable/shutdown).
    pub fn agent_stops(&self) -> usize {
        self.agent_stops.load(Ordering::SeqCst)
    }

    pub async fn agent_running(&self) -> bool {
        self.agent.lock().await.is_some()
    }

    fn agent_endpoint(&self, base_url: &str) -> AgentDaemonEndpoint {
        AgentDaemonEndpoint {
            base_url: base_url.to_owned(),
            token: self.agent_state.token.clone(),
            entry_path: PathBuf::from("/fake/agent-device/bin/agent-device.mjs"),
            node_path: PathBuf::from("/fake/bin/node"),
            version: Some("fake".to_owned()),
            pid: None,
        }
    }

    async fn close_via(
        &self,
        base_url: &str,
        token: &str,
        session: &str,
    ) -> Result<reqwest::Response, reqwest::Error> {
        self.http
            .post(format!("{}/rpc", base_url.trim_end_matches('/')))
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header("x-agent-device-token", token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "agent_device.command",
                "params": { "token": token, "command": "close", "session": session },
            }))
            .timeout(Duration::from_secs(10))
            .send()
            .await
    }
}

fn close_failed(message: String) -> DeviceError {
    DeviceError::operation_failed("close agent session", "command_failed", message, true)
}

#[async_trait]
impl DeviceHost for FakeDeviceHost {
    fn http(&self) -> &reqwest::Client {
        &self.http
    }

    fn diagnostics(&self) -> DeviceHostDiagnostics {
        DeviceHostDiagnostics {
            xcrun_available: self.ios_available,
            node_available: true,
            node_path: None,
            platforms: vec![
                self.platform_availability(DevicePlatform::Ios),
                self.platform_availability(DevicePlatform::Android),
            ],
            detail: None,
        }
    }

    fn platform_availability(&self, platform: DevicePlatform) -> DevicePlatformAvailability {
        let available = match platform {
            DevicePlatform::Ios => self.ios_available,
            DevicePlatform::Android => self.android_available,
        };
        DevicePlatformAvailability {
            platform,
            available,
            reason: (!available).then(|| format!("{platform} is off on the fake device host.")),
        }
    }

    async fn summary(&self) -> DeviceHostSummary {
        DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms: vec![
                self.platform_availability(DevicePlatform::Ios),
                self.platform_availability(DevicePlatform::Android),
            ],
            tools: None,
            tool_inspection_error: None,
            hub_installed: true,
            agent_device_installed: true,
        }
    }

    async fn hub_origin(&self) -> Option<String> {
        self.hub.lock().await.as_ref().map(|s| s.origin.clone())
    }

    async fn ensure_ready(&self, on_phase: HostPhaseFn<'_>) -> Result<LocalHostReady, DeviceError> {
        let mut hub = self.hub.lock().await;
        if hub.is_none() {
            on_phase(DeviceHostStatus::Starting, None);
            self.hub_state.restart_streams();
            let server = FakeServer::bind(fake_hub_router(self.hub_state.clone()))
                .await
                .map_err(|err| fake_start_error("device hub", err))?;
            self.hub_starts.fetch_add(1, Ordering::SeqCst);
            *hub = Some(server);
        }
        Ok(LocalHostReady {
            origin: hub.as_ref().map(|s| s.origin.clone()).unwrap_or_default(),
            node_path: None,
            helpers: DeviceHelperPaths::default(),
        })
    }

    async fn ensure_agent_ready(
        &self,
        on_phase: HostPhaseFn<'_>,
    ) -> Result<LocalHostAgentReady, DeviceError> {
        let host = self.ensure_ready(on_phase).await?;
        let mut agent = self.agent.lock().await;
        if agent.is_none() {
            on_phase(DeviceHostStatus::Starting, None);
            let server = FakeServer::bind(fake_agent_router(self.agent_state.clone()))
                .await
                .map_err(|err| fake_start_error("agent-device daemon", err))?;
            self.agent_starts.fetch_add(1, Ordering::SeqCst);
            *agent = Some(server);
        }
        let base_url = agent.as_ref().map(|s| s.origin.clone()).unwrap_or_default();
        Ok(LocalHostAgentReady {
            host,
            agent: self.agent_endpoint(&base_url),
        })
    }

    async fn current_agent_endpoint(&self) -> Option<AgentDaemonEndpoint> {
        let agent = self.agent.lock().await;
        agent.as_ref().map(|s| self.agent_endpoint(&s.origin))
    }

    async fn stop_hub(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
            self.hub_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn stop_agent(&self) {
        if self.agent.lock().await.take().is_some() {
            self.agent_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn shutdown(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
            self.hub_stops.fetch_add(1, Ordering::SeqCst);
        }
        if self.agent.lock().await.take().is_some() {
            self.agent_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn install_tool(&self, _tool: DeviceToolKind) -> Result<(), DeviceError> {
        Ok(())
    }

    /// Mirrors `resolve_agent_close_config`: the host-owned daemon authority first, then the issued per-project
    /// config (through the host's agent proxy), else pending. A daemon that no longer answers counts as absent,
    /// like a dead local daemon pid.
    async fn close_agent_session(
        &self,
        target: &AgentSessionTarget,
        authority: Option<&AgentDaemonEndpoint>,
        issued_config: Option<&Path>,
    ) -> Result<AgentCloseResult, DeviceError> {
        let session = agent_device_session(&target.thread_id, &target.host_id, &target.device_id);
        let (base_url, token) = if let Some(ep) = authority {
            (ep.base_url.clone(), ep.token.clone())
        } else if let Some(path) = issued_config.filter(|p| p.is_file()) {
            let raw = tokio::fs::read_to_string(path)
                .await
                .map_err(|err| close_failed(format!("Could not read agent config: {err}")))?;
            let cfg: Value = serde_json::from_str(&raw)
                .map_err(|err| close_failed(format!("Invalid agent config: {err}")))?;
            (
                body_str(&cfg, "daemonBaseUrl"),
                body_str(&cfg, "daemonAuthToken"),
            )
        } else {
            return Ok(AgentCloseResult::Pending);
        };
        match self.close_via(&base_url, &token, &session).await {
            Ok(resp) if resp.status().is_success() => Ok(AgentCloseResult::Closed),
            Ok(resp) => Err(close_failed(format!(
                "agent-device close was refused with HTTP {}",
                resp.status()
            ))),
            Err(err) if err.is_connect() => Ok(AgentCloseResult::Absent),
            Err(err) => Err(close_failed(format!("agent-device close failed: {err}"))),
        }
    }
}

/// Turn device support on for `service` (onboarding done, agent access as given). `DeviceService::configure` lists
/// devices afterwards, so a `FakeDeviceHost` hub is running and its devices are in the state when this returns.
pub async fn enable_device_support(service: &DeviceService, agent_access: bool) {
    let state = service
        .configure(DeviceConfigureInput {
            enabled: Some(true),
            agent_access_enabled: Some(agent_access),
            onboarding_completed: Some(true),
            block_sensitive_apps: None,
            project_agent_access: None,
        })
        .await
        .expect("configure device support");
    assert_eq!(
        state.host_status,
        DeviceHostStatus::Ready,
        "fake device host did not become ready: {:?}",
        state.host_status_detail
    );
}
