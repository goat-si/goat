//! Native backend against an in-process fake `agent-iphone` daemon (UDS NDJSON + loopback
//! WebSocket), plus the daemon supervisor against a fake `serve` executable.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use goat2_phone::{ActionEffect, PhoneError};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::{
    Message as TungMsg, client::IntoClientRequest, handshake::server,
};

use super::native_backend_tests::{
    NATIVE_AGENT_TOKEN, NATIVE_OP_TOKEN, NATIVE_UDID, spawn_native_app,
};
use super::native_backend_uds::{
    ScreenFingerprint, fingerprint_diff, parse_installed_apps, parse_lock_state, screen_fingerprint,
};
use super::native_daemon::{
    DaemonConfig, DaemonWsEndpoint, NativeDaemon, START_RETRY_BACKOFF, native_auto_install,
    parse_ready_line, read_token_file, reserve_runtime_dir,
};
use super::native_input::reply_to_effect;
use super::*;

const WS_TOKEN: &str = "fake-daemon-ws-token-0123456789";
const FAKE_PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-pixels";

fn attached_backend(socket: &Path, ws: Option<DaemonWsEndpoint>) -> NativeRustIosBackend {
    NativeRustIosBackend::build(
        Arc::new(goat2_phone::Goat2PhoneAdapter::with_sidecar_socket(socket)),
        true,
        true,
        true,
        ws.map(native_backend::DaemonLink::Fixed),
    )
}

fn supervised_backend(daemon: NativeDaemon) -> NativeRustIosBackend {
    let daemon = Arc::new(daemon);
    NativeRustIosBackend::build(
        Arc::new(goat2_phone::Goat2PhoneAdapter::with_sidecar_socket(
            daemon.socket_path(),
        )),
        true,
        true,
        true,
        Some(native_backend::DaemonLink::Supervised(daemon)),
    )
}

/// WebSocket requests the fake daemon saw: path with query, Authorization header.
type WsRequests = Arc<StdMutex<Vec<(String, Option<String>)>>>;

/// What the fake daemon reports; tests flip these while a backend talks to it.
struct FakeState {
    /// `observe` → `detail.locked` (`None` omits the key) for observe number `n`.
    observe_locked: StdMutex<Box<dyn Fn(usize) -> Option<bool> + Send>>,
    observe_bundle: StdMutex<Box<dyn Fn(usize) -> &'static str + Send>>,
    observe_count: AtomicUsize,
    lock_state: StdMutex<&'static str>,
    /// The daemon never answers `lock_state` (seen on alpha.2 hardware).
    lock_state_hangs: std::sync::atomic::AtomicBool,
    epoch: AtomicU64,
    granted: StdMutex<bool>,
    /// Owner of the current lease (`control status` reports it, like the daemon).
    owner: StdMutex<Option<String>>,
    paused: StdMutex<bool>,
    keep_awake_unsupported: std::sync::atomic::AtomicBool,
    screenshot_supported: std::sync::atomic::AtomicBool,
    screenshot_secure: std::sync::atomic::AtomicBool,
    screenshot_curtain: std::sync::atomic::AtomicBool,
    /// The `screenshot` answer carries no picture.
    screenshot_withheld: std::sync::atomic::AtomicBool,
    lock_banner: std::sync::atomic::AtomicBool,
    challenge_pending: std::sync::atomic::AtomicBool,
    /// Id of the pending challenge (each begin opens a new one and replaces the previous).
    challenge_id: AtomicU64,
    /// The held begin is applied but answered with an error.
    begin_reply_error: std::sync::atomic::AtomicBool,
    hold_begin: std::sync::atomic::AtomicBool,
    /// Hold a begin before applying it (nothing pending yet).
    hold_before_apply: std::sync::atomic::AtomicBool,
    hold_resume: std::sync::atomic::AtomicBool,
    release_begin: tokio::sync::Notify,
    release_resume: tokio::sync::Notify,
    /// The next this many `control release` requests are dropped unanswered (a transport
    /// failure; the lease stays).
    fail_releases: AtomicUsize,
    video_support: StdMutex<Option<bool>>,
    /// Methods answered with this error envelope (code, message) instead of their result.
    method_errors: StdMutex<std::collections::HashMap<String, (&'static str, String)>>,
}

pub(super) struct FakeDaemon {
    _dir: tempfile::TempDir,
    socket: PathBuf,
    pub(super) endpoint: DaemonWsEndpoint,
    state: Arc<FakeState>,
    uds_calls: Arc<StdMutex<Vec<(String, Value)>>>,
    ws_requests: WsRequests,
    input_messages: Arc<StdMutex<Vec<Value>>>,
    stream_frame: Vec<u8>,
}

impl FakeDaemon {
    pub(super) async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("d.sock");
        let state = Arc::new(FakeState {
            observe_locked: StdMutex::new(Box::new(|_| Some(false))),
            observe_bundle: StdMutex::new(Box::new(|_| "com.apple.springboard")),
            observe_count: AtomicUsize::new(0),
            lock_state: StdMutex::new("unlocked"),
            lock_state_hangs: std::sync::atomic::AtomicBool::new(false),
            epoch: AtomicU64::new(1),
            granted: StdMutex::new(false),
            owner: StdMutex::new(None),
            paused: StdMutex::new(false),
            keep_awake_unsupported: std::sync::atomic::AtomicBool::new(false),
            screenshot_supported: std::sync::atomic::AtomicBool::new(false),
            screenshot_secure: std::sync::atomic::AtomicBool::new(false),
            screenshot_curtain: std::sync::atomic::AtomicBool::new(false),
            screenshot_withheld: std::sync::atomic::AtomicBool::new(false),
            lock_banner: std::sync::atomic::AtomicBool::new(false),
            challenge_pending: std::sync::atomic::AtomicBool::new(false),
            challenge_id: AtomicU64::new(0),
            begin_reply_error: std::sync::atomic::AtomicBool::new(false),
            hold_begin: std::sync::atomic::AtomicBool::new(false),
            hold_before_apply: std::sync::atomic::AtomicBool::new(false),
            hold_resume: std::sync::atomic::AtomicBool::new(false),
            release_begin: tokio::sync::Notify::new(),
            release_resume: tokio::sync::Notify::new(),
            fail_releases: AtomicUsize::new(0),
            video_support: StdMutex::new(None),
            method_errors: StdMutex::new(std::collections::HashMap::new()),
        });
        let uds_calls = Arc::new(StdMutex::new(Vec::new()));
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        {
            let (state, calls) = (state.clone(), uds_calls.clone());
            tokio::spawn(async move {
                while let Ok((conn, _)) = listener.accept().await {
                    let (state, calls) = (state.clone(), calls.clone());
                    tokio::spawn(async move {
                        let (rd, mut wr) = conn.into_split();
                        let mut line = String::new();
                        if BufReader::new(rd).read_line(&mut line).await.is_err() {
                            return;
                        }
                        let req: Value = serde_json::from_str(&line).unwrap();
                        let method = req["method"].as_str().unwrap_or("").to_owned();
                        let params = req["params"].clone();
                        calls.lock().unwrap().push((method.clone(), params.clone()));
                        if method == "control"
                            && params["action"] == "release"
                            && state
                                .fail_releases
                                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                                    n.checked_sub(1)
                                })
                                .is_ok()
                        {
                            return;
                        }
                        let resp = match handle_uds(&state, &method, &params).await {
                            Ok(result) => json!({"id": req["id"], "ok": true, "result": result}),
                            Err((code, message)) => json!({
                                "id": req["id"], "ok": false,
                                "error": {"code": code, "message": message}
                            }),
                        };
                        let _ = wr.write_all(format!("{resp}\n").as_bytes()).await;
                    });
                }
            });
        }

        let stream_frame = super::hevc::encode_webcodecs_frame(
            4242,
            super::hevc::WEBCODECS_FLAG_KEYFRAME | super::hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
            &[0, 0, 0, 1, 0x40, 1, 0x0c],
        );
        let ws_requests = Arc::new(StdMutex::new(Vec::new()));
        let input_messages = Arc::new(StdMutex::new(Vec::new()));
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        {
            let (requests, inputs, frame) = (
                ws_requests.clone(),
                input_messages.clone(),
                stream_frame.clone(),
            );
            tokio::spawn(async move {
                while let Ok((stream, _)) = tcp.accept().await {
                    let (requests, inputs, frame) =
                        (requests.clone(), inputs.clone(), frame.clone());
                    tokio::spawn(async move {
                        let seen = Arc::new(StdMutex::new(String::new()));
                        let seen_cb = seen.clone();
                        let requests_cb = requests.clone();
                        #[allow(
                            clippy::result_large_err,
                            reason = "tungstenite fixes the handshake callback error type"
                        )]
                        let callback = move |req: &server::Request, resp: server::Response| {
                            let uri = req.uri().to_string();
                            let auth = req
                                .headers()
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            requests_cb
                                .lock()
                                .unwrap()
                                .push((uri.clone(), auth.clone()));
                            *seen_cb.lock().unwrap() = uri;
                            if auth.as_deref() != Some(&format!("Bearer {WS_TOKEN}")) {
                                let mut denied = server::ErrorResponse::new(None);
                                *denied.status_mut() = axum::http::StatusCode::UNAUTHORIZED;
                                return Err(denied);
                            }
                            Ok(resp)
                        };
                        let Ok(mut ws) =
                            tokio_tungstenite::accept_hdr_async(stream, callback).await
                        else {
                            return;
                        };
                        let path = seen.lock().unwrap().clone();
                        if path.starts_with("/stream") {
                            let _ = ws.send(TungMsg::Binary(frame.into())).await;
                            while let Some(Ok(msg)) = ws.next().await {
                                if matches!(msg, TungMsg::Close(_)) {
                                    break;
                                }
                            }
                        } else if path.starts_with("/input") {
                            while let Some(Ok(msg)) = ws.next().await {
                                let TungMsg::Text(t) = msg else { continue };
                                let msg = serde_json::from_str::<Value>(t.as_str()).unwrap();
                                let silent = msg["event"]["text"] == "no-reply";
                                inputs.lock().unwrap().push(msg);
                                if silent {
                                    continue;
                                }
                                let _ = ws
                                    .send(TungMsg::Text(r#"{"ok":true,"effect":"done"}"#.into()))
                                    .await;
                            }
                        }
                    });
                }
            });
        }
        Self {
            _dir: dir,
            socket,
            endpoint: DaemonWsEndpoint {
                addr,
                token: WS_TOKEN.into(),
            },
            state,
            uds_calls,
            ws_requests,
            input_messages,
            stream_frame,
        }
    }

    fn backend(&self) -> NativeRustIosBackend {
        attached_backend(&self.socket, Some(self.endpoint.clone()))
    }

    /// Answers `method` with the error envelope `(code, message)` until cleared with `None`.
    fn fail_method(&self, method: &str, error: Option<(&'static str, &str)>) {
        let mut errors = self.state.method_errors.lock().unwrap();
        match error {
            Some((code, message)) => {
                errors.insert(method.to_owned(), (code, message.to_owned()));
            }
            None => {
                errors.remove(method);
            }
        }
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        self.uds_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn set_observe(
        &self,
        locked: impl Fn(usize) -> Option<bool> + Send + 'static,
        bundle: impl Fn(usize) -> &'static str + Send + 'static,
    ) {
        *self.state.observe_locked.lock().unwrap() = Box::new(locked);
        *self.state.observe_bundle.lock().unwrap() = Box::new(bundle);
        self.state.observe_count.store(0, Ordering::SeqCst);
    }
}

async fn handle_uds(
    state: &FakeState,
    method: &str,
    params: &Value,
) -> Result<Value, (&'static str, String)> {
    let not_found = || ("method_not_found", "unknown UDS method".to_owned());
    if let Some(err) = state.method_errors.lock().unwrap().get(method).cloned() {
        return Err(err);
    }
    match method {
        "status" => Ok(json!({
            "capabilities": { "backgroundObserve": true }
        })),
        "refresh_devices" | "list_devices" => Ok(json!({"devices": [{
            "deviceId": NATIVE_UDID, "hostId": "local-usbmuxd", "platform": "physical_ios",
            "supportsHevcStream": *state.video_support.lock().unwrap(),
            "name": "iPhone", "osVersion": "27.3", "transport": "usb", "locked": null,
            "orientation": "portrait", "scaleFactor": 3.0
        }]})),
        "observe" => {
            let n = state.observe_count.fetch_add(1, Ordering::SeqCst);
            let mut detail = json!({
                "deviceId": NATIVE_UDID, "snapshotId": format!("snap-{n}"),
                "platform": "physical_ios", "orientation": "portrait",
                "foregroundBundle": (state.observe_bundle.lock().unwrap())(n),
                "secureScreenDetected": false, "privacyCurtainActive": false, "elements": []
            });
            if let Some(locked) = (state.observe_locked.lock().unwrap())(n) {
                detail["locked"] = json!(locked);
            }
            if state.lock_banner.load(Ordering::SeqCst) {
                detail["banners"] = json!(["device_locked"]);
            }
            if params["includeImage"] == true {
                use base64::Engine as _;
                detail["screenshotBase64"] =
                    json!(base64::engine::general_purpose::STANDARD.encode(FAKE_PNG));
            }
            Ok(
                json!({"verdict": "confirmed", "effect": "done", "snapshotId": format!("snap-{n}"),
                "errorCode": null, "nothingSent": false, "detail": detail}),
            )
        }
        "act" if state.challenge_pending.load(Ordering::SeqCst) => Err((
            "wait_auth_pending",
            "human authentication is pending".into(),
        )),
        "act" => Ok(
            json!({"verdict": "confirmed", "effect": "done", "snapshotId": null,
            "errorCode": null, "nothingSent": false, "detail": {}}),
        ),
        "control" => match params["action"].as_str() {
            Some("grant") => {
                if *state.paused.lock().unwrap() {
                    return Err(("control_locked", "paused".into()));
                }
                *state.granted.lock().unwrap() = true;
                *state.owner.lock().unwrap() = params["owner"].as_str().map(str::to_owned);
                let epoch = state.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(
                    json!({"deviceId": NATIVE_UDID, "owner": params["owner"], "controlEpoch": epoch}),
                )
            }
            // Daemon `claim`: refused while another owner holds an unexpired lease.
            Some("claim") => {
                if *state.paused.lock().unwrap() {
                    return Err(("control_paused", "paused".into()));
                }
                let owner = params["owner"].as_str().unwrap_or("uds-client").to_owned();
                let mut held_by = state.owner.lock().unwrap();
                if *state.granted.lock().unwrap() && held_by.as_deref() != Some(owner.as_str()) {
                    return Err(("control_lock_denied", "already held".into()));
                }
                *state.granted.lock().unwrap() = true;
                *held_by = Some(owner.clone());
                let epoch = state.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"deviceId": NATIVE_UDID, "owner": owner, "controlEpoch": epoch}))
            }
            // Daemon `release`: owner and epoch, when given, must match the current lease.
            Some("release") => {
                if let Some(expected) = params["controlEpoch"].as_u64()
                    && expected != state.epoch.load(Ordering::SeqCst)
                {
                    return Err(("stale_control_epoch", "stale".into()));
                }
                let mut held_by = state.owner.lock().unwrap();
                if let Some(owner) = params["owner"].as_str()
                    && *state.granted.lock().unwrap()
                    && held_by.as_deref() != Some(owner)
                {
                    return Err(("control_lock_denied", "owner mismatch".into()));
                }
                *state.granted.lock().unwrap() = false;
                *held_by = None;
                let epoch = state.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"deviceId": NATIVE_UDID, "controlEpoch": epoch, "allowControl": false}))
            }
            Some("revoke") => {
                *state.granted.lock().unwrap() = false;
                *state.owner.lock().unwrap() = None;
                let epoch = state.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"deviceId": NATIVE_UDID, "controlEpoch": epoch}))
            }
            Some("pause") => {
                *state.paused.lock().unwrap() = true;
                *state.granted.lock().unwrap() = false;
                *state.owner.lock().unwrap() = None;
                let epoch = state.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"deviceId": NATIVE_UDID, "controlEpoch": epoch}))
            }
            Some("resume") => {
                *state.paused.lock().unwrap() = false;
                let epoch = state.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"deviceId": NATIVE_UDID, "controlEpoch": epoch}))
            }
            Some("status") => {
                let granted = *state.granted.lock().unwrap();
                let paused = *state.paused.lock().unwrap();
                Ok(
                    json!({"deviceId": NATIVE_UDID, "allowControl": granted, "paused": paused,
                    "owner": if granted { json!(*state.owner.lock().unwrap()) } else { Value::Null },
                    "controlEpoch": state.epoch.load(Ordering::SeqCst)}),
                )
            }
            _ => Err(("invalid_argument", "action".into())),
        },
        "lock_state" => {
            if state.lock_state_hangs.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            Ok(json!({"deviceId": NATIVE_UDID, "lockState": *state.lock_state.lock().unwrap()}))
        }
        "screenshot" => {
            if !state.screenshot_supported.load(Ordering::SeqCst) {
                return Err(not_found());
            }
            use base64::Engine as _;
            let mut resp = json!({
                "deviceId": NATIVE_UDID,
                "pngBase64": base64::engine::general_purpose::STANDARD.encode(FAKE_PNG),
                "secureScreenDetected": state.screenshot_secure.load(Ordering::SeqCst),
                "privacyCurtainActive": state.screenshot_curtain.load(Ordering::SeqCst),
            });
            if state.screenshot_withheld.load(Ordering::SeqCst) {
                resp["pngBase64"] = Value::Null;
            }
            if let Some(locked) = (state.observe_locked.lock().unwrap())(0) {
                resp["locked"] = json!(locked);
            }
            if state.lock_banner.load(Ordering::SeqCst) {
                resp["banners"] = json!(["device_locked"]);
            }
            Ok(resp)
        }
        "keep_awake" => {
            if state.keep_awake_unsupported.load(Ordering::SeqCst) {
                return Err(not_found());
            }
            match params["action"].as_str() {
                // alpha.7 `uds.rs` keep_awake: `controlEpoch` of the active lease, or
                // `readOnly: true` (refused while paused); neither is `missing_control_epoch`.
                Some("start") => {
                    if let Some(epoch) = params.get("controlEpoch") {
                        if !*state.granted.lock().unwrap() {
                            return Err(("missing_control_epoch", "no lease".into()));
                        }
                        if epoch.as_u64() != Some(state.epoch.load(Ordering::SeqCst)) {
                            return Err(("stale_control_epoch", "stale".into()));
                        }
                    } else if params["readOnly"] == true {
                        if *state.paused.lock().unwrap() {
                            return Err(("control_locked", "device is paused".into()));
                        }
                    } else {
                        return Err((
                            "missing_control_epoch",
                            "keep_awake start requires controlEpoch or readOnly: true".into(),
                        ));
                    }
                    Ok(json!({"deviceId": NATIVE_UDID, "keepAwakeActive": true, "verified": true}))
                }
                Some("stop") => Ok(json!({"deviceId": NATIVE_UDID, "keepAwakeActive": false})),
                _ => Err(("invalid_argument", "action".into())),
            }
        }
        "list_apps" => Ok(json!({"apps": [
            {"bundleId": "com.example.notes", "name": "Notes", "version": "2.1"},
            {"bundleIdentifier": "com.example.bare"}
        ]})),
        "springboard_icons" => Err((
            "unimplemented",
            "springboard_icons is not implemented".into(),
        )),
        "pair_wifi" => Ok(json!({"verifiedUdid": NATIVE_UDID, "osVersion": "27.3"})),
        "wait_auth" => match params["action"].as_str() {
            Some("status") => Ok(json!({"deviceId": NATIVE_UDID,
            "pending": if state.challenge_pending.load(Ordering::SeqCst) {
                json!({"challengeId": format!("wa_{}", state.challenge_id.load(Ordering::SeqCst))})
            } else {
                Value::Null
            }})),
            Some("begin") => {
                if state.hold_before_apply.load(Ordering::SeqCst) {
                    state.release_begin.notified().await;
                }
                let id = state.challenge_id.fetch_add(1, Ordering::SeqCst) + 1;
                state.challenge_pending.store(true, Ordering::SeqCst);
                if state.hold_begin.load(Ordering::SeqCst) {
                    state.release_begin.notified().await;
                    if state.begin_reply_error.swap(false, Ordering::SeqCst) {
                        return Err(("transport_error", "reply lost".into()));
                    }
                }
                Ok(json!({"deviceId": NATIVE_UDID, "hidReleased": true,
                    "hostResumeToken": format!("wrt_{id}"),
                    "challenge": {"challengeId": format!("wa_{id}"), "intentDigest": format!("digest-{id}")}}))
            }
            Some("resume") => {
                if state.hold_resume.load(Ordering::SeqCst) {
                    state.release_resume.notified().await;
                }
                let id = state.challenge_id.load(Ordering::SeqCst);
                if state.challenge_pending.load(Ordering::SeqCst)
                    && params["resumeToken"] == format!("wrt_{id}")
                    && params["intentDigest"] == format!("digest-{id}")
                {
                    state.challenge_pending.store(false, Ordering::SeqCst);
                    Ok(json!({"verdict": "confirmed", "effect": "done", "detail": {}}))
                } else {
                    Err(("wait_auth_invalid_token", "bad token".into()))
                }
            }
            _ => Err(("invalid_argument", "action".into())),
        },
        "stop_video" => Ok(json!({"deviceId": NATIVE_UDID, "active": false})),
        _ => Err(not_found()),
    }
}

async fn read_json(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("reply in time")
            .expect("socket open")
            .expect("frame ok");
        if let TungMsg::Text(t) = msg {
            return serde_json::from_str(t.as_str()).unwrap();
        }
    }
}

/// Red before: the native backend refused every stream endpoint (`sidecar_unavailable`), and the
/// web client asks for `format=annexb`. Now the viewer gets the daemon's GHEV frames byte-for-byte
/// from `/stream?deviceId=` with the daemon's bearer token, and the viewer keeps the phone awake
/// under a daemon lease.
#[tokio::test]
async fn native_viewer_relays_daemon_stream_for_annexb_clients() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    let (_base, port, _service, media_tickets, _input, server) = spawn_native_app(backend).await;
    let ticket = media_tickets.mint(Some("goat2://app".into())).unwrap();
    let mut req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{NATIVE_UDID}/stream.hevc?format=annexb&wsTicket={}",
        ticket.ticket
    )
    .into_client_request()
    .unwrap();
    req.headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut viewer, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("viewer opens");
    let frame = loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), viewer.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        match msg {
            TungMsg::Binary(b) => break b,
            TungMsg::Text(t) => panic!("unexpected text from stream: {t}"),
            _ => {}
        }
    };
    assert_eq!(
        frame.as_ref(),
        fake.stream_frame.as_slice(),
        "GHEV frame relayed unchanged"
    );

    let requests = fake.ws_requests.lock().unwrap().clone();
    assert_eq!(
        requests,
        vec![(
            format!("/stream?deviceId={NATIVE_UDID}"),
            Some(format!("Bearer {WS_TOKEN}"))
        )]
    );
    let keep_awake = fake.calls("keep_awake");
    assert_eq!(keep_awake.len(), 1, "viewing engages keep-awake once");
    assert_eq!(keep_awake[0]["action"], "start");
    assert!(
        keep_awake[0].get("controlEpoch").is_none(),
        "read-only viewing keep-awake must not attach a controlEpoch"
    );
    assert!(
        !fake.calls("control").iter().any(|p| p["action"] == "grant"),
        "read-only viewing keep-awake must never call control/grant"
    );
    server.abort();
}

/// MJPEG does not exist on the daemon: refused, not silently served as HEVC.
#[tokio::test]
async fn native_stream_refuses_mjpeg_and_requires_a_daemon() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    let ep = backend
        .stream_ws_endpoint_for_format(NATIVE_UDID, "hvcc")
        .await
        .unwrap();
    assert_eq!(
        ep.url,
        format!("ws://{}/stream?deviceId={NATIVE_UDID}", fake.endpoint.addr)
    );
    assert_eq!(ep.bearer_token, WS_TOKEN);
    let err = backend
        .stream_ws_endpoint_for_format(NATIVE_UDID, "mjpeg")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code(), "invalid_input");
    // Raised curtain: no pixels, no endpoint; the refusal names the curtain, not the control
    // setting (#6351).
    backend.adapter().privacy_curtain().set_global_curtain(true);
    let err = backend.stream_ws_endpoint(NATIVE_UDID).await.err().unwrap();
    assert_eq!(err.code(), "privacy_curtain_active");
}

/// Red before: live touch went to a UDS `live_input` method the daemon does not have
/// (`method_not_found`). Now it is a `{deviceId, controlEpoch, event}` message on `/input`.
/// Also red before: with the lock state unknown (observation silent, daemon `unknown`, or no
/// answer at all) the backend reported "unlocked" and let control through.
#[tokio::test]
async fn native_live_touch_uses_daemon_input_and_unknown_lock_fails_closed() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    let (base, port, _service, _media, _input, server) = spawn_native_app(backend.clone()).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let res = http
        .post(format!(
            "{base}/api/device/physical-ios/{NATIVE_UDID}/control-mode"
        ))
        .header("Origin", "goat2://app")
        .bearer_auth(NATIVE_OP_TOKEN)
        .json(&json!({"allowControl": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let ticket: Value = http
        .post(format!("{base}/api/device/physical-ios/input-ticket"))
        .header("Origin", "goat2://app")
        .bearer_auth(NATIVE_OP_TOKEN)
        .json(&json!({"udid": NATIVE_UDID}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{NATIVE_UDID}/input?inputTicket={}",
        ticket["ticket"].as_str().unwrap()
    )
    .into_client_request()
    .unwrap();
    req.headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();

    async fn touch(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        payload: Value,
    ) -> Value {
        ws.send(TungMsg::Text(payload.to_string().into()))
            .await
            .unwrap();
        read_json(ws).await
    }

    let begin = json!({"type": "touchBegin", "contactId": 0, "x": 0.5, "y": 0.5});
    assert_eq!(touch(&mut ws, begin.clone()).await["ok"], true);
    assert_eq!(
        touch(
            &mut ws,
            json!({"type": "touchEnd", "contactId": 0, "x": 0.5, "y": 0.5})
        )
        .await["ok"],
        true
    );
    let sent = fake.input_messages.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["deviceId"], NATIVE_UDID);
    assert_eq!(
        sent[0]["controlEpoch"],
        fake.state.epoch.load(Ordering::SeqCst)
    );
    assert_eq!(sent[0]["event"]["type"], "touchBegin");
    assert_eq!(sent[1]["event"]["type"], "touchEnd");
    assert!(fake.calls("live_input").is_empty(), "no UDS live_input");

    // Same daemon and lock, distinct authenticated principals. An owner can use the keypad
    // through an agent curtain without lowering it, even when lock state is unknown.
    let curtain = backend.adapter().privacy_curtain();
    curtain.set_device_curtain(NATIVE_UDID, true);
    for daemon in ["locked", "unknown"] {
        *fake.state.lock_state.lock().unwrap() = daemon;
        assert_eq!(touch(&mut ws, begin.clone()).await["ok"], true);
        assert_eq!(
            touch(
                &mut ws,
                json!({"type": "touchEnd", "contactId": 0, "x": 0.5, "y": 0.5})
            )
            .await["ok"],
            true
        );
    }
    assert_eq!(fake.input_messages.lock().unwrap().len(), 6);
    assert!(curtain.is_active(NATIVE_UDID));
    let mut agent_req =
        format!("ws://127.0.0.1:{port}/api/device/physical-ios/{NATIVE_UDID}/input")
            .into_client_request()
            .unwrap();
    agent_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    agent_req.headers_mut().insert(
        "Authorization",
        format!("Bearer {NATIVE_AGENT_TOKEN}").parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(agent_req).await.unwrap();
    assert_eq!(touch(&mut ws, begin.clone()).await["code"], "device_paused");
    curtain.set_device_curtain(NATIVE_UDID, false);

    // Unlocked needs the observation AND the daemon to say so explicitly; every other
    // combination refuses and sends nothing. A real lock signal is device_locked; silence or
    // "unknown" is the retryable lock_state_unknown (red before: all were device_locked).
    for (observed, daemon, code) in [
        (None, "unknown", "lock_state_unknown"),
        (None, "unlocked", "lock_state_unknown"),
        (Some(false), "locked", "device_locked"),
        (Some(false), "unknown", "lock_state_unknown"),
        (Some(true), "unlocked", "device_locked"),
    ] {
        fake.set_observe(move |_| observed, |_| "com.apple.springboard");
        *fake.state.lock_state.lock().unwrap() = daemon;
        let refused = touch(&mut ws, begin.clone()).await;
        assert_eq!(refused["code"], code, "{observed:?} + {daemon}");
    }
    // Daemon does not answer (alpha.2 hardware hangs here): refused within the bound.
    fake.set_observe(|_| Some(false), |_| "com.apple.springboard");
    *fake.state.lock_state.lock().unwrap() = "unlocked";
    fake.state.lock_state_hangs.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let refused = touch(&mut ws, begin.clone()).await;
    assert_eq!(refused["code"], "lock_state_unknown");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "lock query is bounded"
    );
    assert_eq!(
        fake.input_messages.lock().unwrap().len(),
        6,
        "no agent input sent while not known unlocked"
    );
    // Daemon says unlocked: allowed again.
    fake.state.lock_state_hangs.store(false, Ordering::SeqCst);
    assert_eq!(touch(&mut ws, begin).await["ok"], true);
    server.abort();
}

/// Red before: list_apps returned an empty list, springboard_icons an empty layout and pair_wifi
/// "paired" without asking anything. Now each asks the daemon and reports what it says.
#[tokio::test]
async fn native_daemon_methods_are_wired_and_never_fake_success() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();

    let apps = backend.list_apps(NATIVE_UDID).await.unwrap();
    assert_eq!(apps.len(), 2);
    assert_eq!(apps[0].bundle_id, "com.example.notes");
    assert_eq!(apps[0].version.as_deref(), Some("2.1"));
    assert_eq!(apps[1].name, "com.example.bare");

    let err = backend.springboard_icons(NATIVE_UDID).await.err().unwrap();
    assert_eq!(err.code(), "upstream_error", "{err:?}");

    let err = backend.pair_wifi(NATIVE_UDID, None).await.err().unwrap();
    assert_eq!(err.code(), "invalid_input");
    let paired = backend
        .pair_wifi(NATIVE_UDID, Some("192.168.1.42"))
        .await
        .unwrap();
    assert!(paired.paired);
    assert_eq!(paired.address.as_deref(), Some("192.168.1.42"));
    assert_eq!(fake.calls("pair_wifi")[0]["endpoint"], "192.168.1.42");

    // Read-only keep-awake never grants control; attaches controlEpoch only when already granted.
    assert!(backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    assert!(
        !fake.calls("control").iter().any(|p| p["action"] == "grant"),
        "read-only keep-awake must never invoke control/grant"
    );
    assert!(fake.calls("keep_awake")[0].get("controlEpoch").is_none());
    assert!(!backend.set_keep_awake(NATIVE_UDID, false).await.unwrap());
    assert_eq!(fake.calls("keep_awake")[1]["action"], "stop");

    // When a control lease is already held, keep-awake forwards its controlEpoch without re-granting.
    let lease = backend
        .adapter()
        .grant_control(NATIVE_UDID, "test-owner")
        .await
        .unwrap();
    assert!(backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    assert_eq!(
        fake.calls("keep_awake")[2]["controlEpoch"],
        lease.control_epoch
    );

    // Older sidecars lacking `keep_awake` (`method_not_found`) degrade gracefully to Ok(false).
    fake.state
        .keep_awake_unsupported
        .store(true, Ordering::SeqCst);
    assert!(!backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    assert!(!backend.set_keep_awake(NATIVE_UDID, false).await.unwrap());
    fake.state
        .keep_awake_unsupported
        .store(false, Ordering::SeqCst);

    backend.stop_media_stream(NATIVE_UDID, true).await.unwrap();
    assert_eq!(fake.calls("stop_video").len(), 1);
}

/// wait_auth settles only on known-unlocked AND evidence the human got through: a lock that
/// cleared, or (already unlocked) the screen moving on. The daemon challenge is always resumed.
#[tokio::test]
async fn native_wait_auth_needs_evidence_and_always_resumes_the_challenge() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    let opts = |timeout_ms| WaitAuthOptions {
        timeout_ms,
        status_bar_fraction: 0.06,
        diff_threshold: 0.5,
    };

    // Locked, then unlocked: settled.
    fake.set_observe(|n| Some(n < 2), |_| "com.apple.springboard");
    let r = backend.wait_auth(NATIVE_UDID, opts(5_000)).await.unwrap();
    assert!(r.settled && !r.locked, "{r:?}");
    assert_eq!(fake.calls("wait_auth").len(), 2);
    assert_eq!(fake.calls("wait_auth")[1]["action"], "resume");
    assert_eq!(fake.calls("wait_auth")[1]["resumeToken"], "wrt_1");

    // Already unlocked with an auth sheet that never goes away: not settled (red before: the
    // old path answered settled as soon as the phone read unlocked), challenge still resumed.
    fake.set_observe(|_| Some(false), |_| "com.apple.AuthKitUIService");
    let r = backend.wait_auth(NATIVE_UDID, opts(1_200)).await.unwrap();
    assert!(!r.settled, "{r:?}");
    assert_eq!(fake.calls("wait_auth").len(), 4);
    assert_eq!(fake.calls("wait_auth")[3]["action"], "resume");

    // Lock unknown at the start (observation silent), then unlocked with no screen change: an
    // unknown start is not evidence of a lock that cleared, so not settled.
    fake.set_observe(
        |n| if n == 0 { None } else { Some(false) },
        |_| "com.apple.AuthKitUIService",
    );
    let r = backend.wait_auth(NATIVE_UDID, opts(1_200)).await.unwrap();
    assert!(!r.settled, "{r:?}");

    // Already unlocked, then the app moves on: settled.
    fake.set_observe(
        |_| Some(false),
        |n| {
            if n < 2 {
                "com.apple.AuthKitUIService"
            } else {
                "com.example.notes"
            }
        },
    );
    let r = backend.wait_auth(NATIVE_UDID, opts(5_000)).await.unwrap();
    assert!(r.settled, "{r:?}");
    assert!(r.non_status_bar_diff_ratio >= 0.5);

    // Cancelled mid-wait: the challenge is still resumed. The wait runs as a task that is
    // aborted only after the daemon has seen its begin (no fixed delay).
    fake.set_observe(|_| Some(true), |_| "com.apple.springboard");
    let before = fake.calls("wait_auth").len();
    let backend = Arc::new(backend);
    let waiting = {
        let backend = backend.clone();
        tokio::spawn(async move { backend.wait_auth(NATIVE_UDID, opts(60_000)).await })
    };
    let seen = |n: usize| {
        let calls = fake.uds_calls.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(m, _)| m == "wait_auth")
                    .count()
                    < n
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_ok()
        }
    };
    assert!(seen(before + 1).await, "wait_auth began");
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    assert!(seen(before + 2).await, "resume after cancellation");
    let calls = fake.calls("wait_auth");
    assert_eq!(calls.len(), before + 2, "begin + resume");
    assert_eq!(calls.last().unwrap()["action"], "resume");
}

/// No attached iPhone and no running daemon: listing neither provisions nor spawns. Without a
/// reachable usbmuxd the listing is an error (never a silent empty list), still without a start.
#[tokio::test]
async fn native_list_devices_does_not_start_the_daemon_without_a_phone() {
    let usbmuxd = crate::device::usbmuxd_attached_ios_devices().await;
    if usbmuxd == Some(true) {
        // A real phone on this host legitimately allows the start; the gate cannot be observed.
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("spawned");
    let exe = write_fake_serve(dir.path(), &FakeServe::Exit { marker: &marker });
    let backend = supervised_backend(test_daemon(&exe, dir.path()));
    match usbmuxd {
        Some(false) => assert!(backend.list_devices().await.unwrap().is_empty()),
        _ => assert_eq!(
            backend.list_devices().await.err().unwrap().code(),
            "sidecar_unavailable"
        ),
    }
    assert!(!marker.exists(), "agent-iphone must not be started");
}

/// #5564: the no-daemon gate answers from the usbmuxd probe, on any host. Unreachable usbmuxd is the
/// typed error for this OS (the usbmuxd step on Linux), no attached iPhone is an empty list, and
/// neither starts agent-iphone.
#[tokio::test]
async fn native_list_devices_types_an_unreachable_usbmuxd_without_starting_the_daemon() {
    let unreachable_dir = tempfile::tempdir().unwrap();
    let marker = unreachable_dir.path().join("spawned");
    let exe = write_fake_serve(unreachable_dir.path(), &FakeServe::Exit { marker: &marker });
    let unreachable = supervised_backend(test_daemon(&exe, unreachable_dir.path()))
        .with_usbmuxd_probe(|| Box::pin(async { None }));
    let err = unreachable.list_devices().await.unwrap_err();
    assert_eq!(
        err,
        PhysicalIosError::usbmuxd_unreachable(std::env::consts::OS)
    );
    assert_eq!(err.code(), "sidecar_unavailable");
    assert!(!marker.exists(), "agent-iphone must not be started");

    let no_phone_dir = tempfile::tempdir().unwrap();
    let no_phone_marker = no_phone_dir.path().join("spawned");
    let no_phone_exe = write_fake_serve(
        no_phone_dir.path(),
        &FakeServe::Exit {
            marker: &no_phone_marker,
        },
    );
    let no_phone = supervised_backend(test_daemon(&no_phone_exe, no_phone_dir.path()))
        .with_usbmuxd_probe(|| Box::pin(async { Some(false) }));
    assert!(no_phone.list_devices().await.unwrap().is_empty());
    assert!(
        !no_phone_marker.exists(),
        "agent-iphone must not be started"
    );
}

/// An event whose reply never comes (or whose request is cancelled after the write) taints the
/// device: the next event triggers HID release + a fresh observation and is itself refused; only
/// then does input flow again. A stale reply is never read as the next event's answer.
#[tokio::test]
async fn native_unknown_input_outcome_taints_until_recovered() {
    let fake = FakeDaemon::start().await;
    let channels = super::native_input::DaemonInputChannels::default();
    let tap = goat2_phone::LiveInputEvent::TouchBegin {
        contact_id: 0,
        x: 1.0,
        y: 1.0,
        edge: goat2_phone::DigitizerEdge::None,
    };
    let silent = goat2_phone::LiveInputEvent::Text {
        text: "no-reply".into(),
    };
    assert_eq!(
        channels
            .send(&fake.endpoint, NATIVE_UDID, 7, &tap)
            .await
            .unwrap(),
        ActionEffect::Done
    );
    assert_eq!(
        channels
            .send(&fake.endpoint, NATIVE_UDID, 7, &silent)
            .await
            .unwrap(),
        ActionEffect::Unknown
    );
    assert!(channels.is_tainted(NATIVE_UDID));
    assert!(matches!(
        channels.send(&fake.endpoint, NATIVE_UDID, 7, &tap).await,
        Err(PhoneError::TaintedSession { .. })
    ));
    channels.clear_taint(NATIVE_UDID);

    // Cancelled while waiting for the reply: tainted, and the socket is not reused.
    let cancelled = tokio::time::timeout(
        Duration::from_millis(300),
        channels.send(&fake.endpoint, NATIVE_UDID, 7, &silent),
    )
    .await;
    assert!(cancelled.is_err(), "the silent event cannot complete");
    assert!(channels.is_tainted(NATIVE_UDID));
    channels.clear_taint(NATIVE_UDID);
    assert_eq!(
        channels
            .send(&fake.endpoint, NATIVE_UDID, 7, &tap)
            .await
            .unwrap(),
        ActionEffect::Done
    );

    // Through the backend: tainted -> HID release + observation, event refused, then flowing.
    let backend = fake.backend();
    *fake.state.granted.lock().unwrap() = true;
    let epoch = fake.state.epoch.load(Ordering::SeqCst);
    let touch = |x: f64| PhysicalLiveTouchEvent::TouchBegin {
        contact_id: 1,
        x,
        y: 0.5,
        orientation: None,
        edge: None,
    };
    let text_cmd = PhysicalInputCommand::TypeText {
        text: "no-reply".into(),
        strategy: None,
    };
    let unknown = backend
        .send_input(NATIVE_UDID, text_cmd, epoch, Orientation::Portrait)
        .await
        .err()
        .unwrap();
    assert_eq!(unknown.code(), "upstream_error", "{unknown:?}");
    let releases_before = fake.calls("act").len();
    let refused = backend
        .send_live_touch(NATIVE_UDID, touch(0.4), epoch, Orientation::Portrait)
        .await
        .err()
        .unwrap();
    assert_eq!(refused.code(), "stale_screen");
    let acts = fake.calls("act");
    assert_eq!(acts.len(), releases_before + 1);
    assert_eq!(acts.last().unwrap()["command"]["type"], "release_hid");
    backend
        .send_live_touch(NATIVE_UDID, touch(0.4), epoch, Orientation::Portrait)
        .await
        .unwrap();
    // Every mutating action is gated, not only live touch: swipe, tap-by-ref and app launch.
    for action in [
        PhysicalInputCommand::Swipe {
            x1: 0.5,
            y1: 0.8,
            x2: 0.5,
            y2: 0.2,
            duration_ms: 200,
        },
        PhysicalInputCommand::TapRef {
            ref_id: "@e1".into(),
        },
        PhysicalInputCommand::LaunchApp {
            bundle_id: "com.example.notes".into(),
        },
    ] {
        let unknown = PhysicalInputCommand::TypeText {
            text: "no-reply".into(),
            strategy: None,
        };
        assert!(
            backend
                .send_input(NATIVE_UDID, unknown, epoch, Orientation::Portrait)
                .await
                .is_err()
        );
        let releases = fake.calls("act").len();
        let refused = backend
            .send_input(NATIVE_UDID, action.clone(), epoch, Orientation::Portrait)
            .await
            .err()
            .unwrap();
        assert_eq!(refused.code(), "stale_screen", "{action:?}");
        let acts = fake.calls("act");
        assert_eq!(acts.len(), releases + 1, "{action:?}");
        assert_eq!(acts.last().unwrap()["command"]["type"], "release_hid");
        backend
            .send_input(NATIVE_UDID, action, epoch, Orientation::Portrait)
            .await
            .unwrap();
    }
}

/// Observe reports a real change ratio, and wait_stable measures the screen instead of
/// claiming one stable frame.
#[tokio::test]
async fn native_observe_diff_and_wait_stable_use_real_observations() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    let first = backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    assert!(first.screen_diff.changed);
    let same = backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    assert!(!same.screen_diff.changed);
    assert_eq!(same.screen_diff.diff_ratio, 0.0);

    fake.set_observe(
        |_| Some(false),
        |n| if n < 3 { ["a", "b", "c"][n] } else { "d" },
    );
    let settled = backend
        .wait_stable(
            NATIVE_UDID,
            WaitStableOptions {
                stable_ms: 300,
                timeout_ms: 5_000,
                diff_threshold: 0.0,
            },
        )
        .await
        .unwrap();
    assert!(settled.settled, "{settled:?}");
    assert!(settled.frames_checked >= 4, "{settled:?}");

    fake.set_observe(|_| Some(false), |n| if n % 2 == 0 { "a" } else { "b" });
    let busy = backend
        .wait_stable(
            NATIVE_UDID,
            WaitStableOptions {
                stable_ms: 300,
                timeout_ms: 900,
                diff_threshold: 0.0,
            },
        )
        .await
        .unwrap();
    assert!(!busy.settled, "{busy:?}");
    assert_eq!(busy.final_diff_ratio, 1.0);
}

/// Agent pixels need both sources to say unlocked: contradictory, unknown, unanswered or a lock banner
/// withhold the screenshot at the host endpoint (red before: the capture trusted the
/// observation's own lock bit).
#[tokio::test]
async fn native_screenshot_requires_observation_and_daemon_unlocked() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    let (base, _port, _service, _media, _input, server) = spawn_native_app(backend).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{base}/api/device/physical-ios/{NATIVE_UDID}/screenshot");
    let http = &http;
    let url = &url;
    let shot = |token: &'static str| async move {
        let res = http
            .get(url)
            .header("Origin", "goat2://app")
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        (res.status(), res.bytes().await.unwrap().to_vec())
    };
    let (status, body) = shot(NATIVE_AGENT_TOKEN).await;
    assert!(status.is_success(), "{status}");
    assert_eq!(body, FAKE_PNG);
    for (observed, daemon) in [
        (Some(false), "locked"),
        (Some(false), "unknown"),
        (None, "unlocked"),
        (Some(true), "unlocked"),
    ] {
        fake.set_observe(move |_| observed, |_| "com.apple.springboard");
        *fake.state.lock_state.lock().unwrap() = daemon;
        let (status, body) = shot(NATIVE_AGENT_TOKEN).await;
        assert!(!status.is_success(), "{observed:?} + {daemon}: {status}");
        assert!(!body.starts_with(b"\x89PNG"), "{observed:?} + {daemon}");
        let (status, body) = shot(NATIVE_OP_TOKEN).await;
        assert!(status.is_success());
        assert_eq!(body, FAKE_PNG);
    }
    fake.set_observe(|_| Some(false), |_| "com.apple.springboard");
    *fake.state.lock_state.lock().unwrap() = "unlocked";
    fake.state.lock_state_hangs.store(true, Ordering::SeqCst);
    assert!(
        !shot(NATIVE_AGENT_TOKEN).await.0.is_success(),
        "daemon does not answer"
    );
    fake.state.lock_state_hangs.store(false, Ordering::SeqCst);
    fake.state.lock_banner.store(true, Ordering::SeqCst);
    assert!(
        !shot(NATIVE_AGENT_TOKEN).await.0.is_success(),
        "lock banner"
    );
    fake.state.lock_banner.store(false, Ordering::SeqCst);
    assert!(shot(NATIVE_AGENT_TOKEN).await.0.is_success());
    server.abort();
}

async fn eventually(cond: impl Fn() -> bool) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !cond() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok()
}

/// A begin answered after the wait gave up, and a resume whose caller is cancelled, both still
/// end with no pending challenge (a pending one would refuse control indefinitely).
#[tokio::test]
async fn native_wait_auth_challenge_never_stays_pending() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    let opts = WaitAuthOptions {
        timeout_ms: 60_000,
        status_bar_fraction: 0.06,
        diff_threshold: 0.5,
    };
    let state = fake.state.clone();
    let pending = move || state.challenge_pending.load(Ordering::SeqCst);

    // Begin is held by the fake until released, so a short wait is deterministic here.
    super::native_backend_uds::BEGIN_WAIT.with(|w| w.set(Duration::from_secs(1)));
    fake.state.hold_begin.store(true, Ordering::SeqCst);
    let err = backend
        .wait_auth(NATIVE_UDID, opts.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(err.code(), "timeout");
    assert!(pending(), "the daemon applied the begin");
    fake.state.hold_begin.store(false, Ordering::SeqCst);
    fake.state.release_begin.notify_one();
    assert!(
        eventually(|| !pending()).await,
        "late begin resumed in the background"
    );

    fake.set_observe(|n| Some(n < 1), |_| "com.apple.springboard");
    fake.state.hold_resume.store(true, Ordering::SeqCst);
    let resumes = |calls: &[(String, Value)]| {
        calls
            .iter()
            .filter(|(m, p)| m == "wait_auth" && p["action"] == "resume")
            .count()
    };
    let before = resumes(&fake.uds_calls.lock().unwrap());
    let waiting = {
        let backend = backend.clone();
        tokio::spawn(async move { backend.wait_auth(NATIVE_UDID, opts).await })
    };
    let calls = fake.uds_calls.clone();
    assert!(
        eventually(|| resumes(&calls.lock().unwrap()) > before).await,
        "this wait's resume started"
    );
    waiting.abort();
    let _ = waiting.await;
    assert!(pending(), "resume still held");
    fake.state.hold_resume.store(false, Ordering::SeqCst);
    fake.state.release_resume.notify_waiters();
    fake.state.release_resume.notify_one();
    let ok = eventually(|| !pending()).await;
    assert!(
        ok,
        "resume finished after cancellation: {:?}",
        fake.calls("wait_auth")
    );
}

/// Overlapping waits on one device: A's cleanup never touches B's challenge. Red before: A's
/// reset replaced and resumed whatever challenge was pending, lifting B's mutation block while
/// B's human was still authenticating.
#[tokio::test]
async fn native_overlapping_wait_auth_keeps_the_other_challenge() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    super::native_backend_uds::BEGIN_WAIT.with(|w| w.set(Duration::from_secs(1)));
    let opts = WaitAuthOptions {
        timeout_ms: 60_000,
        status_bar_fraction: 0.06,
        diff_threshold: 0.5,
    };
    // Locked throughout: B cannot settle by itself.
    fake.set_observe(|_| Some(true), |_| "com.apple.springboard");

    // A: its begin is applied but held; the wait gives up and leaves cleanup to the background.
    fake.state.hold_begin.store(true, Ordering::SeqCst);
    let a = backend.wait_auth(NATIVE_UDID, opts.clone()).await;
    assert_eq!(a.err().unwrap().code(), "timeout");
    fake.state.hold_begin.store(false, Ordering::SeqCst);

    // B starts while A's cleanup is still pending.
    let b = {
        let backend = backend.clone();
        let opts = opts.clone();
        tokio::spawn(async move { backend.wait_auth(NATIVE_UDID, opts).await })
    };
    let calls = fake.uds_calls.clone();
    let begins = move || {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == "wait_auth" && p["action"] == "begin")
            .count()
    };
    // A's begin reply is lost: A's cleanup must reset its own challenge (begin #2 + resume).
    fake.state.begin_reply_error.store(true, Ordering::SeqCst);
    fake.state.release_begin.notify_one();
    // Then B begins (#3) and its challenge must stay pending and refuse mutations.
    assert!(
        eventually(|| begins() >= 3).await,
        "B began after A's cleanup"
    );
    let state = fake.state.clone();
    assert!(
        eventually(|| state.challenge_id.load(Ordering::SeqCst) == 3).await,
        "B owns the pending challenge"
    );
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert!(
        fake.state.challenge_pending.load(Ordering::SeqCst),
        "B still pending: {:?}",
        fake.calls("wait_auth")
    );
    assert_eq!(fake.state.challenge_id.load(Ordering::SeqCst), 3);
    assert_eq!(begins(), 3, "nobody replaced B's challenge");
    let act = goat2_phone::SidecarTransport::with_socket(&fake.socket)
        .call_raw(
            "act",
            json!({"deviceId": NATIVE_UDID, "command": {"type": "release_hid"}}),
        )
        .await
        .unwrap();
    assert_eq!(act.error.unwrap().code, "wait_auth_pending");

    // B's human finishes: B resumes its own challenge.
    fake.set_observe(|_| Some(false), |_| "com.apple.springboard");
    let b = b.await.unwrap().unwrap();
    assert!(b.settled, "{b:?}");
    assert!(!fake.state.challenge_pending.load(Ordering::SeqCst));
}

/// A begin whose reply is lost past the transport bound leaves the outcome unknown: the device
/// refuses new waits and every mutation for the rest of the daemon generation, also after the
/// held begin finally lands (an attached daemon cannot be restarted, so it stays refused). Red
/// before: cleanup released the device after a fixed watch and a later wait could begin.
#[tokio::test]
async fn native_lost_begin_blocks_the_device_for_the_daemon_generation() {
    let fake = FakeDaemon::start().await;
    let adapter = goat2_phone::Goat2PhoneAdapter::new(goat2_phone::Goat2PhoneConfig {
        sidecar: goat2_phone::SidecarConfig {
            request_timeout: Duration::from_secs(2),
            ..goat2_phone::SidecarConfig::attach_socket(&fake.socket)
        },
        ..goat2_phone::Goat2PhoneConfig::default()
    });
    let backend = Arc::new(NativeRustIosBackend::build(
        Arc::new(adapter),
        true,
        true,
        true,
        Some(native_backend::DaemonLink::Fixed(fake.endpoint.clone())),
    ));
    super::native_backend_uds::BEGIN_WAIT.with(|w| w.set(Duration::from_secs(1)));
    let opts = WaitAuthOptions {
        timeout_ms: 60_000,
        status_bar_fraction: 0.06,
        diff_threshold: 0.5,
    };
    let begins = |fake: &FakeDaemon| {
        fake.calls("wait_auth")
            .iter()
            .filter(|p| p["action"] == "begin")
            .count()
    };

    fake.state.hold_begin.store(true, Ordering::SeqCst);
    let a = backend.wait_auth(NATIVE_UDID, opts.clone()).await;
    assert_eq!(a.err().unwrap().code(), "timeout");
    let blocked = backend.clone();
    assert!(
        eventually(|| blocked.auth_blocked(NATIVE_UDID)).await,
        "the lost begin marks the device unknown"
    );

    let b = backend.wait_auth(NATIVE_UDID, opts.clone()).await;
    assert_eq!(b.err().unwrap().code(), "control_disabled");
    assert_eq!(begins(&fake), 1, "B never began");
    // Even when the daemon itself would accept it (no challenge pending there), the backend
    // refuses the mutation and sends nothing.
    fake.state.challenge_pending.store(false, Ordering::SeqCst);
    *fake.state.granted.lock().unwrap() = true;
    let epoch = fake.state.epoch.load(Ordering::SeqCst);
    let acts_before = fake.calls("act").len();
    let tap = backend
        .send_input(
            NATIVE_UDID,
            PhysicalInputCommand::TapRef {
                ref_id: "@e1".into(),
            },
            epoch,
            Orientation::Portrait,
        )
        .await;
    assert_eq!(tap.err().unwrap().code(), "control_disabled");
    assert_eq!(
        fake.calls("act").len(),
        acts_before,
        "no act reached the daemon"
    );

    // The held begin finally lands on the daemon: still refused in this generation.
    fake.state.hold_begin.store(false, Ordering::SeqCst);
    fake.state.release_begin.notify_one();
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert!(backend.auth_blocked(NATIVE_UDID));
    assert_eq!(
        backend
            .wait_auth(NATIVE_UDID, opts)
            .await
            .err()
            .unwrap()
            .code(),
        "control_disabled"
    );
}

/// With an owned daemon, marking a device unknown ends that generation (the process is killed,
/// so nothing it held can still be applied); the next start clears the mark.
#[tokio::test]
async fn native_unknown_auth_state_clears_with_a_new_daemon_generation() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:45997",
            marker: &marker,
        },
    );
    let backend = supervised_backend(test_daemon(&exe, dir.path()));
    backend.ready().await.unwrap();
    let first = backend.auth_generation();
    backend.mark_auth_unknown_for_test(NATIVE_UDID).await;
    assert!(backend.auth_blocked(NATIVE_UDID));
    assert_eq!(starts(&marker), 1);
    backend.ready().await.unwrap();
    assert_eq!(
        starts(&marker),
        2,
        "the marked generation was ended and a new one started"
    );
    assert!(backend.auth_generation() > first);
    assert!(!backend.auth_blocked(NATIVE_UDID));
    backend.stop_sidecar().await.unwrap();
}

/// The gap between a wait giving up on its begin (timeout or cancellation) and cleanup proving
/// the outcome: the begin may still be applied, so every mutation is refused and none reaches the
/// daemon. Red before: only a device already marked unknown refused mutations.
#[tokio::test]
async fn native_mutations_wait_for_an_unsettled_begin() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    *fake.state.granted.lock().unwrap() = true;
    let opts = WaitAuthOptions {
        timeout_ms: 60_000,
        status_bar_fraction: 0.06,
        diff_threshold: 0.5,
    };
    let tap = |backend: Arc<NativeRustIosBackend>, epoch: u64| async move {
        backend
            .send_input(
                NATIVE_UDID,
                PhysicalInputCommand::TapRef {
                    ref_id: "@e1".into(),
                },
                epoch,
                Orientation::Portrait,
            )
            .await
    };
    let calls = fake.uds_calls.clone();
    let begin_seen = move |n: usize| {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == "wait_auth" && p["action"] == "begin")
            .count()
            >= n
    };

    for (round, cancel) in [(1, true), (2, false)] {
        // The daemon receives the begin but has not applied it yet.
        fake.state.hold_before_apply.store(true, Ordering::SeqCst);
        if cancel {
            let waiting = {
                let backend = backend.clone();
                let opts = opts.clone();
                tokio::spawn(async move { backend.wait_auth(NATIVE_UDID, opts).await })
            };
            assert!(eventually(|| begin_seen(round)).await);
            waiting.abort();
            let _ = waiting.await;
        } else {
            super::native_backend_uds::BEGIN_WAIT.with(|w| w.set(Duration::from_secs(1)));
            let err = backend.wait_auth(NATIVE_UDID, opts.clone()).await;
            assert_eq!(err.err().unwrap().code(), "timeout");
        }
        assert!(
            !fake.state.challenge_pending.load(Ordering::SeqCst),
            "not applied yet"
        );
        let acts = fake.calls("act").len();
        let epoch = fake.state.epoch.load(Ordering::SeqCst);
        let refused = tap(backend.clone(), epoch).await;
        assert_eq!(
            refused.err().unwrap().code(),
            "control_disabled",
            "round {round}"
        );
        assert_eq!(fake.calls("act").len(), acts, "no act reached the daemon");

        // The begin lands late; cleanup resumes it and the device is released.
        fake.state.hold_before_apply.store(false, Ordering::SeqCst);
        fake.state.release_begin.notify_one();
        let state = fake.state.clone();
        let input = backend.clone();
        assert!(
            eventually(|| !state.challenge_pending.load(Ordering::SeqCst)
                && !input.auth_refuses_mutation(NATIVE_UDID))
            .await,
            "round {round}: late begin settled"
        );
        // Taps target a fresh observation (#5051: an unobserved @eN ref is refused).
        backend
            .observe(NATIVE_UDID, ObserveOptions::default())
            .await
            .unwrap();
        let epoch = fake.state.epoch.load(Ordering::SeqCst);
        tap(backend.clone(), epoch).await.unwrap();
    }
}

// ---------- supervisor against a fake `agent-iphone serve` ----------

enum FakeServe<'a> {
    /// Binds the socket, writes a 0600 token, reports ready on `ws_addr`, serves `list_devices`.
    Ready { ws_addr: &'a str, marker: &'a Path },
    /// Counts the start and exits before reporting ready.
    Exit { marker: &'a Path },
}

fn write_fake_serve(dir: &Path, mode: &FakeServe<'_>) -> PathBuf {
    let (ready, ws_addr, marker) = match mode {
        FakeServe::Ready { ws_addr, marker } => (true, *ws_addr, *marker),
        FakeServe::Exit { marker } => (false, "", *marker),
    };
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys
with open({marker:?}, "a") as f:
    f.write("start %d\n" % os.getpid())
if not {ready}:
    sys.exit(3)
args = sys.argv[1:]
sock = args[args.index("--socket") + 1]
tok = args[args.index("--token-file") + 1]
fd = os.open(tok, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
os.write(fd, b"tok-from-fake\n")
os.close(fd)
srv = socket.socket(socket.AF_UNIX)
srv.bind(sock)
srv.listen(8)
print(json.dumps({{"status": "ready", "wsAddr": {ws_addr:?}, "wsToken": "[REDACTED]"}}), flush=True)
while True:
    c, _ = srv.accept()
    line = c.makefile().readline()
    req = json.loads(line)
    c.sendall((json.dumps({{"id": req["id"], "ok": True, "result": {{"devices": []}}}}) + "\n").encode())
    c.close()
"#,
        marker = marker.to_string_lossy(),
        ready = if ready { "True" } else { "False" },
    );
    let exe = dir.join("fake-agent-iphone");
    std::fs::write(&exe, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    exe
}

fn test_daemon(exe: &Path, data_dir: &Path) -> NativeDaemon {
    NativeDaemon::new(DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host_exe: None,
        dex_path: None,
        auto_install: false,
        executable_override: Some(exe.to_path_buf()),
    })
}

fn starts(marker: &Path) -> usize {
    std::fs::read_to_string(marker)
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

/// The pid (= process group, it is started with process_group(0)) of the latest fake daemon.
fn last_daemon_pid(marker: &Path) -> i32 {
    let text = std::fs::read_to_string(marker).unwrap();
    let line = text.lines().last().expect("a daemon started");
    line.trim_start_matches("start ").parse().expect("pid")
}

/// A9 zero-orphan quit: the daemon leads its own process group and has a null stdin, so when a
/// quit runs past the app's grace and the host is SIGKILLed (no Drop, no device teardown), nothing
/// ends it. Its group is recorded (owned_groups -> host.json engineGroups, which the app and the
/// next host start kill) for exactly as long as it runs. Red before: never recorded.
#[tokio::test]
async fn supervisor_records_the_daemon_group_while_it_runs() {
    use goat2_engine_api::owned_groups::pgids as snapshot;
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:45996",
            marker: &marker,
        },
    );
    let daemon = test_daemon(&exe, dir.path());
    daemon.ensure_running().await.unwrap();
    let first = last_daemon_pid(&marker);
    assert!(
        snapshot().contains(&first),
        "the running daemon's group is recorded"
    );
    daemon.stop().await;
    assert!(
        !snapshot().contains(&first),
        "released once the daemon is stopped"
    );
    daemon.ensure_running().await.unwrap();
    let second = last_daemon_pid(&marker);
    assert_ne!(first, second);
    assert!(
        snapshot().contains(&second),
        "a restarted daemon is recorded again"
    );
    daemon.shutdown().await;
    assert!(!snapshot().contains(&second), "released on shutdown");
}

#[tokio::test]
async fn supervisor_starts_reads_endpoint_restarts_and_cleans_up() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:45999",
            marker: &marker,
        },
    );
    let daemon = test_daemon(&exe, dir.path());
    assert!(daemon.current().await.is_none());

    let ep = daemon.ensure_running().await.expect("fake daemon starts");
    assert_eq!(ep.addr.to_string(), "127.0.0.1:45999");
    assert_eq!(ep.token, "tok-from-fake");
    assert!(
        !format!("{ep:?}").contains("tok-from-fake"),
        "Debug redacts the token"
    );
    let sock = daemon.socket_path().to_path_buf();
    assert!(
        sock.as_os_str().len() <= 104,
        "socket path fits sockaddr_un"
    );
    let run_dir = sock.parent().unwrap().to_path_buf();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&run_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // Reused while alive.
    assert_eq!(daemon.ensure_running().await.unwrap(), ep);
    assert_eq!(starts(&marker), 1);

    // A UDS client really talks to it.
    let resp = goat2_phone::SidecarTransport::with_socket(&sock)
        .call_raw("list_devices", json!({}))
        .await
        .unwrap();
    assert!(resp.ok);

    // Idle stop kills it and removes its files; the next call starts a new one.
    daemon.stop().await;
    assert!(daemon.current().await.is_none());
    assert!(!sock.exists());
    daemon.ensure_running().await.unwrap();
    assert_eq!(starts(&marker), 2);

    // Shutdown is final and removes the private directory.
    daemon.shutdown().await;
    assert!(!run_dir.exists());
    assert_eq!(
        daemon.ensure_running().await.err().unwrap().code(),
        "sidecar_unavailable"
    );
}

/// A daemon that dies on its own leaves one host log line; one GOAT stops leaves none.
#[tokio::test]
async fn supervisor_logs_a_daemon_that_exits_after_startup() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:45995",
            marker: &marker,
        },
    );
    let daemon = test_daemon(&exe, dir.path());
    let log = crate::device::log_capture::LogCapture::start();
    let exits = || log.warnings_with("agent-iphone exited after startup");
    daemon.ensure_running().await.unwrap();
    daemon.stop().await;
    assert!(daemon.current().await.is_none());
    assert!(exits().is_empty(), "{:?}", exits());

    daemon.ensure_running().await.unwrap();
    // SAFETY: signals only the fake daemon's own process group, started above and still unreaped.
    unsafe { libc::killpg(last_daemon_pid(&marker), libc::SIGKILL) };
    tokio::time::timeout(Duration::from_secs(10), async {
        while daemon.current().await.is_some() {
            // discipline-allow: test-fixed-sleep bounded poll for the killed fake daemon to be reaped
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the exit is noticed");
    assert_eq!(exits().len(), 1, "{:?}", exits());
    assert!(exits()[0].contains("137"), "{:?}", exits());
    daemon.shutdown().await;
}

/// Stop and start racing each other never leave a running daemon without its socket.
#[tokio::test]
async fn supervisor_stop_and_start_do_not_race() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:45998",
            marker: &marker,
        },
    );
    let daemon = Arc::new(test_daemon(&exe, dir.path()));
    daemon.ensure_running().await.unwrap();
    for _ in 0..4 {
        let (a, b) = (daemon.clone(), daemon.clone());
        let stop = tokio::spawn(async move { a.stop().await });
        let start = tokio::spawn(async move { b.ensure_running().await });
        stop.await.unwrap();
        let _ = start.await.unwrap();
        if daemon.current().await.is_some() {
            assert!(
                daemon.socket_path().exists(),
                "running daemon kept its socket"
            );
        }
        daemon.ensure_running().await.unwrap();
        assert!(daemon.socket_path().exists());
    }
    daemon.shutdown().await;
}

#[tokio::test]
async fn supervisor_backs_off_after_a_failed_start() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(dir.path(), &FakeServe::Exit { marker: &marker });
    let daemon = test_daemon(&exe, dir.path());
    let err = daemon.ensure_running().await.err().unwrap();
    assert_eq!(err.code(), "sidecar_unavailable");
    let again = daemon.ensure_running().await.err().unwrap();
    assert_eq!(again.code(), "sidecar_unavailable");
    assert_eq!(
        starts(&marker),
        1,
        "no new start inside {START_RETRY_BACKOFF:?}"
    );
}

#[tokio::test]
async fn supervisor_refuses_a_non_loopback_websocket() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "10.1.2.3:45999",
            marker: &marker,
        },
    );
    let daemon = test_daemon(&exe, dir.path());
    let err = daemon.ensure_running().await.err().unwrap();
    assert!(format!("{err:?}").contains("loopback"), "{err:?}");
    assert!(
        !daemon.socket_path().exists(),
        "files of the refused start are removed"
    );
    assert!(daemon.current().await.is_none());
}

/// Opt-in smoke test against a real `agent-iphone` binary (for pin bumps):
/// `AGENT_IPHONE_SMOKE_BIN=<path> cargo test -p goat2-host-device --lib real_agent_iphone -- --ignored`.
/// Starts the daemon through the supervisor, lists devices through the backend, hands out a
/// stream endpoint for the first physical iPhone (if any) and stops the daemon again.
#[tokio::test]
#[ignore = "needs a real agent-iphone binary (AGENT_IPHONE_SMOKE_BIN)"]
async fn real_agent_iphone_daemon_smoke() {
    let Some(exe) = std::env::var_os("AGENT_IPHONE_SMOKE_BIN") else {
        panic!("set AGENT_IPHONE_SMOKE_BIN to an agent-iphone executable");
    };
    let dir = tempfile::tempdir().unwrap();
    let daemon = test_daemon(Path::new(&exe), dir.path());
    let ep = daemon.ensure_running().await.expect("real daemon starts");
    assert!(ep.addr.ip().is_loopback());
    daemon.stop().await;
    let backend = supervised_backend(test_daemon(Path::new(&exe), dir.path()));
    // Bypass the usbmuxd gate: start explicitly, then list.
    backend.ready().await.expect("real daemon starts again");
    let devices = backend
        .list_devices()
        .await
        .expect("list_devices through the real daemon");
    if let Some(phone) = devices.first() {
        let require = std::env::var("AGENT_IPHONE_SMOKE_REQUIRE_PHONE").as_deref() == Ok("1");
        let dev_id = phone.udid.clone();
        // Daemon lock state (three-state), bounded.
        let started = Instant::now();
        let lock = backend.physical_lock_state(&dev_id).await;
        println!(
            "smoke: lock_state={lock:?} in {} ms",
            started.elapsed().as_millis()
        );
        // Live video through the backend's endpoint, as the stream proxy connects to it.
        let stream = backend
            .stream_ws_endpoint_for_format(&dev_id, "annexb")
            .await
            .expect("stream endpoint");
        assert!(stream.url.contains("/stream?deviceId="));
        let mut req = stream.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", stream.bearer_token).parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .expect("stream ws");
        let (mut frames, mut keyframes, mut text) = (0usize, 0usize, Vec::new());
        let first_frame_at = Instant::now();
        let mut first_ms = None;
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    TungMsg::Binary(b) if b.len() >= 16 && &b[..4] == b"GHEV" => {
                        frames += 1;
                        first_ms.get_or_insert(first_frame_at.elapsed().as_millis());
                        if b[5] & 1 != 0 {
                            keyframes += 1;
                        }
                    }
                    TungMsg::Text(t) => text.push(t.to_string()),
                    _ => {}
                }
            }
        })
        .await;
        let _ = ws.close(None).await;
        println!(
            "smoke: stream frames={frames} keyframes={keyframes} first_frame_ms={first_ms:?} text={text:?}"
        );
        // One harmless live touch (cancel of a contact that is not down) through /input.
        let touch = backend
            .send_live_touch(
                &dev_id,
                PhysicalLiveTouchEvent::TouchCancel { contact_id: 9 },
                1,
                Orientation::Portrait,
            )
            .await;
        println!("smoke: live touchCancel -> {touch:?}");
        if require {
            assert!(frames > 0, "real video frames arrived");
            assert!(touch.is_ok(), "live input accepted");
        }
    } else if std::env::var("AGENT_IPHONE_SMOKE_REQUIRE_PHONE").as_deref() == Ok("1") {
        panic!("no physical iPhone listed");
    }
    backend.stop_sidecar().await.unwrap();
}

// ---------- pure helpers ----------

#[test]
fn ready_line_must_be_numeric_loopback() {
    let ok = parse_ready_line(
        br#"{"status":"ready","wsAddr":"127.0.0.1:51717","wsToken":"[REDACTED]"}"#,
    );
    assert_eq!(ok.unwrap().port(), 51717);
    for bad in [
        &br#"{"status":"ready","wsAddr":"0.0.0.0:51717"}"#[..],
        br#"{"status":"ready","wsAddr":"192.168.1.5:51717"}"#,
        br#"{"status":"ready","wsAddr":"localhost:51717"}"#,
        br#"{"status":"ready","wsAddr":"127.0.0.1:0"}"#,
        br#"{"status":"starting","wsAddr":"127.0.0.1:51717"}"#,
        br#"{"status":"ready"}"#,
        b"not json",
    ] {
        assert!(
            parse_ready_line(bad).is_err(),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
    assert!(parse_ready_line(br#"{"status":"ready","wsAddr":"[::1]:4000"}"#).is_ok());
}

#[test]
fn token_file_must_be_private_regular_and_printable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tok");
    std::fs::write(&path, "abc123\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(read_token_file(&path).unwrap(), "abc123");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_token_file(&path).is_err(), "group/world readable");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(read_token_file(&link).is_err(), "symlink");
    std::fs::write(&path, "bad token\r\nInjected: 1").unwrap();
    assert!(read_token_file(&path).is_err(), "header injection");
    std::fs::write(&path, "").unwrap();
    assert!(read_token_file(&path).is_err(), "empty");
    assert!(read_token_file(&dir.path().join("missing")).is_err());
}

#[test]
fn auto_install_is_on_unless_explicitly_disabled() {
    assert!(native_auto_install(None));
    assert!(native_auto_install(Some("")));
    assert!(native_auto_install(Some("1")));
    for off in ["0", "false", "NO", " off "] {
        assert!(!native_auto_install(Some(off)), "{off}");
    }
}

#[test]
fn runtime_dir_keeps_the_socket_path_short() {
    for _ in 0..8 {
        let folder = reserve_runtime_dir().unwrap();
        let dir = folder.path();
        assert!(
            dir.join("d.sock").as_os_str().len() <= 104,
            "{}",
            dir.display()
        );
        assert!(!dir.exists());
    }
}

#[test]
fn input_replies_map_to_effects_and_refusals() {
    assert_eq!(
        reply_to_effect(&json!({"ok": true})).unwrap(),
        ActionEffect::Done
    );
    assert_eq!(
        reply_to_effect(&json!({"ok": true, "effect": "not_sent"})).unwrap(),
        ActionEffect::NotSent
    );
    assert_eq!(
        reply_to_effect(&json!({"surprise": 1})).unwrap(),
        ActionEffect::Unknown
    );
    assert!(matches!(
        reply_to_effect(&json!({"ok": false, "code": "control_locked"})),
        Err(PhoneError::ControlLocked(_))
    ));
    assert!(matches!(
        reply_to_effect(&json!({"ok": false, "code": "stale_control_epoch"})),
        Err(PhoneError::StaleControlEpoch { .. })
    ));
    assert!(matches!(
        reply_to_effect(&json!({"ok": false, "code": "invalid_input_message"})),
        Err(PhoneError::InvalidArgument(_))
    ));
}

#[test]
fn daemon_payload_parsers_fail_closed() {
    assert_eq!(
        parse_lock_state(&json!({"lockState": "unlocked"})),
        goat2_phone::LockStateReport::Unlocked
    );
    assert_eq!(
        parse_lock_state(&json!({"lockState": "locked"})),
        goat2_phone::LockStateReport::Locked
    );
    assert_eq!(
        parse_lock_state(&json!({"lockState": "weird"})),
        goat2_phone::LockStateReport::Unknown
    );
    assert_eq!(
        parse_lock_state(&json!({})),
        goat2_phone::LockStateReport::Unknown
    );
    assert!(parse_installed_apps(&json!({"nope": []})).is_err());
    assert!(parse_installed_apps(&json!([{"name": "no id"}])).is_err());
    assert!(parse_installed_apps(&json!([])).unwrap().is_empty());

    let a = screen_fingerprint(
        &json!({"foregroundBundle": "x", "elements": [
            {"role": "button", "label": "Clock", "bounds": {"x": 0, "y": 0, "width": 40, "height": 10}},
            {"role": "button", "label": "OK", "bounds": {"x": 10, "y": 400, "width": 80, "height": 40}}
        ]}),
        852.0,
        0.06,
    );
    let b = screen_fingerprint(
        &json!({"foregroundBundle": "x", "elements": [
            {"role": "button", "label": "Clock2", "bounds": {"x": 0, "y": 0, "width": 40, "height": 10}},
            {"role": "button", "label": "OK", "bounds": {"x": 10, "y": 400, "width": 80, "height": 40}}
        ]}),
        852.0,
        0.06,
    );
    assert_eq!(
        fingerprint_diff(&a, &b),
        0.0,
        "status bar changes do not count"
    );
    assert_eq!(
        fingerprint_diff(&ScreenFingerprint::default(), &ScreenFingerprint::default()),
        0.0
    );
}

#[tokio::test]
async fn shared_native_daemon_spawns_at_most_one_process_for_device_and_screen_phone() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("shared_starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:46111",
            marker: &marker,
        },
    );
    let daemon = Arc::new(test_daemon(&exe, dir.path()));

    // Wire both host surfaces onto the single shared NativeDaemon:
    // 1) PhysicalIosService / NativeRustIosBackend (device.* & Device Sidebar)
    // 2) Goat2PhoneAdapter::for_daemon_provider (screen.phone() / Goat2PhoneEngine)
    let phys_backend = Arc::new(NativeRustIosBackend::with_shared_daemon(
        Arc::clone(&daemon),
        dir.path().to_path_buf(),
    ));
    let phone_adapter = Arc::new(goat2_phone::Goat2PhoneAdapter::for_daemon_provider(
        Arc::clone(&daemon) as Arc<dyn goat2_phone::SidecarDaemonProvider>,
    ));

    // Neither side has spawned anything yet (strictly lazy).
    assert!(!phone_adapter.has_active_sidecar().await);
    assert_eq!(starts(&marker), 0);

    // Concurrent startup from BOTH surfaces simultaneously must spawn exactly ONE daemon.
    let (phone_res, phys_res) =
        tokio::join!(phone_adapter.try_list_devices(), phys_backend.ready(),);
    assert!(
        phone_res.is_ok(),
        "screen.phone() list_devices failed: {phone_res:?}"
    );
    assert!(
        phys_res.is_ok(),
        "PhysicalIosService ready() failed: {phys_res:?}"
    );
    assert!(phone_adapter.has_active_sidecar().await);
    assert_eq!(
        starts(&marker),
        1,
        "device.* and screen.phone() must share one agent-iphone daemon process"
    );

    // Subsequent calls through both surfaces continue hitting the same single daemon.
    let _ = phone_adapter.list_devices().await;
    let ep = phys_backend
        .stream_ws_endpoint_for_format(NATIVE_UDID, "annexb")
        .await
        .expect("stream endpoint from shared daemon");
    assert!(ep.url.starts_with("ws://127.0.0.1:46111/stream?deviceId="));
    assert_eq!(starts(&marker), 1);

    // P1 #3: PhysicalIosService idle reclamation (stop_sidecar while !shutting_down) MUST NOT
    // kill the shared daemon out from under recent screen.phone() activity.
    assert!(
        phys_backend.stop_sidecar().await.is_err(),
        "idle reclaim must skip stopping shared daemon while screen.phone() was recently active"
    );
    assert!(
        phone_adapter.has_active_sidecar().await,
        "shared daemon must stay alive for screen.phone() across PhysicalIosService idle reclaim"
    );
    assert_eq!(starts(&marker), 1);

    // P0: Toggling Device Support OFF tears down PhysicalIosService (seal_shutdown + stop_sidecar)
    // and stops the child WITHOUT permanently sealing the shared NativeDaemon.
    phys_backend.seal_shutdown();
    phys_backend
        .stop_sidecar()
        .await
        .expect("shared backend shutdown stops running child cleanly");
    assert!(
        !phone_adapter.has_active_sidecar().await,
        "Device Support OFF must stop the shared agent-iphone child"
    );

    // Re-enabling Device Support creates a replacement NativeRustIosBackend on the same shared
    // daemon; both surfaces recover cleanly instead of hitting SidecarUnavailable("shutting down").
    let phys_backend_rebuilt = Arc::new(NativeRustIosBackend::with_shared_daemon(
        Arc::clone(&daemon),
        dir.path().to_path_buf(),
    ));
    let (phone_res2, phys_res2) = tokio::join!(
        phone_adapter.try_list_devices(),
        phys_backend_rebuilt.ready(),
    );
    assert!(
        phone_res2.is_ok(),
        "screen.phone() must recover after Device Support OFF -> ON: {phone_res2:?}"
    );
    assert!(
        phys_res2.is_ok(),
        "PhysicalIosService must recover after Device Support OFF -> ON: {phys_res2:?}"
    );
    assert!(phone_adapter.has_active_sidecar().await);
    assert_eq!(starts(&marker), 2);

    // Only host shutdown permanently seals the shared daemon.
    daemon.shutdown().await;
    assert!(!phone_adapter.has_active_sidecar().await);
    assert!(
        phone_adapter.try_list_devices().await.is_err(),
        "host shutdown must permanently seal the shared daemon"
    );
}

#[tokio::test]
async fn shared_native_daemon_unifies_privacy_curtain_and_service_ensure_pause_resume() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("curtain_starts");
    let exe = write_fake_serve(
        dir.path(),
        &FakeServe::Ready {
            ws_addr: "127.0.0.1:46112",
            marker: &marker,
        },
    );
    let daemon = Arc::new(test_daemon(&exe, dir.path()));
    let phys_backend = Arc::new(NativeRustIosBackend::with_shared_daemon(
        Arc::clone(&daemon),
        dir.path().to_path_buf(),
    ));
    let phone_adapter = Arc::new(goat2_phone::Goat2PhoneAdapter::for_daemon_provider(
        Arc::clone(&daemon) as Arc<dyn goat2_phone::SidecarDaemonProvider>,
    ));

    // Single PrivacyCurtainGate shared by NativeDaemon, NativeRustIosBackend, and Goat2PhoneAdapter.
    assert!(Arc::ptr_eq(
        &daemon.privacy_curtain(),
        &phys_backend.adapter().privacy_curtain()
    ));
    assert!(Arc::ptr_eq(
        &daemon.privacy_curtain(),
        &phone_adapter.privacy_curtain()
    ));

    // Raising the curtain from the screen.phone() adapter fails closed in PhysicalIosService::ensure.
    let shared_service = PhysicalIosService::new(phys_backend.clone());
    phone_adapter
        .privacy_curtain()
        .set_device_curtain(NATIVE_UDID, true);
    assert!(phys_backend.is_privacy_curtain_active(NATIVE_UDID));
    assert_eq!(
        shared_service
            .observe(NATIVE_UDID, ObserveOptions::default())
            .await
            .unwrap_err(),
        PhysicalIosError::DevicePaused
    );
    // Resuming through PhysicalIosService clears the shared curtain even when daemon is stopped.
    shared_service.resume(NATIVE_UDID).await.unwrap();
    assert!(!daemon.privacy_curtain().is_active(NATIVE_UDID));

    // Toggling Device Support OFF on a shared daemon must not poison the shared curtain.
    phys_backend.seal_shutdown();
    assert!(
        !daemon.privacy_curtain().is_global_curtain(),
        "shared backend seal_shutdown must not raise the shared global curtain"
    );

    // Against FakeDaemon: PhysicalIosService pause/resume propagate to daemon `control` and curtain.
    let fake = FakeDaemon::start().await;
    let fake_backend = Arc::new(fake.backend());
    let fake_service = PhysicalIosService::new(fake_backend.clone());
    fake_service.pause(NATIVE_UDID).await.unwrap();
    assert!(
        fake_backend
            .adapter()
            .privacy_curtain()
            .is_active(NATIVE_UDID)
    );
    assert!(
        fake.calls("control").iter().any(|p| p["action"] == "pause"),
        "pause must propagate control/pause to the daemon"
    );
    assert_eq!(
        fake_service.screenshot_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DevicePaused
    );

    fake_service.resume(NATIVE_UDID).await.unwrap();
    assert!(
        !fake_backend
            .adapter()
            .privacy_curtain()
            .is_active(NATIVE_UDID)
    );
    assert!(
        fake.calls("control")
            .iter()
            .any(|p| p["action"] == "resume"),
        "resume must propagate control/resume to the daemon"
    );
    assert_eq!(
        fake_service.screenshot_png(NATIVE_UDID).await.unwrap(),
        FAKE_PNG
    );
}

#[tokio::test]
async fn phone_relay_operator_capture_and_hid_leave_the_agent_curtain_up() {
    let fake = FakeDaemon::start().await;
    fake.state
        .screenshot_supported
        .store(true, Ordering::SeqCst);
    fake.state.screenshot_secure.store(true, Ordering::SeqCst);
    fake.state.screenshot_curtain.store(true, Ordering::SeqCst);
    let backend = Arc::new(fake.backend());
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    // Same instant, same phone. The secure capture cannot leak to an agent joining it.
    let (owner, agent) = tokio::join!(
        biased;
        service.operator_screenshot(NATIVE_UDID),
        service.screenshot_png(NATIVE_UDID),
    );
    assert_eq!(owner.unwrap().0, FAKE_PNG);
    // The device withheld the picture: the curtain, not the control setting (#6351).
    assert_eq!(agent.unwrap_err(), PhysicalIosError::PrivacyCurtainActive);
    assert_eq!(fake.calls("screenshot").len(), 2);
    let curtain = backend.adapter().privacy_curtain();
    curtain.set_device_curtain(NATIVE_UDID, true);
    let (png, status) = service.operator_screenshot(NATIVE_UDID).await.unwrap();
    assert_eq!(status, Some("secure_screen_active"));
    assert_eq!(png, FAKE_PNG);
    assert!(matches!(
        service.open_stream_viewer(NATIVE_UDID, None).await,
        Err(PhysicalIosError::DevicePaused)
    ));
    assert!(
        service
            .open_stream_for(NATIVE_UDID, None, InputSource::Operator)
            .await
            .is_ok()
    );
    *fake.state.lock_state.lock().unwrap() = "locked";
    let (png, status) = service.operator_screenshot(NATIVE_UDID).await.unwrap();
    assert_eq!(status, Some("device_locked"));
    assert_eq!(png, FAKE_PNG);
    let tap = PhysicalInputCommand::Tap { x: 0.5, y: 0.5 };
    let _auth = backend.input.auth_fence(NATIVE_UDID).await;
    assert!(backend.auth_refuses_mutation(NATIVE_UDID));
    for input in [
        tap.clone(),
        PhysicalInputCommand::Swipe {
            x1: 0.5,
            y1: 0.9,
            x2: 0.5,
            y2: 0.2,
            duration_ms: 300,
        },
        PhysicalInputCommand::KeyPress {
            key: "7".into(),
            modifiers: vec![],
        },
        PhysicalInputCommand::Button {
            name: "home".into(),
        },
    ] {
        service
            .send_operator_input(NATIVE_UDID, input)
            .await
            .unwrap();
    }
    assert_eq!(fake.input_messages.lock().unwrap().len(), 2);
    assert_eq!(fake.calls("act").len(), 3);
    assert!(curtain.is_active(NATIVE_UDID));
    assert_eq!(
        service.screenshot_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DevicePaused
    );
    // Even a caller using the same owner string has no operator rights on the default path.
    assert_eq!(
        service
            .send_input(NATIVE_UDID, "operator", tap)
            .await
            .unwrap_err(),
        PhysicalIosError::DevicePaused
    );
    assert_eq!(fake.input_messages.lock().unwrap().len(), 2);
}

/// #6351: a screenshot GOAT cannot release names its cause, never `control_disabled` (which tells
/// the person to switch on control that is already on). The device withholding pixels, as a flag
/// or as an error envelope, and a GOAT privacy hold are `privacy_curtain_active` (retryable);
/// shutdown is `sidecar_unavailable`. A failed observation keeps the device side's error code
/// and cause in its public detail.
#[tokio::test]
async fn withheld_screenshots_name_their_cause_instead_of_control_disabled() {
    let fake = FakeDaemon::start().await;
    fake.state
        .screenshot_supported
        .store(true, Ordering::SeqCst);
    *fake.state.observe_locked.lock().unwrap() = Box::new(|_| Some(false));
    *fake.state.lock_state.lock().unwrap() = "unlocked";
    let backend = fake.backend();

    // 1. The device withholds the picture (a flag on the answer).
    fake.state.screenshot_curtain.store(true, Ordering::SeqCst);
    let err = backend.screenshot_png(NATIVE_UDID).await.unwrap_err();
    assert_eq!(err.code(), "privacy_curtain_active", "{err:?}");
    assert!(err.retryable());
    fake.state.screenshot_curtain.store(false, Ordering::SeqCst);
    assert_eq!(backend.screenshot_png(NATIVE_UDID).await.unwrap(), FAKE_PNG);

    // 2. The device refuses the screenshot request itself with its curtain code.
    fake.fail_method(
        "screenshot",
        Some(("privacy_curtain_active", "observation curtain is up")),
    );
    let err = backend.screenshot_png(NATIVE_UDID).await.unwrap_err();
    assert_eq!(err.code(), "privacy_curtain_active", "{err:?}");
    fake.fail_method("screenshot", None);

    // 3. A GOAT privacy hold (a secret fill in progress) on this device.
    let hold = backend
        .adapter()
        .privacy_curtain()
        .acquire_device_hold(NATIVE_UDID);
    let err = backend.screenshot_png(NATIVE_UDID).await.unwrap_err();
    assert_eq!(err.code(), "privacy_curtain_active", "{err:?}");
    drop(hold);
    assert_eq!(backend.screenshot_png(NATIVE_UDID).await.unwrap(), FAKE_PNG);

    // 4. A failed observation keeps the device side's code and cause (the receipt's reason).
    fake.fail_method(
        "observe",
        Some((
            "transport_error",
            "iOS wire transport error: device socket io failed",
        )),
    );
    let err = backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap_err();
    assert_eq!(err.code(), "upstream_error", "{err:?}");
    let detail = err.public_detail().unwrap_or_default();
    assert_eq!(
        detail, "transport_error: The connection to the device failed.",
        "{err:?}"
    );
    fake.fail_method("observe", None);

    // 5. Shutdown.
    backend.seal_shutdown();
    let err = backend.screenshot_png(NATIVE_UDID).await.unwrap_err();
    assert_eq!(err.code(), "sidecar_unavailable", "{err:?}");
}

#[tokio::test]
async fn daemon_capture_png_uses_lightweight_screenshot_rpc_and_falls_back_to_observe() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();

    // 1. When daemon supports lightweight `screenshot`, capture uses it directly without `observe`.
    fake.state
        .screenshot_supported
        .store(true, Ordering::SeqCst);
    let png = backend.daemon_capture_png(NATIVE_UDID).await.unwrap();
    assert_eq!(png, FAKE_PNG);
    assert_eq!(fake.calls("screenshot").len(), 1);
    assert_eq!(
        fake.calls("observe").len(),
        0,
        "lightweight screenshot path must skip full AX observe"
    );

    // 2. Fail-closed checks on lightweight `screenshot`: secure screen, curtain, unknown lock, local curtain.
    fake.state.screenshot_secure.store(true, Ordering::SeqCst);
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DeviceLocked
    );
    fake.state.screenshot_secure.store(false, Ordering::SeqCst);

    fake.state.screenshot_curtain.store(true, Ordering::SeqCst);
    // A privacy curtain is not a lock signal and not the person's control setting: withheld as
    // a retryable privacy_curtain_active (#6351).
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::PrivacyCurtainActive
    );
    fake.state.screenshot_curtain.store(false, Ordering::SeqCst);

    *fake.state.lock_state.lock().unwrap() = "locked";
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DeviceLocked
    );
    *fake.state.lock_state.lock().unwrap() = "unlocked";

    backend
        .adapter()
        .privacy_curtain()
        .set_device_curtain(NATIVE_UDID, true);
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::PrivacyCurtainActive
    );
    backend
        .adapter()
        .privacy_curtain()
        .set_device_curtain(NATIVE_UDID, false);

    // 3. When daemon returns `method_not_found` for `screenshot`, fall back to `observe`.
    fake.state
        .screenshot_supported
        .store(false, Ordering::SeqCst);
    let observe_before = fake.calls("observe").len();
    let fallback_png = backend.daemon_capture_png(NATIVE_UDID).await.unwrap();
    assert_eq!(fallback_png, FAKE_PNG);
    assert_eq!(
        fake.calls("observe").len(),
        observe_before + 1,
        "method_not_found on screenshot must fall back to observe"
    );
}

/// Review R1 regressions:
/// - Neon P1-1: resuming one physical iOS device on a shared daemon does NOT clear `global_curtain`
///   prematurely; `Goat2PhoneAdapter::resume_device_best_effort` demotes `global_curtain` onto
///   other still-stopped devices (such as a simulator).
/// - Terra P1-2: conflicting top-level `true` vs `detail` `false` security/lock flags in
///   `daemon_capture_png` fail closed with `DeviceLocked`.
#[tokio::test]
async fn review_r1_shared_resume_preserves_other_curtains_and_capture_png_rejects_flag_conflicts() {
    use base64::Engine as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    // 1. Shared daemon single-device resume keeps global_curtain until authoritative adapter demotes.
    let dir = tempfile::tempdir().unwrap();
    let daemon = Arc::new(test_daemon(
        &PathBuf::from("/nonexistent/agent-iphone"),
        dir.path(),
    ));
    let phys_backend = Arc::new(NativeRustIosBackend::with_shared_daemon(
        daemon.clone(),
        dir.path().to_path_buf(),
    ));
    let cfg = goat2_phone::Goat2PhoneConfig {
        privacy_curtain: Some(daemon.privacy_curtain()),
        ..Default::default()
    };
    let phone_adapter = Arc::new(goat2_phone::Goat2PhoneAdapter::new(cfg));
    let sim_driver = Arc::new(goat2_phone::MockPhoneDriver::new("sim-still-stopped"));
    phone_adapter
        .register_device_driver(sim_driver.descriptor(), sim_driver)
        .await;

    let _ = phone_adapter.emergency_stop_all().await;
    assert!(daemon.privacy_curtain().is_global_curtain());

    // PhysicalIosService::resume clears ONLY the physical iPhone curtain, NOT global_curtain.
    let shared_service = PhysicalIosService::new(phys_backend);
    shared_service.resume(NATIVE_UDID).await.unwrap();
    assert!(
        daemon.privacy_curtain().is_global_curtain(),
        "shared PhysicalIosService::resume must not prematurely drop global_curtain"
    );
    assert!(
        phone_adapter.is_device_stopped("sim-still-stopped"),
        "unresumed simulator must remain stopped"
    );

    // Authoritative adapter resume demotes global_curtain onto sim-still-stopped and unblocks NATIVE_UDID.
    phone_adapter
        .resume_device_best_effort(NATIVE_UDID)
        .await
        .unwrap();
    assert!(!daemon.privacy_curtain().is_global_curtain());
    assert!(!daemon.privacy_curtain().is_active(NATIVE_UDID));
    assert!(
        daemon.privacy_curtain().is_active("sim-still-stopped"),
        "unresumed simulator must stay curtained after demotion"
    );

    // 2. Conflicting top-level `secureScreenDetected: true` vs `detail.secureScreenDetected: false`
    // and top-level `locked: true` vs `detail.locked: false` MUST fail closed in daemon_capture_png.
    let sock_path = dir.path().join("conflict-shot.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
    let mode_srv = Arc::clone(&mode);
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(FAKE_PNG);
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "lock_state" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "lockState": "unlocked" }
                }),
                "screenshot" => match mode_srv.load(Ordering::SeqCst) {
                    0 => json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "secureScreenDetected": true,
                            "privacyCurtainActive": false,
                            "locked": false,
                            "detail": {
                                "secureScreenDetected": false,
                                "privacyCurtainActive": false,
                                "locked": false
                            },
                            "pngBase64": png_b64
                        }
                    }),
                    1 => json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "locked": true,
                            "detail": {
                                "secureScreenDetected": false,
                                "privacyCurtainActive": false,
                                "locked": false
                            },
                            "pngBase64": png_b64
                        }
                    }),
                    _ => json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "banners": ["device_locked"],
                            "detail": {
                                "secureScreenDetected": false,
                                "privacyCurtainActive": false,
                                "locked": false
                            },
                            "pngBase64": png_b64
                        }
                    }),
                },
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let mut conflict_cfg = goat2_phone::Goat2PhoneConfig::default();
    conflict_cfg.sidecar.socket_path = Some(sock_path.clone());
    conflict_cfg.sidecar.attach_existing_socket = true;
    let conflict_backend = NativeRustIosBackend::with_config(conflict_cfg);
    assert_eq!(
        conflict_backend
            .daemon_capture_png(NATIVE_UDID)
            .await
            .unwrap_err(),
        PhysicalIosError::DeviceLocked,
        "top-level secureScreenDetected:true must win over detail false"
    );
    mode.store(1, Ordering::SeqCst);
    assert_eq!(
        conflict_backend
            .daemon_capture_png(NATIVE_UDID)
            .await
            .unwrap_err(),
        PhysicalIosError::DeviceLocked,
        "top-level locked:true must win over detail false"
    );
    mode.store(2, Ordering::SeqCst);
    assert_eq!(
        conflict_backend
            .daemon_capture_png(NATIVE_UDID)
            .await
            .unwrap_err(),
        PhysicalIosError::DeviceLocked,
        "top-level device_locked banner must fail closed even when detail.locked is false"
    );
    server.abort();
}

/// Red before: a `lock_state` query that timed out, answered "unknown", or a capture without any lock
/// field failed the screenshot as `device_locked` (the agent hint then asks the person to unlock a
/// phone that is not locked). Now only a real lock signal is `device_locked`; doubt is the
/// retryable `lock_state_unknown` (HTTP 503 with Retry-After), and pixels stay withheld.
#[tokio::test]
async fn unconfirmed_lock_state_is_retryable_never_device_locked() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    fake.state
        .screenshot_supported
        .store(true, Ordering::SeqCst);

    fake.state.lock_state_hangs.store(true, Ordering::SeqCst);
    let started = Instant::now();
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::LockStateUnknown,
        "lock_state did not answer"
    );
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    fake.state.lock_state_hangs.store(false, Ordering::SeqCst);

    *fake.state.lock_state.lock().unwrap() = "unknown";
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::LockStateUnknown,
        "daemon answered unknown"
    );
    *fake.state.lock_state.lock().unwrap() = "unlocked";
    fake.set_observe(|_| None, |_| "com.apple.springboard");
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::LockStateUnknown,
        "capture without a lock field"
    );
    fake.set_observe(|_| Some(false), |_| "com.apple.springboard");

    // The observe fallback (daemon without the screenshot method) classifies the same way.
    fake.state
        .screenshot_supported
        .store(false, Ordering::SeqCst);
    *fake.state.lock_state.lock().unwrap() = "unknown";
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::LockStateUnknown,
        "observe fallback, daemon answered unknown"
    );
    fake.state
        .screenshot_supported
        .store(true, Ordering::SeqCst);

    // Real lock signals are still device_locked.
    *fake.state.lock_state.lock().unwrap() = "locked";
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DeviceLocked
    );
    *fake.state.lock_state.lock().unwrap() = "unlocked";
    fake.set_observe(|_| Some(true), |_| "com.apple.springboard");
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DeviceLocked
    );
    fake.set_observe(|_| Some(false), |_| "com.apple.springboard");
    fake.state.lock_banner.store(true, Ordering::SeqCst);
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::DeviceLocked
    );
    fake.state.lock_banner.store(false, Ordering::SeqCst);

    // At the host endpoint: 503, retryable, Retry-After, no pixels.
    let (base, _port, _service, _media, _input, server) = spawn_native_app(backend).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    *fake.state.lock_state.lock().unwrap() = "unknown";
    let res = http
        .get(format!(
            "{base}/api/device/physical-ios/{NATIVE_UDID}/screenshot"
        ))
        .header("Origin", "goat2://app")
        .bearer_auth(NATIVE_AGENT_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert!(res.headers().contains_key("retry-after"));
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["code"], "lock_state_unknown");
    assert_eq!(body["retryable"], true);
    server.abort();
}

/// Polls `cond` every 20 ms for up to `limit` (no busy spin).
async fn within(limit: Duration, cond: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait for a condition (outer timeout), no fake child
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    cond()
}

fn lease_owner(fake: &FakeDaemon) -> Option<String> {
    if *fake.state.granted.lock().unwrap() {
        fake.state.owner.lock().unwrap().clone()
    } else {
        None
    }
}

const AGENT_OWNER: &str = "screen-cell:thread-1";

/// Red before: a sidebar tap took a preempting `physical-ios-service` lease and kept it until
/// pause or control-mode off, so the agent's non-preempting `claim` got `control_lock_denied`
/// for as long as the host ran. Now the service releases its own lease (scoped to its owner and
/// epoch) once the person's input has been quiet, never while a finger is down, and never
/// touches a lease the agent holds.
#[tokio::test]
async fn sidebar_input_does_not_leave_a_standing_service_lease() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    let tap = || PhysicalInputCommand::Tap { x: 0.5, y: 0.5 };
    backend
        .send_input(NATIVE_UDID, tap(), 0, Orientation::Portrait)
        .await
        .unwrap();
    assert_eq!(lease_owner(&fake).as_deref(), Some("physical-ios-service"));
    let service_epoch = fake.state.epoch.load(Ordering::SeqCst);

    assert!(
        within(Duration::from_secs(8), || lease_owner(&fake).is_none()).await,
        "the service lease is released after the person's input goes quiet"
    );
    let releases: Vec<Value> = fake
        .calls("control")
        .into_iter()
        .filter(|p| p["action"] == "release")
        .collect();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0]["owner"], "physical-ios-service");
    assert_eq!(releases[0]["controlEpoch"], service_epoch);

    // The agent's claim now succeeds, and no late service release drops the agent's lease.
    let lease = backend
        .adapter()
        .claim_control(NATIVE_UDID, AGENT_OWNER)
        .await
        .expect("agent claim after a sidebar tap");
    // discipline-allow: test-fixed-sleep proves a negative: no service release lands after the 2 s idle window; load can only delay a release, never cause one
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(lease_owner(&fake).as_deref(), Some(AGENT_OWNER));
    backend
        .adapter()
        .release_control(NATIVE_UDID, Some(AGENT_OWNER), Some(lease.control_epoch))
        .await
        .unwrap();

    // A finger held down keeps the person's lease past the quiet delay; lifting it releases.
    let begin = PhysicalLiveTouchEvent::TouchBegin {
        contact_id: 0,
        x: 0.5,
        y: 0.5,
        orientation: None,
        edge: None,
    };
    backend
        .send_live_touch(NATIVE_UDID, begin, 0, Orientation::Portrait)
        .await
        .unwrap();
    // discipline-allow: test-fixed-sleep proves a negative: the lease is still held past the 2 s idle window while a contact is down
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(
        lease_owner(&fake).as_deref(),
        Some("physical-ios-service"),
        "held while a contact is down"
    );
    let end = PhysicalLiveTouchEvent::TouchEnd {
        contact_id: 0,
        x: 0.5,
        y: 0.5,
        orientation: None,
    };
    backend
        .send_live_touch(NATIVE_UDID, end, 0, Orientation::Portrait)
        .await
        .unwrap();
    assert!(
        within(Duration::from_secs(8), || lease_owner(&fake).is_none()).await,
        "released after the gesture ends"
    );
    backend
        .adapter()
        .claim_control(NATIVE_UDID, AGENT_OWNER)
        .await
        .expect("agent claim after a sidebar gesture");
}

/// Red before: the cached fast path trusted any active lease (`allow_control`) and returned the
/// daemon's current epoch, so after the agent took control (or the lease moved to another epoch)
/// the person's next input went out on a lease the service did not hold. Now it is used only
/// when the daemon reports the service as owner at the cached epoch; otherwise the service
/// grants itself a fresh lease (the person's input still takes precedence).
#[tokio::test]
async fn cached_service_lease_is_used_only_when_the_daemon_still_reports_it() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    let tap = || PhysicalInputCommand::Tap { x: 0.5, y: 0.5 };
    let grants = || {
        fake.calls("control")
            .into_iter()
            .filter(|p| p["action"] == "grant")
            .count()
    };
    let last_input_epoch = || {
        fake.input_messages.lock().unwrap().last().unwrap()["controlEpoch"]
            .as_u64()
            .unwrap()
    };
    backend
        .send_input(NATIVE_UDID, tap(), 0, Orientation::Portrait)
        .await
        .unwrap();
    assert_eq!(grants(), 1);
    // Unchanged lease: the fast path reuses it.
    backend
        .send_input(NATIVE_UDID, tap(), 0, Orientation::Portrait)
        .await
        .unwrap();
    assert_eq!(grants(), 1, "same owner and epoch: no new grant");

    // Another owner took the device: the service must not act on the agent's lease.
    let agent = backend
        .adapter()
        .grant_control(NATIVE_UDID, AGENT_OWNER)
        .await
        .unwrap();
    backend
        .send_input(NATIVE_UDID, tap(), 0, Orientation::Portrait)
        .await
        .unwrap();
    assert_eq!(grants(), 3, "owner changed: the service re-grants");
    assert_eq!(lease_owner(&fake).as_deref(), Some("physical-ios-service"));
    assert_ne!(last_input_epoch(), agent.control_epoch);
    assert_eq!(last_input_epoch(), fake.state.epoch.load(Ordering::SeqCst));

    // Same owner name but a different epoch (another client granted it): re-grant too.
    let other = backend
        .adapter()
        .grant_control(NATIVE_UDID, "physical-ios-service")
        .await
        .unwrap();
    backend
        .send_input(NATIVE_UDID, tap(), 0, Orientation::Portrait)
        .await
        .unwrap();
    assert_eq!(grants(), 5, "epoch changed: the service re-grants");
    assert_ne!(last_input_epoch(), other.control_epoch);
    assert_eq!(last_input_epoch(), fake.state.epoch.load(Ordering::SeqCst));
}

fn service_releases(fake: &FakeDaemon) -> Vec<Value> {
    fake.calls("control")
        .into_iter()
        .filter(|p| p["action"] == "release" && p["owner"] == "physical-ios-service")
        .collect()
}

async fn tap_once(backend: &NativeRustIosBackend) {
    backend
        .send_input(
            NATIVE_UDID,
            PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
            0,
            Orientation::Portrait,
        )
        .await
        .unwrap();
}

/// Red before: the idle release dropped the cached lease and then only logged a failed release
/// RPC, so one transient transport failure left the daemon's non-expiring service lease in place
/// and every agent `claim` was refused until the person's next input. Now the release is retried
/// (owner and epoch checked each time) until the daemon confirms it.
#[tokio::test]
async fn a_failed_service_lease_release_is_retried_until_the_daemon_confirms_it() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    fake.state.fail_releases.store(2, Ordering::SeqCst);
    tap_once(&backend).await;
    let service_epoch = fake.state.epoch.load(Ordering::SeqCst);
    assert!(
        within(Duration::from_secs(12), || lease_owner(&fake).is_none()).await,
        "the lease is released once the transport recovers: {:?}",
        service_releases(&fake)
    );
    let releases = service_releases(&fake);
    assert_eq!(releases.len(), 3, "two dropped, the third confirmed");
    assert!(
        releases.iter().all(|r| r["controlEpoch"] == service_epoch),
        "{releases:?}"
    );
    backend
        .adapter()
        .claim_control(NATIVE_UDID, AGENT_OWNER)
        .await
        .expect("agent claim after a release that first failed");
    assert!(
        within(BOUND_TASKS, || backend.service_lease_tasks() == 0).await,
        "the release task ended"
    );
}

/// A status read during retries keeps keep-awake read-only while the owed lease settles.
#[tokio::test]
async fn keep_awake_stays_read_only_while_service_lease_retries() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    fake.state.fail_releases.store(usize::MAX, Ordering::SeqCst);
    tap_once(&backend).await;
    let service_epoch = fake.state.epoch.load(Ordering::SeqCst);
    assert!(
        within(Duration::from_secs(12), || service_releases(&fake).len()
            >= 4)
        .await,
        "the release is retried: {:?}",
        service_releases(&fake)
    );
    // The failed requests leave the lease standing until a release is confirmed.
    assert_eq!(lease_owner(&fake).as_deref(), Some("physical-ios-service"));

    fake.state.fail_releases.store(0, Ordering::SeqCst);
    assert!(backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    assert_eq!(
        fake.calls("keep_awake").last().unwrap()["readOnly"],
        true,
        "keep-awake is not tied to a lease being released"
    );
    assert!(
        within(Duration::from_secs(5), || lease_owner(&fake).is_none()).await,
        "the standing lease settles during retries"
    );
    let releases = service_releases(&fake);
    assert!(releases.len() >= 5);
    assert!(releases.iter().all(|r| r["controlEpoch"] == service_epoch));
    let release_count = releases.len();
    assert!(within(BOUND_TASKS, || backend.service_lease_tasks() == 0).await);
    // Settled: later status reads release nothing more.
    assert!(backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    // discipline-allow: test-fixed-sleep proves a negative: a settled lease is not released again by later status reads
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(service_releases(&fake).len(), release_count);
}

/// A lease must settle even when no viewer triggers a control status read.
#[tokio::test]
async fn service_lease_slow_retry_recovers_without_a_viewer() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    fake.state.fail_releases.store(usize::MAX, Ordering::SeqCst);
    tap_once(&backend).await;
    let epoch = fake.state.epoch.load(Ordering::SeqCst);
    assert!(
        within(Duration::from_secs(12), || service_releases(&fake).len()
            >= 4)
        .await
    );
    fake.state.fail_releases.store(0, Ordering::SeqCst);
    assert!(
        within(Duration::from_secs(4), || lease_owner(&fake).is_none()).await,
        "slow retry must release the lease without a status read"
    );
    let releases = service_releases(&fake);
    assert!(releases.len() >= 5);
    assert!(releases.iter().all(|r| r["controlEpoch"] == epoch));
    assert!(within(BOUND_TASKS, || backend.service_lease_tasks() == 0).await);
}

/// Shutdown wakes the task even when it is waiting for the slow retry.
#[tokio::test]
async fn service_lease_slow_retry_stops_on_shutdown() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    fake.state.fail_releases.store(usize::MAX, Ordering::SeqCst);
    tap_once(&backend).await;
    assert!(
        within(Duration::from_secs(12), || service_releases(&fake).len()
            >= 4)
        .await
    );
    assert_eq!(
        backend.service_lease_tasks(),
        1,
        "slow retry remains active"
    );
    backend.seal_shutdown();
    assert!(
        within(Duration::from_millis(500), || backend.service_lease_tasks()
            == 0)
        .await,
        "shutdown wakes the retry task"
    );
}

/// Retries never outlive a pause (revocation) or shutdown, and never release a lease the
/// service no longer owns.
#[tokio::test]
async fn service_lease_release_retries_stop_on_revoke_and_shutdown() {
    for shutdown in [false, true] {
        let fake = FakeDaemon::start().await;
        let backend = fake.backend();
        fake.state.fail_releases.store(usize::MAX, Ordering::SeqCst);
        tap_once(&backend).await;
        assert!(
            within(Duration::from_secs(6), || !service_releases(&fake)
                .is_empty())
            .await,
            "first release attempted"
        );
        if shutdown {
            backend.seal_shutdown();
        } else {
            backend.revoke_control(NATIVE_UDID, 1).await.unwrap();
        }
        // discipline-allow: test-fixed-sleep lets an in-flight retry observe the revoke or shutdown before counting attempts
        tokio::time::sleep(Duration::from_millis(300)).await;
        let attempts = service_releases(&fake).len();
        // discipline-allow: test-fixed-sleep proves a negative: no release attempt after revoke or shutdown
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(
            service_releases(&fake).len(),
            attempts,
            "no retry after {}",
            if shutdown { "shutdown" } else { "revoke" }
        );
        assert!(
            within(BOUND_TASKS, || backend.service_lease_tasks() == 0).await,
            "no release task left running"
        );
    }
}

/// Bound for a finished release task to drop its handle on the lease book.
const BOUND_TASKS: Duration = Duration::from_secs(3);

/// Red before: with no control lease the backend sent `keep_awake {action:start}` with neither
/// `controlEpoch` nor `readOnly`, which the alpha.7 daemon refuses (`missing_control_epoch`),
/// so a read-only viewer never kept the phone awake and the daemon logged the refusal on every
/// renewal. Now it asks for read-only keep-awake, and attaches the epoch only under a lease.
#[tokio::test]
async fn keep_awake_without_a_lease_asks_for_read_only() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    assert!(backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    let sent = fake.calls("keep_awake");
    assert_eq!(sent[0]["action"], "start");
    assert_eq!(sent[0]["readOnly"], true);
    assert!(sent[0].get("controlEpoch").is_none());
    assert!(
        !fake.calls("control").iter().any(|p| p["action"] == "grant"),
        "read-only keep-awake never grants control"
    );

    let lease = backend
        .adapter()
        .grant_control(NATIVE_UDID, AGENT_OWNER)
        .await
        .unwrap();
    assert!(backend.set_keep_awake(NATIVE_UDID, true).await.unwrap());
    let sent = fake.calls("keep_awake");
    assert_eq!(sent[1]["controlEpoch"], lease.control_epoch);
    assert!(sent[1].get("readOnly").is_none());
}

/// P0 parity with agent-iphone alpha.9: when `screenshot` reports `banners: ["lock_state_unknown",
/// "privacy_curtain_active"]` with `locked: null` and `privacyCurtainActive: true` (observation
/// curtain raised by daemon on unknown lock state), return retryable `LockStateUnknown` before PNG
/// decode rather than `ControlDisabled` or `UpstreamError`.
#[tokio::test]
async fn screenshot_lock_state_unknown_banner_with_observation_curtain_returns_lock_state_unknown()
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("shot-lock-unknown.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "screenshot" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": NATIVE_UDID,
                        "imageIncluded": false,
                        "locked": Value::Null,
                        "secureScreenDetected": Value::Null,
                        "privacyCurtainActive": true,
                        "banners": ["lock_state_unknown", "privacy_curtain_active"]
                    }
                }),
                "lock_state" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "lockState": "unknown" }
                }),
                "open_app" => json!({
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "launch_rejected",
                        "message": "RAW_DAEMON_TEXT"
                    }
                }),
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let mut cfg = goat2_phone::Goat2PhoneConfig::default();
    cfg.sidecar.socket_path = Some(sock_path.clone());
    cfg.sidecar.attach_existing_socket = true;
    let backend = NativeRustIosBackend::with_config(cfg);

    assert_eq!(
        backend
            .daemon_operator_capture(NATIVE_UDID)
            .await
            .unwrap_err(),
        PhysicalIosError::LockStateUnknown
    );
    assert_eq!(
        backend.daemon_capture_png(NATIVE_UDID).await.unwrap_err(),
        PhysicalIosError::LockStateUnknown
    );

    server.abort();
}

#[tokio::test]
async fn native_wait_stable_never_settles_on_curtained_or_locked_empty_frames() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();

    // Locked consecutive empty frames must never settle as stable.
    fake.set_observe(|_| Some(true), |_| "locked");
    let locked_res = backend
        .wait_stable(
            NATIVE_UDID,
            WaitStableOptions {
                stable_ms: 100,
                timeout_ms: 450,
                diff_threshold: 0.0,
            },
        )
        .await
        .unwrap();
    assert!(
        !locked_res.settled,
        "locked empty frames must never confirm wait_stable: {locked_res:?}"
    );

    // Unknown lock state consecutive empty frames must never settle either.
    fake.set_observe(|_| None, |_| "unknown");
    let unknown_res = backend
        .wait_stable(
            NATIVE_UDID,
            WaitStableOptions {
                stable_ms: 100,
                timeout_ms: 450,
                diff_threshold: 0.0,
            },
        )
        .await
        .unwrap();
    assert!(
        !unknown_res.settled,
        "unknown-lock frames must never confirm wait_stable: {unknown_res:?}"
    );
}

/// #5820: on Ubuntu 22.04 the bundled/cached sidecar fails its `--version` check in the loader.
/// The supervisor's error must keep the pre-dispatch marker so `screen.phone()` bind names it,
/// also on the retry served from the start backoff. Red before: a plain "not available" string.
#[tokio::test]
async fn supervisor_start_failure_keeps_the_sidecar_failure_reason() {
    use goat2_phone::{SidecarDaemonProvider, SidecarFailure, SidecarFailureKind};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let bundled = bin.join("agent-iphone");
    std::fs::write(
        &bundled,
        "#!/bin/sh\n/bin/cat >&2 <<EOF\n$0: /lib/libc.so.6: version \\`GLIBC_2.39' not found (required by $0)\nEOF\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = NativeDaemon::new(DaemonConfig {
        data_dir: dir.path().join("data"),
        host_exe: Some(bin.join("goat2-host")),
        dex_path: None,
        auto_install: false,
        executable_override: None,
    });

    for round in ["first start", "backoff retry"] {
        let err = daemon
            .ensure_socket()
            .await
            .expect_err("an unrunnable sidecar must not start");
        let failure = SidecarFailure::from_phone_error(&err)
            .unwrap_or_else(|| panic!("{round}: marker lost: {err}"));
        assert_eq!(failure.kind, SidecarFailureKind::HostAbi, "{round}");
        assert_eq!(failure.detail(), "glibc_2_39_required", "{round}");
    }
    daemon.shutdown().await;
}

/// A daemon that exits before its readiness line reports a launch failure with its exit code.
#[tokio::test]
async fn supervisor_early_exit_is_a_marked_launch_failure() {
    use goat2_phone::{SidecarDaemonProvider, SidecarFailure, SidecarFailureKind};
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("starts");
    let exe = write_fake_serve(dir.path(), &FakeServe::Exit { marker: &marker });
    let daemon = test_daemon(&exe, dir.path());
    let err = daemon
        .ensure_socket()
        .await
        .expect_err("exits before ready");
    let failure = SidecarFailure::from_phone_error(&err).expect("marked launch failure");
    assert_eq!(failure.kind, SidecarFailureKind::Launch);
    assert_eq!(failure.detail(), "exited_before_ready_3");
    daemon.shutdown().await;
}

/// #5820: when an already-installed or overridden sidecar binary fails at dynamic-loader time
/// before emitting its readiness line (e.g. GLIBC_2.39 missing on Ubuntu 22.04), the supervisor
/// classifies it as `HostAbi` (`glibc_2_39_required`) rather than generic `exited_before_ready_127`.
#[cfg(unix)]
#[tokio::test]
async fn supervisor_early_exit_with_glibc_loader_stderr_classifies_as_host_abi() {
    use goat2_phone::{SidecarDaemonProvider, SidecarFailure, SidecarFailureKind};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-glibc-fail");
    let script = concat!(
        "#!/usr/bin/env python3\n",
        "import sys\n",
        "sys.stderr.write(\"/tmp/agent-iphone: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.38' not found (required by /tmp/agent-iphone)\\n\")\n",
        "sys.stderr.write(\"/tmp/agent-iphone: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.39' not found (required by /tmp/agent-iphone)\\n\")\n",
        "sys.stderr.flush()\n",
        "sys.exit(127)\n",
    );
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    let daemon = test_daemon(&exe, dir.path());
    let err = daemon
        .ensure_socket()
        .await
        .expect_err("loader-incompatible sidecar must not start");
    let failure = SidecarFailure::from_phone_error(&err).expect("marked host ABI failure");
    assert_eq!(failure.kind, SidecarFailureKind::HostAbi);
    assert_eq!(failure.detail(), "glibc_2_39_required");
    daemon.shutdown().await;
}

/// #5820: `build_serve_args` forwards `--adb-addr` whenever a loopback ADB server address is
/// resolved, and omits it when using the default port.
#[test]
fn build_serve_args_forwards_adb_addr_when_present() {
    use super::native_daemon::build_serve_args;
    let sock = Path::new("/tmp/g2p-test/d.sock");
    let tok = Path::new("/tmp/g2p-test/ws.token");
    let dex = Path::new("/tmp/g2p-test/classes.dex");
    let guards = goat2_phone::PhoneGuardToggles::new(true, false).serve_args();
    let without = build_serve_args(sock, tok, Some(dex), None, &guards);
    assert!(!without.iter().any(|a| a == "--adb-addr"));
    let with_addr = build_serve_args(sock, tok, Some(dex), Some("127.0.0.1:5039"), &guards);
    let pos = with_addr
        .iter()
        .position(|a| a == "--adb-addr")
        .expect("--adb-addr flag");
    assert_eq!(
        with_addr.get(pos + 1).map(|s| s.as_os_str()),
        Some("127.0.0.1:5039".as_ref())
    );
}

/// #6351: `NativeRustIosBackend::check_open_readiness` surfaces `DeveloperModeDisabled` when
/// the daemon reports CoreDeviceError 12040 / Developer Mode off, caches the disabled state so
/// `list_devices` disables automatic USB control, and still permits locked devices to open.
#[tokio::test]
async fn native_backend_check_open_readiness_refuses_developer_mode_disabled_and_allows_locked() {
    let fake = FakeDaemon::start().await;
    let backend = Arc::new(fake.backend());
    let svc = PhysicalIosService::new(backend.clone());
    svc.set_usb_control_default(Arc::new(|_| true));

    // Seed auto-USB control before Developer Mode is discovered off.
    let initial = svc.list_devices().await.unwrap();
    assert!(
        initial
            .iter()
            .find(|d| d.udid.eq_ignore_ascii_case(NATIVE_UDID))
            .expect("listed device")
            .allow_control
    );

    // Locked device MUST still pass pre-open readiness so the agent can call waitAuth.
    *fake.state.lock_state.lock().unwrap() = "locked";
    svc.check_open_readiness(NATIVE_UDID)
        .await
        .expect("locked iOS device must remain openable");

    // Developer Mode off on lock_state probe refuses open with structured developer_mode_disabled
    // and revokes the standing auto-USB control policy immediately.
    fake.state.method_errors.lock().unwrap().insert(
        "lock_state".into(),
        (
            "transport_error",
            "Developer mode is not enabled on device (kAMDMobileImageMounterDiskImageRestricted, CoreDeviceError 12040)".into(),
        ),
    );
    let err = svc
        .check_open_readiness(NATIVE_UDID)
        .await
        .expect_err("Developer Mode off must refuse device.open");
    assert_eq!(err, PhysicalIosError::DeveloperModeDisabled);
    assert_eq!(err.code(), "developer_mode_disabled");
    assert!(!err.retryable());
    assert!(
        !svc.device_policy(NATIVE_UDID).allow_control,
        "auto_usb policy must be revoked immediately when Developer Mode is off"
    );

    // Subsequent list_devices reflects developer_mode: Some(false) and keeps auto USB control off.
    let listed = svc.list_devices().await.unwrap();
    let ipad = listed
        .iter()
        .find(|d| d.udid.eq_ignore_ascii_case(NATIVE_UDID))
        .expect("listed device");
    assert_eq!(ipad.developer_mode, Some(false));
    assert!(
        !ipad.allow_control,
        "USB auto-control must not be granted while Developer Mode is off"
    );

    // Recovery after the person enables Developer Mode: live probe clears stale lockout and
    // list_devices restores automatic USB control.
    fake.state
        .method_errors
        .lock()
        .unwrap()
        .remove("lock_state");
    *fake.state.lock_state.lock().unwrap() = "unlocked";
    svc.check_open_readiness(NATIVE_UDID)
        .await
        .expect("enabling Developer Mode must immediately clear stale disabled state");
    let recovered = svc.list_devices().await.unwrap();
    let recovered_dev = recovered
        .iter()
        .find(|d| d.udid.eq_ignore_ascii_case(NATIVE_UDID))
        .expect("recovered device");
    assert_ne!(recovered_dev.developer_mode, Some(false));
    assert!(recovered_dev.allow_control);

    // Observe refusal with transport_error + CoreDeviceError 12040 also maps to DeveloperModeDisabled.
    fake.state.method_errors.lock().unwrap().insert(
        "observe".into(),
        (
            "transport_error",
            "Developer mode is not enabled on device (CoreDeviceError 12040)".into(),
        ),
    );
    let obs_err = backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .expect_err("observe must map Developer Mode off");
    assert_eq!(obs_err, PhysicalIosError::DeveloperModeDisabled);
}

#[tokio::test]
async fn native_stream_checks_device_video_support_from_daemon_discovery() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    for support in [Some(false), None, Some(true)] {
        *fake.state.video_support.lock().unwrap() = support;
        backend.list_devices().await.unwrap();
        let result = backend
            .operator_stream_endpoint(NATIVE_UDID, "annexb")
            .await;
        if support == Some(false) {
            assert_eq!(result.err().unwrap().code(), "sidecar_unavailable");
        } else {
            assert_eq!(result.unwrap().url, fake.endpoint.stream_url(NATIVE_UDID));
        }
    }
}

#[tokio::test]
async fn native_stream_rediscovers_video_after_peer_change() {
    let old = FakeDaemon::start().await;
    let backend = old.backend();
    *old.state.video_support.lock().unwrap() = Some(false);
    backend.list_devices().await.unwrap();
    let new = FakeDaemon::start().await;
    *new.state.video_support.lock().unwrap() = Some(true);
    std::fs::rename(&new.socket, &old.socket).unwrap();
    backend.adapter().sidecar_status().await.unwrap();
    assert_eq!(
        backend.adapter().supports_hevc_stream(NATIVE_UDID).await,
        None
    );
    backend
        .operator_stream_endpoint(NATIVE_UDID, "annexb")
        .await
        .unwrap();
    assert_eq!(
        backend.adapter().supports_hevc_stream(NATIVE_UDID).await,
        Some(true)
    );
}

#[tokio::test]
async fn native_stream_rediscovers_video_after_transport_error() {
    let fake = FakeDaemon::start().await;
    let backend = fake.backend();
    *fake.state.video_support.lock().unwrap() = Some(true);
    backend.list_devices().await.unwrap();
    let parked = fake.socket.with_extension("parked");
    std::fs::rename(&fake.socket, &parked).unwrap();
    assert!(backend.list_devices().await.is_err());
    *fake.state.video_support.lock().unwrap() = Some(false);
    std::fs::rename(parked, &fake.socket).unwrap();
    let err = backend
        .operator_stream_endpoint(NATIVE_UDID, "annexb")
        .await
        .err()
        .unwrap();
    assert_eq!(err.code(), "sidecar_unavailable");
    assert_eq!(
        backend.adapter().supports_hevc_stream(NATIVE_UDID).await,
        Some(false)
    );
}

#[path = "native_stream_refusal_tests.rs"]
mod native_stream_refusal_tests;
