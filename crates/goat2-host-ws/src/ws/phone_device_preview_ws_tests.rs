//! Red-first & regression tests for Build 19 phone device-preview live WS & input routes:
//! - `POST /api/device/input`
//! - `GET /api/device-hub/vendor/serve-emu/ws`
//! - `GET /ws/device-stream`

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::extract::ws::{Message as AxumWsMsg, WebSocket, WebSocketUpgrade};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    CommandValue, DeviceSettingsRequest, LiveAccessMode, PhoneRelayButton, PhoneRelayInput,
    PhoneTrustLevel, RemoteLiveAccess,
};
use goat2_host_kit::live_access::LiveAccessFence;
use goat2_host_mesh::temp_web_sessions::{TempWebAdmission, TemporaryWebSessions};
use goat2_mesh::pen::{ServiceClient, ServiceTempWeb};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::api::{Command, WsHost};
use crate::assets::AssetService;
use crate::phones::Phones;
use crate::ws::WsOptions;
use crate::ws::phone::{
    PhoneAddr, PhoneDeliveryClient, PhoneGate, PhoneServices, phone_router_with_services,
};

const OWNER: (&str, &str) = (
    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY",
);
const READER: (&str, &str) = (
    "bbbbbbbbbbbbbbbbbbbbbbbbbb",
    "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI",
);
const VERIFIED_KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
const TEST_UI_TOKEN: &str = "test-loopback-ui-token-b19";

#[derive(Debug, Clone)]
pub(super) enum UpstreamWsMsg {
    Text(String),
    Binary(Vec<u8>),
}

type RecordedCommand = (Option<String>, String, PhoneRelayInput);
type RecordedHttp = Arc<Mutex<Vec<(String, String, Option<String>)>>>;
type InflightGate = (Arc<Notify>, Arc<Mutex<Option<oneshot::Receiver<()>>>>);

struct WsTestHost {
    store: Arc<dyn crate::store::ThreadStore>,
    cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
    thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
    live_access: Option<LiveAccessFence>,
    recorded_inputs: Arc<Mutex<Vec<RecordedCommand>>>,
    scoped_ticket_seen: Arc<Mutex<Vec<bool>>>,
    inflight_gate: Option<InflightGate>,
}

#[async_trait::async_trait]
impl WsHost for WsTestHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }
    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }
    fn ui_token(&self) -> String {
        TEST_UI_TOKEN.to_owned()
    }
    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
        self.cards_tx.subscribe()
    }
    fn watch_thread(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        (self.thread_tx.subscribe(), Vec::new())
    }
    fn live_streams(
        &self,
        _id: &goat2_contracts::ThreadId,
        _streams: &[u64],
    ) -> std::collections::HashSet<u64> {
        std::collections::HashSet::new()
    }
    fn running_items(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _id: &goat2_contracts::ThreadId,
        _item: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    async fn command(&self, command: Command) -> crate::api::CommandReply {
        if let Command::DeviceSettings {
            request:
                DeviceSettingsRequest::PhoneInput {
                    host_id,
                    device_id,
                    input,
                },
            ..
        } = command
        {
            let ticket = goat2_host_kit::live_access::scoped_ticket();
            self.scoped_ticket_seen
                .lock()
                .expect("ticket seen")
                .push(ticket.is_some());
            if let Some((entered, release)) = &self.inflight_gate {
                entered.notify_one();
                let rx = release.lock().expect("release").take();
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
            }
            if let Some(Err(denied)) = ticket.as_ref().map(|t| t.check()) {
                let mut err =
                    crate::api::command_error(crate::api::Reason::NotAllowed, denied.message());
                err.reason = denied.reason().to_owned();
                return Err(err);
            }
            self.recorded_inputs
                .lock()
                .expect("inputs")
                .push((host_id, device_id, input));
            return Ok(CommandValue {
                device_settings: Some(Box::new(json!({ "accepted": true }))),
                ..CommandValue::default()
            });
        }
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "not implemented",
        ))
    }
    fn live_access(&self) -> Option<LiveAccessFence> {
        self.live_access.clone()
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) struct WsHarness {
    pub(super) phone_addr: SocketAddr,
    pub(super) phones: Arc<Phones>,
    pub(super) gate: PhoneGate,
    _phone_srv: AbortOnDrop,
    _upstream_srv: AbortOnDrop,
    _temp_guard: goat2_host_mesh::temp_web_sessions::TemporaryWebSessionGuard,
    _dir: tempfile::TempDir,
    pub(super) recorded_inputs: Arc<Mutex<Vec<RecordedCommand>>>,
    scoped_ticket_seen: Arc<Mutex<Vec<bool>>>,
    pub(super) recorded_http: RecordedHttp,
    upstream_ws_queries: Arc<Mutex<Vec<String>>>,
    pub(super) upstream_ws_rx: mpsc::UnboundedReceiver<UpstreamWsMsg>,
    pub(super) upstream_ws_closed: Arc<Notify>,
}

pub(super) async fn spawn_ws_harness(
    live_access: Option<LiveAccessFence>,
    inflight_gate: Option<InflightGate>,
) -> WsHarness {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data_dir = tmp.path().to_path_buf();
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(OWNER.0, OWNER.1);
    phones.add_phone_with_grant_for_test(
        READER.0,
        READER.1,
        PhoneTrustLevel::Owner,
        vec!["orchestration:read".into()],
    );

    let temp_web = TemporaryWebSessions::in_memory();
    let temp_session_id = "tws_b19_ws_test".to_owned();
    let temp_guard = temp_web
        .connect(TempWebAdmission {
            session_id: temp_session_id.clone(),
            noise_pub: VERIFIED_KEY.to_owned(),
            origin: "https://web.trygoat.ai".to_owned(),
            browser_label: None,
            ip_region: None,
            approver_phone_id: OWNER.0.to_owned(),
            expires_at_ms: i64::MAX / 2,
            idle_timeout_ms: 600_000,
        })
        .expect("connect temp web");

    let recorded_http: RecordedHttp = Arc::default();
    let upstream_ws_queries: Arc<Mutex<Vec<String>>> = Arc::default();
    let upstream_ws_closed = Arc::new(Notify::new());
    let (ws_tx, ws_rx) = mpsc::unbounded_channel::<UpstreamWsMsg>();

    let sim_ws_tx = ws_tx.clone();
    let sim_ws_q = upstream_ws_queries.clone();
    let emu_ws_tx = ws_tx.clone();
    let emu_ws_q = upstream_ws_queries.clone();
    let emu_ws_closed = upstream_ws_closed.clone();
    let http_rec = recorded_http.clone();

    let mock_upstream = Router::new()
        .route(
            "/api/device-hub/vendor/serve-sim/helper/ws",
            get(
                move |headers: HeaderMap,
                      uri: axum::http::Uri,
                      ws: WebSocketUpgrade| {
                    let tx = sim_ws_tx.clone();
                    let queries = sim_ws_q.clone();
                    async move {
                        if headers
                            .get(AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            != Some(&format!("Bearer {TEST_UI_TOKEN}"))
                        {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        queries
                            .lock()
                            .expect("q")
                            .push(uri.path_and_query().map(|p| p.as_str()).unwrap_or("").to_owned());
                        ws.on_upgrade(move |mut socket: WebSocket| async move {
                            // Emit serve-sim 0x82 screen config + 0x83 input admitted.
                            let mut cfg = vec![0x82u8];
                            cfg.extend_from_slice(
                                br#"{"width":390,"height":844,"orientation":"portrait","inputUnavailable":false}"#,
                            );
                            let _ = socket.send(AxumWsMsg::Binary(cfg.into())).await;
                            let _ = socket.send(AxumWsMsg::Binary(vec![0x83u8].into())).await;
                            while let Some(Ok(msg)) = socket.next().await {
                                match msg {
                                    AxumWsMsg::Binary(b) => {
                                        let _ = tx.send(UpstreamWsMsg::Binary(b.to_vec()));
                                    }
                                    AxumWsMsg::Text(t) => {
                                        let _ = tx.send(UpstreamWsMsg::Text(t.to_string()));
                                    }
                                    AxumWsMsg::Close(_) => break,
                                    _ => {}
                                }
                            }
                        })
                    }
                },
            ),
        )
        .route(
            "/api/device-hub/vendor/serve-emu/ws",
            get(
                move |headers: HeaderMap,
                      uri: axum::http::Uri,
                      ws: WebSocketUpgrade| {
                    let tx = emu_ws_tx.clone();
                    let queries = emu_ws_q.clone();
                    let closed = emu_ws_closed.clone();
                    async move {
                        if headers
                            .get(AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            != Some(&format!("Bearer {TEST_UI_TOKEN}"))
                        {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        queries
                            .lock()
                            .expect("q")
                            .push(uri.path_and_query().map(|p| p.as_str()).unwrap_or("").to_owned());
                        ws.on_upgrade(move |mut socket: WebSocket| async move {
                            let _ = socket
                                .send(AxumWsMsg::Text(
                                    r#"{"type":"config","width":412,"height":915,"orientation":"portrait"}"#
                                        .into(),
                                ))
                                .await;
                            while let Some(Ok(msg)) = socket.next().await {
                                match msg {
                                    AxumWsMsg::Text(t) => {
                                        let _ = tx.send(UpstreamWsMsg::Text(t.to_string()));
                                    }
                                    AxumWsMsg::Binary(b) => {
                                        let _ = tx.send(UpstreamWsMsg::Binary(b.to_vec()));
                                    }
                                    AxumWsMsg::Close(_) => break,
                                    _ => {}
                                }
                            }
                            closed.notify_waiters();
                        })
                    }
                },
            ),
        )
        .route(
            "/{*rest}",
            any(move |req: axum::extract::Request| {
                let recorded = http_rec.clone();
                async move {
                    if req
                        .headers()
                        .get(AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        != Some(&format!("Bearer {TEST_UI_TOKEN}"))
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    let method = req.method().as_str().to_owned();
                    let pq = req
                        .uri()
                        .path_and_query()
                        .map(|p| p.as_str().to_owned())
                        .unwrap_or_default();
                    let bytes = axum::body::to_bytes(req.into_body(), 128 * 1024)
                        .await
                        .unwrap_or_default();
                    let body_str =
                        (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned());
                    recorded.lock().expect("http").push((method, pq, body_str));
                    (StatusCode::OK, axum::Json(json!({ "ok": true }))).into_response()
                }
            }),
        );

    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind upstream");
    let upstream_port = upstream_listener.local_addr().expect("addr").port();
    let upstream_srv = AbortOnDrop(tokio::spawn(async move {
        let _ = axum::serve(upstream_listener, mock_upstream).await;
    }));

    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(&data_dir)
            .expect("store")
            .0,
    );
    let assets = Arc::new(AssetService::new(data_dir.clone(), store.clone(), None));
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let recorded_inputs: Arc<Mutex<Vec<RecordedCommand>>> = Arc::default();
    let scoped_ticket_seen: Arc<Mutex<Vec<bool>>> = Arc::default();

    let host: Arc<dyn WsHost> = Arc::new(WsTestHost {
        store,
        cards_tx,
        thread_tx,
        live_access,
        recorded_inputs: recorded_inputs.clone(),
        scoped_ticket_seen: scoped_ticket_seen.clone(),
        inflight_gate,
    });

    let services = PhoneServices {
        assets: Some(assets),
        account_data_dir: Some(data_dir.clone()),
        temp_web_sessions: Some(temp_web),
        host_bound_port: Some(upstream_port),
        ..PhoneServices::default()
    };

    let clients: HashMap<&'static str, Arc<PhoneDeliveryClient>> = [
        (
            "owner",
            Arc::new(PhoneDeliveryClient::Client(ServiceClient {
                id: OWNER.0.to_owned(),
                noise_pub: OWNER.1.to_owned(),
                account_verified: false,
            })),
        ),
        (
            "reader",
            Arc::new(PhoneDeliveryClient::Client(ServiceClient {
                id: READER.0.to_owned(),
                noise_pub: READER.1.to_owned(),
                account_verified: false,
            })),
        ),
        (
            "verified-browser",
            Arc::new(PhoneDeliveryClient::Client(ServiceClient {
                id: "web-acct:0123456789abcdef".to_owned(),
                noise_pub: VERIFIED_KEY.to_owned(),
                account_verified: true,
            })),
        ),
        (
            "temp-web",
            Arc::new(PhoneDeliveryClient::TemporaryWeb(ServiceTempWeb {
                session_id: temp_session_id,
                noise_pub: VERIFIED_KEY.to_owned(),
                origin: "https://web.trygoat.ai".to_owned(),
                approver_phone_id: OWNER.0.to_owned(),
                expires_at_ms: u64::MAX / 2,
                idle_timeout_ms: 600_000,
            })),
        ),
    ]
    .into_iter()
    .collect();
    let clients = Arc::new(clients);
    let gate = PhoneGate::new();

    let router = phone_router_with_services(
        host,
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
        services,
    )
    .layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let clients = clients.clone();
            async move {
                let who = req
                    .headers()
                    .get("x-test-phone")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("owner")
                    .to_owned();
                let client = clients.get(who.as_str()).expect("test phone").clone();
                req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                next.run(req).await
            }
        },
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind phone");
    let phone_addr = listener.local_addr().expect("addr");
    let phone_srv = AbortOnDrop(tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    }));

    WsHarness {
        phone_addr,
        phones,
        gate,
        _phone_srv: phone_srv,
        _upstream_srv: upstream_srv,
        _temp_guard: temp_guard,
        _dir: tmp,
        recorded_inputs,
        scoped_ticket_seen,
        recorded_http,
        upstream_ws_queries,
        upstream_ws_rx: ws_rx,
        upstream_ws_closed,
    }
}

pub(super) fn assert_security_headers(headers: &HeaderMap) {
    assert_eq!(
        headers.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert!(headers.get("access-control-allow-origin").is_none());
}

pub(super) fn ws_request(addr: SocketAddr, path: &str, who: &str) -> axum::http::Request<()> {
    let mut req = format!("ws://{addr}{path}")
        .into_client_request()
        .expect("ws req");
    req.headers_mut()
        .insert("x-test-phone", who.parse().expect("hdr"));
    req
}

pub(super) async fn next_text_json<S>(ws: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<TungMsg, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("ws frame timeout")
        .expect("stream")
        .expect("msg");
    let TungMsg::Text(t) = msg else {
        panic!("expected text frame, got {msg:?}");
    };
    serde_json::from_str(&t).expect("json")
}

#[tokio::test]
async fn b19_post_device_input_supports_phone_relay_and_rotate_and_enforces_security() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let h = spawn_ws_harness(Some(fence.clone()), None).await;
    let client = reqwest::Client::new();
    let url = format!("http://{}/api/device/input", h.phone_addr);

    // All canonical PhoneRelayInput variants succeed with scoped LiveAccessTicket.
    for body in [
        json!({
            "deviceId": "SIM-UUID-1",
            "hostId": "local",
            "platform": "ios",
            "input": { "type": "tap", "x": 5000, "y": 2500 }
        }),
        json!({
            "deviceId": "SIM-UUID-1",
            "input": { "type": "swipe", "x1": 1000, "y1": 8000, "x2": 1000, "y2": 2000, "durationMs": 300 }
        }),
        json!({
            "deviceId": "emulator-5554",
            "platform": "android",
            "input": { "type": "button", "name": "back" }
        }),
        json!({
            "deviceId": "SIM-UUID-1",
            "input": { "type": "pressKey", "key": "Enter" }
        }),
        json!({
            "deviceId": "SIM-UUID-1",
            "input": { "type": "releaseHid" }
        }),
    ] {
        let resp = client
            .post(&url)
            .header("x-test-phone", "owner")
            .json(&body)
            .send()
            .await
            .expect("post input");
        assert_eq!(resp.status(), StatusCode::OK, "body={body}");
        assert_security_headers(resp.headers());
    }
    let inputs = h.recorded_inputs.lock().expect("inputs").clone();
    assert_eq!(inputs.len(), 5);
    assert_eq!(inputs[0].2, PhoneRelayInput::Tap { x: 5000, y: 2500 });
    assert_eq!(
        inputs[2].2,
        PhoneRelayInput::Button {
            name: PhoneRelayButton::Back
        }
    );
    assert!(
        h.scoped_ticket_seen
            .lock()
            .expect("tickets")
            .iter()
            .all(|seen| *seen),
        "every PhoneInput command must run inside REMOTE_LIVE_TICKET scope"
    );

    // Rotate payload routes to loopback POST /api/device/action with setOrientation.
    let resp = client
        .post(&url)
        .header("x-test-phone", "owner")
        .json(&json!({
            "deviceId": "SIM-UUID-1",
            "hostId": "local",
            "platform": "ios",
            "input": { "type": "rotate", "orientation": "landscape_left" }
        }))
        .send()
        .await
        .expect("rotate");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_security_headers(resp.headers());
    let http_calls = h.recorded_http.lock().expect("http").clone();
    assert_eq!(http_calls.len(), 1);
    assert_eq!(http_calls[0].1, "/api/device/action");
    let action_json: Value =
        serde_json::from_str(http_calls[0].2.as_deref().unwrap_or("")).expect("action json");
    assert_eq!(action_json["type"], "setOrientation");
    assert_eq!(action_json["deviceId"], "SIM-UUID-1");
    assert_eq!(action_json["value"], "landscape_left");

    // Validation negatives: out-of-range coord, unknown field, non-local hostId, bad orientation, query param.
    for bad in [
        json!({"deviceId": "SIM-1", "input": {"type": "tap", "x": 10001, "y": 500}}),
        json!({"deviceId": "SIM-1", "input": {"type": "tap", "x": 100, "y": 100}, "extra": 1}),
        json!({"deviceId": "SIM-1", "hostId": "remote", "input": {"type": "tap", "x": 100, "y": 100}}),
        json!({"deviceId": "../etc", "input": {"type": "tap", "x": 100, "y": 100}}),
        json!({"deviceId": "SIM-1", "input": {"type": "rotate", "orientation": "upside_invalid"}}),
        json!({"deviceId": "SIM-1", "input": {"type": "pressKey", "key": ""}}),
    ] {
        let resp = client
            .post(&url)
            .header("x-test-phone", "owner")
            .json(&bad)
            .send()
            .await
            .expect("bad input");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "bad={bad}");
        assert_security_headers(resp.headers());
    }
    let query_resp = client
        .post(format!("{url}?foo=bar"))
        .header("x-test-phone", "owner")
        .json(&json!({"deviceId": "SIM-1", "input": {"type": "releaseHid"}}))
        .send()
        .await
        .expect("query");
    assert_eq!(query_resp.status(), StatusCode::BAD_REQUEST);

    // Non-owner / Origin / View-only / Off all refused 403.
    for who in ["reader", "verified-browser", "temp-web"] {
        let resp = client
            .post(&url)
            .header("x-test-phone", who)
            .json(&json!({"deviceId": "SIM-1", "input": {"type": "releaseHid"}}))
            .send()
            .await
            .expect("who");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "who={who}");
    }
    let origin_resp = client
        .post(&url)
        .header("x-test-phone", "owner")
        .header(ORIGIN, "https://evil.example")
        .json(&json!({"deviceId": "SIM-1", "input": {"type": "releaseHid"}}))
        .send()
        .await
        .expect("origin");
    assert_eq!(origin_resp.status(), StatusCode::FORBIDDEN);

    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let view_resp = client
        .post(&url)
        .header("x-test-phone", "owner")
        .json(&json!({"deviceId": "SIM-1", "input": {"type": "tap", "x": 100, "y": 100}}))
        .send()
        .await
        .expect("view only");
    assert_eq!(view_resp.status(), StatusCode::FORBIDDEN);
    let body: Value = view_resp.json().await.expect("json");
    assert_eq!(body["code"], "live_access_view_only");
}

#[tokio::test]
async fn b19_ws_device_stream_bridges_ios_binary_and_android_text_and_enforces_live_revocation() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let mut h = spawn_ws_harness(Some(fence.clone()), None).await;

    // 1. iOS Simulator over /ws/device-stream (text-JSON <-> serve-sim tagged binary).
    let req = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=SIM-UUID-1&hostId=local&platform=ios",
        "owner",
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect ios device-stream");

    // Expect translated 0x82 screen config & 0x83 input connected text-JSON frames.
    let v1 = next_text_json(&mut ws).await;
    assert_eq!(v1["type"], "screen");
    assert_eq!(v1["width"], 390.0);
    assert_eq!(v1["height"], 844.0);
    assert_eq!(v1["orientation"], "portrait");
    assert_eq!(v1["inputUnavailable"], false);

    let v2 = next_text_json(&mut ws).await;
    assert_eq!(v2["type"], "input");
    assert_eq!(v2["connected"], true);

    // Send unified text-JSON touch, button, key, orientation -> verify serve-sim binary upstream.
    for payload in [
        r#"{"type":"touch","phase":"begin","x":0.5,"y":0.25}"#,
        r#"{"type":"button","button":"home"}"#,
        r#"{"type":"key","phase":"down","usage":40}"#,
        r#"{"type":"orientation","orientation":"landscape_left"}"#,
    ] {
        ws.send(TungMsg::Text(payload.into()))
            .await
            .expect("send ios");
    }

    let mut received_tags = Vec::new();
    for _ in 0..4 {
        let msg = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
            .await
            .expect("upstream timeout")
            .expect("upstream msg");
        let UpstreamWsMsg::Binary(bytes) = msg else {
            panic!("expected serve-sim binary frame, got {msg:?}");
        };
        received_tags.push(bytes[0]);
    }
    assert_eq!(received_tags, vec![0x03, 0x04, 0x06, 0x07]);

    // Lower live access Control -> View: host flushes owed touch end + key up releases, emits
    // input connected=false, and drops further input.
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let v_low = next_text_json(&mut ws).await;
    assert_eq!(v_low["type"], "input");
    assert_eq!(v_low["connected"], false);

    // Drain the 2 owed release frames (0x03 touch end, 0x06 key up) flushed on Control -> View.
    let mut release_tags = Vec::new();
    for _ in 0..2 {
        let msg = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
            .await
            .expect("release timeout")
            .expect("release msg");
        let UpstreamWsMsg::Binary(bytes) = msg else {
            panic!("expected serve-sim binary release frame, got {msg:?}");
        };
        release_tags.push(bytes[0]);
    }
    assert_eq!(release_tags, vec![0x03, 0x06]);

    // Sending input after lowering must NOT reach upstream and reports input=false.
    ws.send(TungMsg::Text(r#"{"type":"button","button":"home"}"#.into()))
        .await
        .expect("send denied");
    let v_ack = next_text_json(&mut ws).await;
    assert_eq!(v_ack["type"], "input");
    assert_eq!(v_ack["connected"], false);
    assert!(
        tokio::time::timeout(Duration::from_millis(150), h.upstream_ws_rx.recv())
            .await
            .is_err(),
        "input must not reach upstream after Control -> View lowering"
    );

    // Lower live access View -> Off: host emits unauthorized and closes the stream.
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Off,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let v_unauth = next_text_json(&mut ws).await;
    assert_eq!(v_unauth["type"], "unauthorized");

    // Restore Control and verify Android /ws/device-stream (unified text-JSON -> serve-emu/ws).
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let android_req = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=emulator-5554&hostId=local&platform=android",
        "owner",
    );
    let (mut android_ws, _) = tokio_tungstenite::connect_async(android_req)
        .await
        .expect("connect android device-stream");
    let a_v1 = next_text_json(&mut android_ws).await;
    assert_eq!(a_v1["type"], "input");
    assert_eq!(a_v1["connected"], true);

    for payload in [
        r#"{"type":"touch","phase":"begin","x":0.4,"y":0.6}"#,
        r#"{"type":"button","button":"back"}"#,
        r#"{"type":"text","text":"hello"}"#,
    ] {
        android_ws
            .send(TungMsg::Text(payload.into()))
            .await
            .expect("send android");
    }

    let mut android_up = Vec::new();
    for _ in 0..3 {
        let msg = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
            .await
            .expect("android upstream timeout")
            .expect("msg");
        let UpstreamWsMsg::Text(s) = msg else {
            panic!("expected serve-emu text frame, got {msg:?}");
        };
        android_up.push(serde_json::from_str::<Value>(&s).expect("json"));
    }
    assert_eq!(android_up[0]["type"], "touch");
    assert_eq!(android_up[0]["action"], "down");
    assert_eq!(android_up[1]["type"], "back");
    assert_eq!(android_up[2]["type"], "text");
    assert_eq!(android_up[2]["text"], "hello");
    let _ = android_ws.close(None).await;
    // Closing mid-drag flushes the owed Android touch up release frame.
    let android_up_rel = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("android close flush")
        .expect("msg");
    assert!(matches!(android_up_rel, UpstreamWsMsg::Text(ref s) if s.contains("\"up\"")));

    // Direct /api/device-hub/vendor/serve-emu/ws proxy + pairing revocation.
    let emu_req = ws_request(
        h.phone_addr,
        "/api/device-hub/vendor/serve-emu/ws?device=emulator-5554&hostId=local&video=0",
        "owner",
    );
    let (mut emu_ws, _) = tokio_tungstenite::connect_async(emu_req)
        .await
        .expect("connect serve-emu/ws");
    emu_ws
        .send(TungMsg::Text(r#"{"type":"home"}"#.into()))
        .await
        .expect("send home");
    let emu_up = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("emu upstream timeout")
        .expect("emu msg");
    let UpstreamWsMsg::Text(emu_text) = emu_up else {
        panic!("expected serve-emu text frame, got {emu_up:?}");
    };
    assert_eq!(emu_text, r#"{"type":"home"}"#);

    // Revoking phone pairing mid-stream cuts serve-emu/ws with unauthorized.
    h.phones
        .remove(&[OWNER.0.to_owned()])
        .await
        .expect("remove owner phone");
    let mut saw_unauth = false;
    for _ in 0..4 {
        match tokio::time::timeout(Duration::from_secs(3), emu_ws.next()).await {
            Ok(Some(Ok(TungMsg::Text(t)))) if t.contains("\"unauthorized\"") => {
                saw_unauth = true;
                break;
            }
            Ok(Some(Ok(TungMsg::Text(_)))) => continue,
            _ => break,
        }
    }
    assert!(
        saw_unauth,
        "revoking owner phone pairing must emit unauthorized and cut serve-emu/ws"
    );
    let _ = h.gate;
    let _ = h.upstream_ws_queries;
}

#[tokio::test]
async fn b19_ws_routes_reject_bad_queries_origin_unauthorized_and_keep_serve_sim_raw_404() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let h = spawn_ws_harness(Some(fence.clone()), None).await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", h.phone_addr);

    // Raw serve-sim/helper/ws remains 404 (not mounted on phone router; iOS uses /ws/device-stream).
    let raw_sim = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-sim/helper/ws?device=SIM-1"
        ))
        .header("x-test-phone", "owner")
        .send()
        .await
        .expect("raw sim");
    assert_eq!(raw_sim.status(), StatusCode::NOT_FOUND);

    // Invalid query params rejected 400.
    for bad in [
        "/ws/device-stream",
        "/ws/device-stream?device=SIM-1",
        "/ws/device-stream?device=SIM-1&platform=windows",
        "/ws/device-stream?device=SIM-1&platform=ios&hostId=remote",
        "/ws/device-stream?device=SIM-1&platform=ios&wsTicket=tok",
        "/api/device-hub/vendor/serve-emu/ws",
        "/api/device-hub/vendor/serve-emu/ws?device=emu&hostId=remote",
        "/api/device-hub/vendor/serve-emu/ws?device=emu&video=1",
        "/api/device-hub/vendor/serve-emu/ws?device=emu&video=2",
        "/api/device-hub/vendor/serve-emu/ws?device=emu&wsTicket=tok",
    ] {
        let resp = client
            .get(format!("{base}{bad}"))
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("bad ws query");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "path={bad}");
        assert_security_headers(resp.headers());
    }

    // serve-emu/ws requires Control (View-only -> 403 live_access_view_only).
    let emu_view = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-emu/ws?device=emulator-5554&video=0"
        ))
        .header("x-test-phone", "owner")
        .send()
        .await
        .expect("emu view");
    assert_eq!(emu_view.status(), StatusCode::FORBIDDEN);
    let v: Value = emu_view.json().await.expect("json");
    assert_eq!(v["code"], "live_access_view_only");

    // Origin header rejected 403.
    let origin = client
        .get(format!("{base}/ws/device-stream?device=SIM-1&platform=ios"))
        .header("x-test-phone", "owner")
        .header(ORIGIN, "https://app.example")
        .send()
        .await
        .expect("origin");
    assert_eq!(origin.status(), StatusCode::FORBIDDEN);

    // Devices=Off refuses /ws/device-stream with 403 live_access_off.
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Off,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let off = client
        .get(format!("{base}/ws/device-stream?device=SIM-1&platform=ios"))
        .header("x-test-phone", "owner")
        .send()
        .await
        .expect("off");
    assert_eq!(off.status(), StatusCode::FORBIDDEN);
    let v: Value = off.json().await.expect("json");
    assert_eq!(v["code"], "live_access_off");
}

#[tokio::test]
async fn device_stream_flushes_held_inputs_on_upstream_error_and_mid_swipe_disconnect() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let mut h = spawn_ws_harness(Some(fence), None).await;

    // 1. Mid-swipe client disconnect must preempt the long swipe immediately and flush owed touch end.
    let ios_req = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=SIM-SWIPE&hostId=local&platform=ios",
        "owner",
    );
    let (mut ios_ws, _) = tokio_tungstenite::connect_async(ios_req)
        .await
        .expect("connect ios device-stream");
    let _ = next_text_json(&mut ios_ws).await; // screen
    let _ = next_text_json(&mut ios_ws).await; // input

    // Also hold a key before starting a 4-second swipe.
    ios_ws
        .send(TungMsg::Text(
            r#"{"type":"key","phase":"down","usage":4}"#.into(),
        ))
        .await
        .expect("key down");
    let key_down = tokio::time::timeout(Duration::from_secs(2), h.upstream_ws_rx.recv())
        .await
        .expect("key down upstream")
        .expect("msg");
    assert!(matches!(key_down, UpstreamWsMsg::Binary(ref b) if b[0] == 0x06));

    ios_ws
        .send(TungMsg::Text(
            r#"{"type":"swipe","x1":0.1,"y1":0.2,"x2":0.9,"y2":0.8,"durationMs":4000}"#.into(),
        ))
        .await
        .expect("swipe");
    // Wait for swipe begin to reach upstream, then immediately disconnect client mid-swipe!
    let swipe_begin = tokio::time::timeout(Duration::from_secs(2), h.upstream_ws_rx.recv())
        .await
        .expect("swipe begin upstream")
        .expect("msg");
    assert!(
        matches!(swipe_begin, UpstreamWsMsg::Binary(ref b) if b[0] == 0x03 && std::str::from_utf8(&b[1..]).unwrap_or("").contains("\"begin\"")),
        "expected swipe begin, got {swipe_begin:?}"
    );
    let disconnect_at = tokio::time::Instant::now();
    drop(ios_ws);

    // Both touch "end" and key "up" MUST be flushed promptly (<1s, NOT waiting 4s for swipe to finish!).
    let mut saw_touch_end = false;
    let mut saw_key_up = false;
    let flush_res = tokio::time::timeout(Duration::from_millis(1200), async {
        while !(saw_touch_end && saw_key_up) {
            let Some(msg) = h.upstream_ws_rx.recv().await else {
                break;
            };
            if let UpstreamWsMsg::Binary(b) = msg {
                let payload = std::str::from_utf8(&b[1..]).unwrap_or("");
                if b[0] == 0x03 && payload.contains("\"end\"") {
                    saw_touch_end = true;
                }
                if b[0] == 0x06 && payload.contains("\"up\"") && payload.contains("4") {
                    saw_key_up = true;
                }
            }
        }
    })
    .await;
    assert!(
        flush_res.is_ok() && saw_touch_end && saw_key_up,
        "mid-swipe disconnect must flush touch end ({saw_touch_end}) and held key up ({saw_key_up}) promptly (elapsed {:?})",
        disconnect_at.elapsed()
    );
}

#[tokio::test]
async fn device_stream_drops_stale_frames_under_backpressure_without_blocking_input() {
    // Dedicated mock upstream that pushes a burst of JPEG frames on demand and records client inputs.
    let tmp = tempfile::tempdir().expect("tempdir");
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(OWNER.0, OWNER.1);
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let (up_in_tx, mut up_in_rx) = mpsc::unbounded_channel::<UpstreamWsMsg>();
    let (blast_tx, blast_rx) = oneshot::channel::<()>();
    let blast_rx = Arc::new(Mutex::new(Some(blast_rx)));
    let blast_done = Arc::new(Notify::new());
    let blast_done_srv = blast_done.clone();

    let mock_upstream = Router::new()
        .route(
            "/api/device-hub/vendor/serve-sim/helper/ws",
            get(move |ws: WebSocketUpgrade| {
                let up_in_tx = up_in_tx.clone();
                let blast_rx = blast_rx.clone();
                let blast_done = blast_done_srv.clone();
                async move {
                    ws.on_upgrade(move |socket: WebSocket| async move {
                        let (mut tx, mut rx) = socket.split();
                        let reader = tokio::spawn(async move {
                            while let Some(Ok(msg)) = rx.next().await {
                                match msg {
                                    AxumWsMsg::Binary(b) => {
                                        let _ = up_in_tx.send(UpstreamWsMsg::Binary(b.to_vec()));
                                    }
                                    AxumWsMsg::Text(t) => {
                                        let _ = up_in_tx.send(UpstreamWsMsg::Text(t.to_string()));
                                    }
                                    AxumWsMsg::Close(_) => break,
                                    _ => {}
                                }
                            }
                        });
                        let _ = tx.send(AxumWsMsg::Binary(vec![0x83u8].into())).await;
                        let rx = blast_rx.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                        // Blast 80 large 64 KiB synthetic JPEG frames (~5.1 MB) to backpressure slow client.
                        for idx in 0..80u8 {
                            let mut jpg = vec![0xFFu8, 0xD8, 0xFF, 0xE0, idx];
                            jpg.resize(64 * 1024, idx);
                            if tx.send(AxumWsMsg::Binary(jpg.into())).await.is_err() {
                                break;
                            }
                        }
                        blast_done.notify_one();
                        let _ = reader.await;
                    })
                }
            }),
        )
        .fallback(any(|| async { StatusCode::OK }));
    let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_port = up_listener.local_addr().unwrap().port();
    let _up_srv = AbortOnDrop(tokio::spawn(async move {
        let _ = axum::serve(up_listener, mock_upstream).await;
    }));

    let (store, _) = crate::store::LaneAStore::open_unsynced(tmp.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
    let assets = Arc::new(AssetService::new(
        tmp.path().to_path_buf(),
        store.clone(),
        None,
    ));
    let host: Arc<dyn WsHost> = Arc::new(WsTestHost {
        store,
        cards_tx: tokio::sync::broadcast::channel(8).0,
        thread_tx: tokio::sync::broadcast::channel(8).0,
        live_access: Some(fence),
        recorded_inputs: Arc::default(),
        scoped_ticket_seen: Arc::default(),
        inflight_gate: None,
    });
    let gate = PhoneGate::default();
    let services = PhoneServices {
        assets: Some(assets),
        account_data_dir: Some(tmp.path().to_path_buf()),
        host_bound_port: Some(up_port),
        ..PhoneServices::default()
    };
    let phone_app = phone_router_with_services(host, phones, gate, WsOptions::default(), services);
    let phone_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let phone_addr = phone_listener.local_addr().unwrap();
    let _phone_srv = AbortOnDrop(tokio::spawn(async move {
        let app = phone_app.layer(axum::middleware::from_fn(
            |mut req: axum::extract::Request, next: axum::middleware::Next| async move {
                req.extensions_mut().insert(ConnectInfo(PhoneAddr(Arc::new(
                    PhoneDeliveryClient::Client(ServiceClient {
                        id: OWNER.0.to_owned(),
                        noise_pub: OWNER.1.to_owned(),
                        account_verified: false,
                    }),
                ))));
                next.run(req).await
            },
        ));
        let _ = axum::serve(phone_listener, app).await;
    }));

    let req = ws_request(
        phone_addr,
        "/ws/device-stream?device=SIM-BP&hostId=local&platform=ios",
        "owner",
    );
    let (mut client_ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect device-stream");
    let admitted = next_text_json(&mut client_ws).await;
    assert_eq!(admitted["type"], "input");

    // Stop reading client_ws completely while upstream blasts 80 x 64 KiB frames!
    let _ = blast_tx.send(());
    tokio::time::timeout(Duration::from_secs(3), blast_done.notified())
        .await
        .expect("upstream frame blast must be drained with frame-drop backpressure rather than stalling");

    // Client input sent while frames were backpressured MUST reach upstream immediately!
    client_ws
        .send(TungMsg::Text(
            r#"{"type":"touch","phase":"begin","x":0.5,"y":0.5}"#.into(),
        ))
        .await
        .expect("send touch");
    let touch_msg = tokio::time::timeout(Duration::from_secs(2), up_in_rx.recv())
        .await
        .expect("touch input must not be blocked by slow frame drain")
        .expect("touch msg");
    assert!(matches!(touch_msg, UpstreamWsMsg::Binary(ref b) if b[0] == 0x03));

    // Resume reading client_ws: stale intermediate frames should have been dropped (< 80 frames)
    // and the latest frame (idx 79) must arrive!
    let mut frames_received = 0usize;
    let mut saw_latest = false;
    use base64::Engine as _;
    while let Ok(Some(Ok(TungMsg::Text(t)))) =
        tokio::time::timeout(Duration::from_millis(300), client_ws.next()).await
    {
        let v: Value = serde_json::from_str(&t).unwrap();
        if v["type"] == "frame" {
            frames_received += 1;
            if let Some(b64) = v["data"].as_str()
                && let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64)
                && raw.get(4) == Some(&79)
            {
                saw_latest = true;
            }
        }
    }
    assert!(
        saw_latest,
        "latest frame (79) must be delivered after backpressure (received {frames_received} frames)"
    );
    assert!(
        frames_received < 40,
        "backpressure must drop stale intermediate frames instead of queuing all 80 (received {frames_received})"
    );
}
