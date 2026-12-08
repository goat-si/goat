//! Test fakes for the device seam (`host::DeviceHost`): an in-process fake `expo-device-hub`
//! and `FakeDeviceHost`, which starts it the way `LocalDeviceHost` starts the real process
//! (hub on `ensure_ready`, stopped by `stop_hub` / `shutdown`).
//!
//! Compiled for this crate's tests and, with the `test-support` feature, for goat2-host tests. Each fake binds its
//! loopback listener before the call that starts it returns, so a test never arms a deadline against a fake that
//! has not started yet (AGENTS.md, tests with a fake child and a short deadline).

use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMsg, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};
use tokio::task::JoinHandle;

use super::host::{DeviceHost, HostPhaseFn};
use super::local_host::LocalHostReady;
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
    /// When set, an Android shutdown request is logged and then held this long before it answers.
    android_shutdown_hold_ms: std::sync::atomic::AtomicU64,
    /// Boot generation per serial: bumped on every boot so each emulator instance has its own id.
    boot_generations: StdMutex<std::collections::HashMap<String, u64>>,
    /// `(serial, reads)`: the emulator on `serial` restarts in place right after that many more
    /// boot id reads (a person restarting it between GOAT's checks).
    restart_after_reads: StdMutex<Option<(String, usize)>>,
    /// When set, every Android shutdown request is logged and rejected.
    reject_android_shutdowns: std::sync::atomic::AtomicBool,
}

impl FakeHubState {
    fn new(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        Arc::new(Self {
            devices: StdMutex::new(devices),
            log: StdMutex::new(FakeHubLog::default()),
            active_streams: AtomicUsize::new(0),
            frames_sent: AtomicUsize::new(0),
            stop: StdMutex::new(watch::channel(false).0),
            android_shutdown_hold_ms: std::sync::atomic::AtomicU64::new(0),
            boot_generations: StdMutex::new(std::collections::HashMap::new()),
            restart_after_reads: StdMutex::new(None),
            reject_android_shutdowns: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Holds every later Android shutdown request for `ms` after logging it, so a test can
    /// cancel a close while its shutdown is in flight.
    pub fn hold_android_shutdowns(&self, ms: u64) {
        self.android_shutdown_hold_ms.store(ms, Ordering::SeqCst);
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

    /// Unplugs `id` from the fake hub's list (a phone that left adb); returns whether it was listed.
    pub fn remove_device(&self, id: &str) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let before = devices.len();
        devices.retain(|d| d.id != id);
        devices.len() != before
    }

    /// Plugs `device` into the fake hub's list (a phone that joined adb).
    pub fn add_device(&self, device: FakeHubDevice) {
        self.bump_boot_generation(&device.id);
        self.devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(device);
    }

    /// Simulates the same AVD restarted on the same serial outside GOAT: same listing, new boot id.
    pub fn restart_in_place(&self, serial: &str) {
        self.bump_boot_generation(serial);
    }

    /// Restarts the emulator on `serial` in place right after `reads` more boot id reads.
    pub fn restart_after_boot_id_reads(&self, serial: &str, reads: usize) {
        *self
            .restart_after_reads
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some((serial.to_owned(), reads));
    }

    /// Makes every later Android shutdown request fail (logged, answered `ok: false`).
    pub fn reject_android_shutdowns(&self) {
        self.reject_android_shutdowns.store(true, Ordering::SeqCst);
    }

    fn bump_boot_generation(&self, serial: &str) {
        *self
            .boot_generations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(serial.to_owned())
            .or_default() += 1;
    }

    /// The boot id of a running emulator on `serial`, `None` when none runs there.
    pub fn boot_id(&self, serial: &str) -> Option<String> {
        let running = self
            .devices()
            .iter()
            .any(|d| d.id == serial && d.booted && d.platform == DevicePlatform::Android);
        let generation = *self
            .boot_generations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(serial)
            .unwrap_or(&0);
        let id = running.then(|| format!("{serial}-boot-{generation}"));
        let restart = {
            let mut pending = self
                .restart_after_reads
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            match pending.as_mut() {
                Some((s, reads)) if s == serial => {
                    *reads = reads.saturating_sub(1);
                    let due = *reads == 0;
                    if due {
                        *pending = None;
                    }
                    due
                }
                _ => false,
            }
        };
        if restart {
            self.bump_boot_generation(serial);
        }
        id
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

    /// Simulates an Android emulator killed outside GOAT (`adb emu kill`, window closed): the running
    /// serial disappears and the AVD is listed again under its name, shut down. Nothing is logged as
    /// a GOAT shutdown.
    pub fn simulate_external_emulator_exit(&self, serial: &str) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let Some(dev) = devices
            .iter_mut()
            .find(|d| d.id == serial && d.platform == DevicePlatform::Android)
        else {
            return false;
        };
        dev.booted = false;
        dev.id = dev.name.clone();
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
        state.bump_boot_generation(serial);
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
    if state.reject_android_shutdowns.load(Ordering::SeqCst) {
        return Json(json!({ "ok": false, "error": "emulator did not stop" }));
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

/// `DeviceHost` backed by the in-process fake hub (no Node.js, no simulator).
pub struct FakeDeviceHost {
    http: reqwest::Client,
    ios_available: bool,
    android_available: bool,
    hub_state: Arc<FakeHubState>,
    hub: AsyncMutex<Option<FakeServer>>,
    hub_starts: AtomicUsize,
    hub_stops: AtomicUsize,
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
            hub: AsyncMutex::new(None),
            hub_starts: AtomicUsize::new(0),
            hub_stops: AtomicUsize::new(0),
        }
    }

    pub fn hub(&self) -> &FakeHubState {
        &self.hub_state
    }

    /// How many times the fake hub was started (a running hub is reused).
    pub fn hub_starts(&self) -> usize {
        self.hub_starts.load(Ordering::SeqCst)
    }

    /// How many times the fake hub was stopped (idle reclamation or shutdown).
    pub fn hub_stops(&self) -> usize {
        self.hub_stops.load(Ordering::SeqCst)
    }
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
            agent_device_installed: false,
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

    async fn stop_hub(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
            self.hub_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn shutdown(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
            self.hub_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn install_tool(&self, _tool: DeviceToolKind) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn emulator_boot_id(&self, serial: &str) -> Option<String> {
        self.hub_state.boot_id(serial)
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

/// Turn device support (and agent device access) off for `service`, as a person's opt-out does. Device support is
/// on by default, so tests of the disabled contract call this first.
pub async fn disable_device_support(service: &DeviceService) {
    let state = service
        .configure(DeviceConfigureInput {
            enabled: Some(false),
            agent_access_enabled: Some(false),
            onboarding_completed: None,
            block_sensitive_apps: None,
            project_agent_access: None,
        })
        .await
        .expect("configure device support off");
    assert_eq!(state.host_status, DeviceHostStatus::Disabled);
}
