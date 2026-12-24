use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use goat2_contracts::{
    LiveAccessMode, McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthLoginResponse,
    McpOAuthStatusResponse, PhoneTrustLevel, RemoteLiveAccess,
};
use goat2_host_kit::live_access::LiveAccessFence;
use goat2_host_mesh::temp_web_sessions::{TempWebAdmission, TemporaryWebSessions};
use goat2_host_ports::mcp_oauth::McpOAuthCallback;
use goat2_mesh::pen::{ServiceClient, ServiceTempWeb};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Notify, oneshot};

use crate::api::WsHost;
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
const NO_READ: (&str, &str) = (
    "cccccccccccccccccccccccccc",
    "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg",
);
const VERIFIED_KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
const TEST_UI_TOKEN: &str = "test-loopback-ui-token-0123456789";

struct RecordingOAuthApi {
    seen_redirects: Mutex<Vec<String>>,
}

impl RecordingOAuthApi {
    fn new() -> Self {
        Self {
            seen_redirects: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl goat2_host_ports::mcp_oauth::McpOAuthApi for RecordingOAuthApi {
    fn status(&self) -> McpOAuthStatusResponse {
        McpOAuthStatusResponse {
            google_data_pending_purge: Vec::new(),
            connections: Vec::new(),
        }
    }

    async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        self.seen_redirects
            .lock()
            .expect("redirects")
            .push(redirect_uri.to_owned());
        Ok(McpOAuthLoginResponse {
            server: req.server,
            authorization_url: format!(
                "https://oauth.example.test/authorize?redirect_uri={redirect_uri}"
            ),
            expires_at_ms: 9_999_999_999_999,
        })
    }

    async fn complete_login(
        &self,
        _callback: McpOAuthCallback,
    ) -> Result<String, McpOAuthErrorCode> {
        Ok("srv".to_owned())
    }

    async fn revoke(&self, _server: &str) -> Result<(), McpOAuthErrorCode> {
        Ok(())
    }
}

struct TestHost {
    store: Arc<dyn crate::store::ThreadStore>,
    cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
    thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
    live_access: Option<LiveAccessFence>,
    oauth: Option<Arc<RecordingOAuthApi>>,
}

#[async_trait::async_trait]
impl WsHost for TestHost {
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
    async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "not implemented",
        ))
    }
    fn live_access(&self) -> Option<LiveAccessFence> {
        self.live_access.clone()
    }
    fn mcp_oauth_api(&self) -> Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>> {
        self.oauth
            .clone()
            .map(|api| api as Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>)
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

type RecordedUpstream = Arc<Mutex<Vec<(String, String, Option<String>)>>>;
type InflightGate = (Arc<Notify>, Arc<Mutex<Option<oneshot::Receiver<()>>>>);

struct Harness {
    phone_addr: SocketAddr,
    _phone_srv: AbortOnDrop,
    _upstream_srv: Option<AbortOnDrop>,
    _temp_guard: goat2_host_mesh::temp_web_sessions::TemporaryWebSessionGuard,
    _dir: tempfile::TempDir,
    data_dir: std::path::PathBuf,
    oauth: Arc<RecordingOAuthApi>,
    recorded_upstream: RecordedUpstream,
}

async fn spawn_harness(
    live_access: Option<LiveAccessFence>,
    upstream_port_override: Option<u16>,
    mount_mock_upstream: bool,
    inflight_gate: Option<InflightGate>,
) -> Harness {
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
    phones.add_phone_with_grant_for_test(
        NO_READ.0,
        NO_READ.1,
        PhoneTrustLevel::Owner,
        vec!["memory:read".into()],
    );

    let temp_web = TemporaryWebSessions::in_memory();
    let temp_session_id = "tws_test_session_1".to_owned();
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

    let recorded_upstream: RecordedUpstream = Arc::default();
    let (upstream_port, upstream_srv) = if mount_mock_upstream {
        let recorded = recorded_upstream.clone();
        let gate = inflight_gate.clone();
        let mock_app = Router::new()
            .route(
                "/{*rest}",
                any(move |req: axum::extract::Request| {
                    let recorded = recorded.clone();
                    let gate = gate.clone();
                    async move {
                        let auth = req
                            .headers()
                            .get(AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        if auth.as_deref() != Some(&format!("Bearer {TEST_UI_TOKEN}")) {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        let method = req.method().as_str().to_owned();
                        let path_and_query = req
                            .uri()
                            .path_and_query()
                            .map(|pq| pq.as_str().to_owned())
                            .unwrap_or_default();
                        let body_bytes = axum::body::to_bytes(req.into_body(), 128 * 1024)
                            .await
                            .unwrap_or_default();
                        let body_str = (!body_bytes.is_empty())
                            .then(|| String::from_utf8_lossy(&body_bytes).into_owned());
                        recorded.lock().expect("recorded").push((
                            method.clone(),
                            path_and_query.clone(),
                            body_str.clone(),
                        ));
                        if let Some((entered, release)) = gate {
                            entered.notify_one();
                            let rx = release.lock().expect("release").take();
                            if let Some(rx) = rx {
                                let _ = rx.await;
                            }
                        }
                        if path_and_query.contains("screenshot") {
                            let mut resp = (
                                StatusCode::OK,
                                [(CONTENT_TYPE, "image/png")],
                                vec![0x89, b'P', b'N', b'G'],
                            )
                                .into_response();
                            resp.headers_mut().insert(
                                axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
                                axum::http::HeaderValue::from_static("https://evil.example"),
                            );
                            return resp;
                        }
                        let mut resp = (
                            StatusCode::OK,
                            axum::Json(json!({
                                "ok": true,
                                "path": path_and_query,
                                "body": body_str,
                            })),
                        )
                            .into_response();
                        resp.headers_mut().insert(
                            axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
                            axum::http::HeaderValue::from_static("https://evil.example"),
                        );
                        resp
                    }
                }),
            )
            .route("/", get(|| async { StatusCode::OK }))
            .route("/unused", post(|| async { StatusCode::OK }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind upstream");
        let port = listener.local_addr().expect("addr").port();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });
        (Some(port), Some(AbortOnDrop(handle)))
    } else {
        (upstream_port_override, None)
    };

    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(&data_dir)
            .expect("store")
            .0,
    );
    let assets = Arc::new(AssetService::new(data_dir.clone(), store.clone(), None));
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let oauth = Arc::new(RecordingOAuthApi::new());
    let host: Arc<dyn WsHost> = Arc::new(TestHost {
        store,
        cards_tx,
        thread_tx,
        live_access,
        oauth: Some(oauth.clone()),
    });

    let services = PhoneServices {
        assets: Some(assets),
        account_data_dir: Some(data_dir.clone()),
        temp_web_sessions: Some(temp_web),
        host_bound_port: upstream_port,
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
            "no-read",
            Arc::new(PhoneDeliveryClient::Client(ServiceClient {
                id: NO_READ.0.to_owned(),
                noise_pub: NO_READ.1.to_owned(),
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

    let router = phone_router_with_services(
        host,
        phones,
        PhoneGate::new(),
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
        .expect("bind phone router");
    let phone_addr = listener.local_addr().expect("phone addr");
    let phone_srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Harness {
        phone_addr,
        _phone_srv: AbortOnDrop(phone_srv),
        _upstream_srv: upstream_srv,
        _temp_guard: temp_guard,
        _dir: tmp,
        data_dir,
        oauth,
        recorded_upstream,
    }
}

fn assert_no_store_no_cors(headers: &HeaderMap) {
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

#[tokio::test]
async fn p0_13_scoped_device_preview_allows_9_routes_and_keeps_desktop_routes_404() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let h = spawn_harness(Some(fence), None, true, None).await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", h.phone_addr);

    // All 9 routes succeed for listed Owner + orchestration:operate with Devices=Control.
    let get_routes = [
        "/api/device/state",
        "/api/device/physical-ios/devices",
        "/api/device/physical-ios/00008130-001a2b3c4d5e6f7a/screenshot",
        "/api/device-hub/vendor/serve-sim/api/screenshot?device=SIM-UUID-1&hostId=local",
        "/api/device-hub/vendor/serve-emu/api/screenshot?device=emulator-5554",
    ];
    for path in get_routes {
        let resp = client
            .get(format!("{base}{path}"))
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("get");
        assert_eq!(resp.status(), StatusCode::OK, "path={path}");
        assert_no_store_no_cors(resp.headers());
    }

    let post_routes = [
        (
            "/api/device/list",
            json!({"inspectOnly": true, "retryHostId": "local"}),
        ),
        (
            "/api/device/action",
            json!({"type": "setOrientation", "deviceId": "SIM-1", "value": "portrait"}),
        ),
        (
            "/api/device/shutdown",
            json!({"deviceId": "SIM-1", "hostId": "local"}),
        ),
        (
            "/api/device/physical-ios/00008130-001a2b3c4d5e6f7a/act",
            json!({"command": {"type": "home"}}),
        ),
    ];
    for (path, body) in post_routes {
        let resp = client
            .post(format!("{base}{path}"))
            .header("x-test-phone", "owner")
            .json(&body)
            .send()
            .await
            .expect("post");
        assert_eq!(resp.status(), StatusCode::OK, "path={path}");
        assert_no_store_no_cors(resp.headers());
    }

    // Desktop-only routes stay strictly 404.
    for (method, path) in [
        ("POST", "/api/device/configure"),
        ("POST", "/api/device/open"),
        ("POST", "/api/device/erase"),
        ("POST", "/api/device/detail"),
        ("GET", "/api/device/events"),
        ("POST", "/api/device/adb/pair"),
        ("POST", "/api/device/physical-ios/agent-token"),
        ("POST", "/api/device/physical-ios/input-ticket"),
        (
            "POST",
            "/api/device/physical-ios/00008130-ABCD/control-mode",
        ),
        ("POST", "/api/device-hub/ticket"),
        ("GET", "/api/device-hub/api/devices"),
    ] {
        let req = match method {
            "GET" => client.get(format!("{base}{path}")),
            _ => client.post(format!("{base}{path}")).json(&json!({})),
        };
        let resp = req
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("desktop route");
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "desktop-only route must stay 404: {method} {path}"
        );
    }
}

#[tokio::test]
async fn p0_13_enforces_scopes_origin_live_access_list_udid_and_query_allowlists() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Control,
        browser: LiveAccessMode::Control,
    });
    let h = spawn_harness(Some(fence.clone()), None, true, None).await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", h.phone_addr);

    // Non-owner / read-only / unlisted browser / temp-web rejected 403.
    for who in ["reader", "no-read", "verified-browser", "temp-web"] {
        let resp = client
            .get(format!("{base}/api/device/state"))
            .header("x-test-phone", who)
            .send()
            .await
            .expect("scope check");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "who={who}");
        assert_no_store_no_cors(resp.headers());
    }

    // Origin header rejected 403 even for Owner.
    let resp = client
        .get(format!("{base}/api/device/state"))
        .header("x-test-phone", "owner")
        .header(ORIGIN, "https://app.example")
        .send()
        .await
        .expect("origin");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_no_store_no_cors(resp.headers());

    // Devices=View: View routes succeed, Control routes return 403 live_access_view_only.
    assert_eq!(
        client
            .get(format!("{base}/api/device/state"))
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("state")
            .status(),
        StatusCode::OK
    );
    for (path, body) in [
        ("/api/device/action", json!({"type": "setOrientation"})),
        ("/api/device/shutdown", json!({"deviceId": "SIM-1"})),
        (
            "/api/device/physical-ios/00008130-ABCD/act",
            json!({"command": {"type": "home"}}),
        ),
    ] {
        let resp = client
            .post(format!("{base}{path}"))
            .header("x-test-phone", "owner")
            .json(&body)
            .send()
            .await
            .expect("control denied");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "path={path}");
        let v: serde_json::Value = resp.json().await.expect("json");
        assert_eq!(v["code"], "live_access_view_only");
    }

    // updateTool forbidden (403) — both string and null.
    for bad_list in [
        json!({"updateTool": "serve-sim"}),
        json!({"updateTool": null}),
    ] {
        let resp = client
            .post(format!("{base}/api/device/list"))
            .header("x-test-phone", "owner")
            .json(&bad_list)
            .send()
            .await
            .expect("updateTool");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let v: serde_json::Value = resp.json().await.expect("json");
        assert_eq!(v["code"], "device_tool_update_forbidden");
    }
    // Unknown field or non-local retryHostId on PhoneDeviceListRequest rejected 400.
    for bad in [
        json!({"unknownField": true}),
        json!({"retryHostId": "remote"}),
    ] {
        let resp = client
            .post(format!("{base}/api/device/list"))
            .header("x-test-phone", "owner")
            .json(&bad)
            .send()
            .await
            .expect("bad list payload");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // Bad UDID & disallowed queries rejected 400.
    for bad in [
        "/api/device/state?machine=peer",
        "/api/device/physical-ios/---/screenshot",
        "/api/device/physical-ios/bad_udid/screenshot",
        "/api/device/physical-ios/00008130-ABCD/screenshot?wsTicket=abc",
        "/api/device-hub/vendor/serve-sim/api/screenshot",
        "/api/device-hub/vendor/serve-sim/api/screenshot?device=sim1&hostId=remote",
        "/api/device-hub/vendor/serve-sim/api/screenshot?device=sim1&wsTicket=tok",
        "/api/device-hub/vendor/serve-emu/api/screenshot?device=..%2Fetc",
    ] {
        let resp = client
            .get(format!("{base}{bad}"))
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("bad query/udid");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "path={bad}");
    }

    // Devices=Off refuses View too.
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Off,
        desktop: LiveAccessMode::Control,
        browser: LiveAccessMode::Control,
    });
    let resp = client
        .get(format!("{base}/api/device/state"))
        .header("x-test-phone", "owner")
        .send()
        .await
        .expect("off");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let v: serde_json::Value = resp.json().await.expect("json");
    assert_eq!(v["code"], "live_access_off");

    // Fail-closed when host.live_access() is None.
    let h_none = spawn_harness(None, None, true, None).await;
    let resp = client
        .get(format!("http://{}/api/device/state", h_none.phone_addr))
        .header("x-test-phone", "owner")
        .send()
        .await
        .expect("none fence");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let v: serde_json::Value = resp.json().await.expect("json");
    assert_eq!(v["code"], "live_access_off");
    assert!(h_none.recorded_upstream.lock().expect("rec").is_empty());
}

#[tokio::test]
async fn p0_13_post_read_ticket_revocation_drops_inflight_response() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let entered = Arc::new(Notify::new());
    let (release_tx, release_rx) = oneshot::channel();
    let release_slot = Arc::new(Mutex::new(Some(release_rx)));
    let h = spawn_harness(
        Some(fence.clone()),
        None,
        true,
        Some((entered.clone(), release_slot)),
    )
    .await;
    let client = reqwest::Client::new();
    let url = format!(
        "http://{}/api/device/physical-ios/00008130-ABCD/screenshot",
        h.phone_addr
    );
    let req_task = tokio::spawn(async move {
        client
            .get(url)
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("screenshot req")
    });
    // Wait deterministically until upstream handler has started.
    entered.notified().await;
    // Lower remoteLiveAccess.devices while request is in flight, then re-raise to prove the
    // generation-bound LiveAccessTicket still refuses with `live_access_revoked`!
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Off,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let _ = release_tx.send(());
    let resp = req_task.await.expect("join");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_no_store_no_cors(resp.headers());
    let body: serde_json::Value = resp.json().await.expect("json");
    assert_eq!(body["code"], "live_access_revoked");
}

#[tokio::test]
async fn p0_13_returns_strict_502_on_truncated_upstream_reads() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let raw_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind raw tcp");
    let raw_port = raw_listener.local_addr().expect("raw addr").port();
    let raw_task = AbortOnDrop(tokio::spawn(async move {
        let mut count = 0usize;
        while let Ok((mut stream, _)) = raw_listener.accept().await {
            count += 1;
            let mut buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await;
            let payload: &[u8] = if count == 1 {
                // Content-Length truncation: promises 100 bytes, sends 5, drops connection.
                b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 100\r\n\r\nshort"
            } else {
                // Chunked truncation: missing final 0-length terminator.
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n10\r\nabc"
            };
            let _ = stream.write_all(payload).await;
            let _ = stream.shutdown().await;
        }
    }));

    let h = spawn_harness(Some(fence), Some(raw_port), false, None).await;
    let client = reqwest::Client::new();

    for path in [
        "/api/device/physical-ios/00008130-ABCD/screenshot",
        "/api/device/state",
    ] {
        let resp = client
            .get(format!("http://{}{path}", h.phone_addr))
            .header("x-test-phone", "owner")
            .send()
            .await
            .expect("truncated req");
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY, "path={path}");
        assert_no_store_no_cors(resp.headers());
        let body: serde_json::Value = resp.json().await.expect("json");
        assert_eq!(body["code"], "upstream_read_truncated");
    }
    drop(raw_task);
}

#[tokio::test]
async fn p1_04_splits_read_only_avatar_and_media_gen_gets_onto_read_scope() {
    let h = spawn_harness(None, None, false, None).await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", h.phone_addr);

    // Read-only phone (`orchestration:read`, NO `orchestration:operate`) CAN access read routes.
    for path in [
        "/api/media-gen/capabilities",
        "/api/media-gen/library",
        "/api/media-gen/file/0000000000000000000000000000000000000000000000000000000000000000",
        "/api/bots/avatars/av_00000000-0000-0000-0000-000000000000.png",
    ] {
        let resp = client
            .get(format!("{base}{path}"))
            .header("x-test-phone", "reader")
            .send()
            .await
            .expect("reader get");
        assert_ne!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "read-only phone must not get 403 on {path}"
        );
    }

    // Phone WITHOUT `orchestration:read` gets 403 on read routes.
    for path in [
        "/api/media-gen/capabilities",
        "/api/media-gen/library",
        "/api/bots/avatars/av_00000000-0000-0000-0000-000000000000.png",
    ] {
        let resp = client
            .get(format!("{base}{path}"))
            .header("x-test-phone", "no-read")
            .send()
            .await
            .expect("no-read get");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "path={path}");
    }

    // TemporaryWeb may read local capabilities, but cannot pivot via ?machine=<peer>.
    let resp = client
        .get(format!("{base}/api/media-gen/capabilities?machine=peer-1"))
        .header("x-test-phone", "temp-web")
        .send()
        .await
        .expect("temp-web peer proxy");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // A theme's picture: read behind the read scope, and nothing else of Settings > Appearance over HTTP.
    let picture = format!("{base}/api/appearance/themes/dusk/background");
    let as_phone = |request: reqwest::RequestBuilder, who: &str| {
        let request = request.header("x-test-phone", who);
        async move { request.send().await.expect("phone request") }
    };
    let read = as_phone(client.get(&picture), "reader").await;
    assert_eq!(read.status(), StatusCode::NOT_FOUND);
    let answer: serde_json::Value = read.json().await.expect("the handler's own answer");
    assert_eq!(answer["error"]["code"], "not_found");
    let read = as_phone(client.get(&picture), "no-read").await;
    assert_eq!(read.status(), StatusCode::FORBIDDEN);
    for who in ["reader", "owner"] {
        for request in [client.put(&picture), client.delete(&picture)] {
            let refused = as_phone(request, who).await;
            assert_eq!(refused.status(), StatusCode::METHOD_NOT_ALLOWED);
        }
        for path in ["import/vscode", "import/open-vsx"] {
            let import = client.post(format!("{base}/api/appearance/themes/{path}"));
            let refused = as_phone(import.json(&json!({})), who).await;
            assert_eq!(refused.status(), StatusCode::NOT_FOUND, "{path}");
        }
        let search = client.get(format!("{base}/api/appearance/themes/open-vsx/search?q=x"));
        assert_eq!(as_phone(search, who).await.status(), StatusCode::NOT_FOUND);
    }

    // Mutating routes STILL require `orchestration:operate` (reader gets 403).
    for (method, path) in [
        ("POST", "/api/bots/avatars"),
        ("POST", "/api/bots/avatars/from-media"),
        ("POST", "/api/media-gen/generate-image"),
        ("POST", "/api/media-gen/edit-image"),
        ("POST", "/api/media-gen/generate-video"),
        ("POST", "/api/media-gen/save-output"),
        ("POST", "/api/media-gen/inputs"),
        ("PATCH", "/api/media-gen/providers/openai"),
        ("DELETE", "/api/media-gen/library/item-1"),
    ] {
        let req = match method {
            "PATCH" => client.patch(format!("{base}{path}")).json(&json!({})),
            "DELETE" => client.delete(format!("{base}{path}")),
            _ => client.post(format!("{base}{path}")).json(&json!({})),
        };
        let resp = req
            .header("x-test-phone", "reader")
            .send()
            .await
            .expect("reader write");
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "mutating route must remain behind orchestration:operate: {method} {path}"
        );
    }
}

#[tokio::test]
async fn p0_21_connectors_oauth_uses_verified_loopback_port_without_cors() {
    // 1. With host_bound_port wired (no env var), POST /api/connectors/oauth/login succeeds (not 412).
    let h = spawn_harness(None, Some(45678), false, None).await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", h.phone_addr);

    let resp = client
        .post(format!("{base}/api/connectors/oauth/login"))
        .header("x-test-phone", "owner")
        .header(ORIGIN, "https://untrusted.example")
        .json(&json!({"server": "gmail"}))
        .send()
        .await
        .expect("oauth login");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_no_store_no_cors(resp.headers());
    let seen = h.oauth.seen_redirects.lock().expect("redirects").clone();
    assert_eq!(
        seen,
        vec![format!(
            "http://127.0.0.1:45678{}",
            goat2_contracts::MCP_OAUTH_CALLBACK_PATH
        )]
    );

    // ?machine=remote is still rejected (403) on phone OAuth login.
    let resp = client
        .post(format!("{base}/api/connectors/oauth/login?machine=peer-1"))
        .header("x-test-phone", "owner")
        .json(&json!({"server": "gmail"}))
        .send()
        .await
        .expect("remote machine rejected");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_no_store_no_cors(resp.headers());

    // 2. Without explicit host_bound_port, live_host_bound_port reads verified host.json lazily.
    let h_disk = spawn_harness(None, None, false, None).await;
    let base_disk = format!("http://{}", h_disk.phone_addr);
    // Before host.json exists -> 412.
    let resp = client
        .post(format!("{base_disk}/api/connectors/oauth/login"))
        .header("x-test-phone", "owner")
        .json(&json!({"server": "gmail"}))
        .send()
        .await
        .expect("412 without host.json");
    assert_eq!(resp.status(), StatusCode::PRECONDITION_FAILED);

    // After verified mode-0600 host.json is written -> 200 with loopback port.
    let host_json_path = h_disk.data_dir.join("host.json");
    std::fs::write(
        &host_json_path,
        serde_json::to_vec(&json!({
            "pid": std::process::id(),
            "port": 46789,
            "token": TEST_UI_TOKEN,
        }))
        .expect("json"),
    )
    .expect("write host.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&host_json_path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod 0600");
    }
    let resp = client
        .post(format!("{base_disk}/api/connectors/oauth/login"))
        .header("x-test-phone", "owner")
        .json(&json!({"server": "gmail"}))
        .send()
        .await
        .expect("200 with verified host.json");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_no_store_no_cors(resp.headers());
    let seen = h_disk
        .oauth
        .seen_redirects
        .lock()
        .expect("redirects")
        .clone();
    assert_eq!(
        seen,
        vec![format!(
            "http://127.0.0.1:46789{}",
            goat2_contracts::MCP_OAUTH_CALLBACK_PATH
        )]
    );
}

// ---- "Remove from thread": one thread's session of one local device, never a power-off (owner 2026-12-23) ----

const FULL_CONTROL: RemoteLiveAccess = RemoteLiveAccess {
    devices: LiveAccessMode::Control,
    desktop: LiveAccessMode::Off,
    browser: LiveAccessMode::Off,
};

async fn post_close(h: &Harness, who: &str, body: String) -> (StatusCode, serde_json::Value) {
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/device/close", h.phone_addr))
        .header("x-test-phone", who)
        .header(CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .expect("close");
    assert_no_store_no_cors(resp.headers());
    let status = resp.status();
    (status, resp.json().await.unwrap_or_default())
}

fn closes_sent(h: &Harness) -> Vec<(String, String, serde_json::Value)> {
    h.recorded_upstream
        .lock()
        .expect("recorded")
        .iter()
        .map(|(method, path, body)| {
            let body = serde_json::from_str(body.as_deref().unwrap_or("null")).expect("json");
            (method.clone(), path.clone(), body)
        })
        .collect()
}

#[tokio::test]
async fn a_phone_removes_a_device_without_powering_it_off() {
    let h = spawn_harness(Some(LiveAccessFence::new(FULL_CONTROL)), None, true, None).await;
    for body in [
        json!({"threadId": "thr_1", "deviceId": "SIM-1"}),
        json!({"threadId": "thr_1", "deviceId": "SIM-1", "hostId": "local", "shutdown": false}),
        json!({"threadId": "thr_1", "deviceId": "adb-R5CT1ABC-Xy12Zq._adb-tls-connect._tcp"}),
    ] {
        let (status, answer) = post_close(&h, "owner", body.to_string()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
    let sent = closes_sent(&h);
    assert_eq!(sent.len(), 3);
    for (method, path, body) in &sent {
        assert_eq!(
            (method.as_str(), path.as_str()),
            ("POST", "/api/device/close")
        );
        // Always spelled out, whatever the phone left away: one thread, one device, this machine, no shutdown.
        assert_eq!(body["threadId"], "thr_1");
        assert_eq!(body["hostId"], "local");
        assert_eq!(body["shutdown"], false);
        assert_eq!(
            body.as_object().map(serde_json::Map::len),
            Some(4),
            "{body}"
        );
    }
    assert_eq!(sent[0].2["deviceId"], "SIM-1");
}

#[tokio::test]
async fn a_phone_close_that_asks_for_a_shutdown_is_refused() {
    let h = spawn_harness(Some(LiveAccessFence::new(FULL_CONTROL)), None, true, None).await;
    for shutdown in [
        json!(true),
        json!(null),
        json!("false"),
        json!(0),
        json!({}),
    ] {
        let body = json!({"threadId": "thr_1", "deviceId": "SIM-1", "shutdown": shutdown});
        let (status, answer) = post_close(&h, "owner", body.to_string()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "shutdown={shutdown}");
        assert_eq!(answer["code"], "device_shutdown_forbidden");
    }
    assert!(
        closes_sent(&h).is_empty(),
        "nothing reached the device service"
    );
}

#[tokio::test]
async fn a_phone_close_names_exactly_one_thread_and_one_local_device() {
    let h = spawn_harness(Some(LiveAccessFence::new(FULL_CONTROL)), None, true, None).await;
    let long = "x".repeat(300);
    let bad = [
        // Without a device the service would close every device of the thread.
        json!({"threadId": "thr_1"}).to_string(),
        json!({"deviceId": "SIM-1"}).to_string(),
        json!({}).to_string(),
        json!({"threadId": "thr_1", "deviceId": null}).to_string(),
        json!({"threadId": null, "deviceId": "SIM-1"}).to_string(),
        json!({"threadId": "", "deviceId": "SIM-1"}).to_string(),
        json!({"threadId": " ", "deviceId": "SIM-1"}).to_string(),
        json!({"threadId": "thr_1", "deviceId": ""}).to_string(),
        json!({"threadId": ["thr_1", "thr_2"], "deviceId": "SIM-1"}).to_string(),
        json!({"threadId": "thr_1", "deviceId": ["SIM-1", "SIM-2"]}).to_string(),
        json!({"threadId": "thr_1\nthr_2", "deviceId": "SIM-1"}).to_string(),
        json!({"threadId": long, "deviceId": "SIM-1"}).to_string(),
        json!({"threadId": "thr_1", "deviceId": "../SIM-1"}).to_string(),
        json!({"threadId": "thr_1", "deviceId": "SIM-1 SIM-2"}).to_string(),
        json!({"threadId": "thr_1", "deviceId": long}).to_string(),
        // Another machine's device, or a host the service would read as "any".
        json!({"threadId": "thr_1", "deviceId": "SIM-1", "hostId": "remote"}).to_string(),
        json!({"threadId": "thr_1", "deviceId": "SIM-1", "hostId": null}).to_string(),
        json!({"threadId": "thr_1", "deviceId": "SIM-1", "force": true}).to_string(),
        // The last of a repeated key must not win over the checked one.
        r#"{"threadId":"thr_1","deviceId":"SIM-1","deviceId":"SIM-2"}"#.to_owned(),
        r#"{"threadId":"thr_1","deviceId":"SIM-1","shutdown":false,"shutdown":true}"#.to_owned(),
        r#"[{"threadId":"thr_1","deviceId":"SIM-1"}]"#.to_owned(),
        r#"["thr_1","SIM-1","local",false]"#.to_owned(),
        "not json".to_owned(),
        String::new(),
    ];
    for body in bad {
        let (status, answer) = post_close(&h, "owner", body.clone()).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "body={body} answer={answer}"
        );
    }
    let resp = reqwest::Client::new()
        .post(format!(
            "http://{}/api/device/close?shutdown=true",
            h.phone_addr
        ))
        .header("x-test-phone", "owner")
        .json(&json!({"threadId": "thr_1", "deviceId": "SIM-1"}))
        .send()
        .await
        .expect("query");
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let oversized = json!({"threadId": "thr_1", "deviceId": "SIM-1", "pad": "x".repeat(20_000)});
    let (status, _) = post_close(&h, "owner", oversized.to_string()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        closes_sent(&h).is_empty(),
        "nothing reached the device service"
    );
}

#[tokio::test]
async fn a_phone_close_needs_an_owner_phone_with_control_of_devices() {
    let body = || json!({"threadId": "thr_1", "deviceId": "SIM-1"}).to_string();
    let h = spawn_harness(Some(LiveAccessFence::new(FULL_CONTROL)), None, true, None).await;
    for who in ["reader", "no-read", "verified-browser", "temp-web"] {
        let (status, _) = post_close(&h, who, body()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "who={who}");
    }
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/device/close", h.phone_addr))
        .header("x-test-phone", "owner")
        .header(ORIGIN, "https://app.example")
        .json(&json!({"threadId": "thr_1", "deviceId": "SIM-1"}))
        .send()
        .await
        .expect("origin");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(closes_sent(&h).is_empty());

    for (devices, code) in [
        (LiveAccessMode::View, "live_access_view_only"),
        (LiveAccessMode::Off, "live_access_off"),
    ] {
        let fence = LiveAccessFence::new(RemoteLiveAccess {
            devices,
            desktop: LiveAccessMode::Control,
            browser: LiveAccessMode::Control,
        });
        let h = spawn_harness(Some(fence), None, true, None).await;
        let (status, answer) = post_close(&h, "owner", body()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer["code"], code);
        assert!(closes_sent(&h).is_empty());
    }
    // A host that shares no live access at all.
    let h = spawn_harness(None, None, true, None).await;
    let (status, _) = post_close(&h, "owner", body()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(closes_sent(&h).is_empty());
}
