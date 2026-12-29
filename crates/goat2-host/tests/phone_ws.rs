//! End-to-end integration tests for Wave B-1 P0-1:
//! Paired mobile `ServiceFrom::Client` delivery over real Pen 3-line proof handshake ->
//! `pen_service::dispatch_delivery` -> `ws::phone::serve_phones` + `phone_router` ->
//! real `tokio_tungstenite` WebSocket on `GET /ws` with `HostFrame::PhoneHello` first frame,
//! phone lifecycle tracking, live revocation, and strict phone frame authorization.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, MachineRef};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::pen_service::{SERVICE, dispatch_delivery};
use goat2_host::phones::{Phones, StoredPhone, default_owner_scopes};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{PeerAccess, accept_delivery, peer_router, serve_peers};
use goat2_host::ws::phone::{PHONE_MIN_PROTOCOL, PHONE_PROTOCOL, PHONE_WS_PATH, PhoneGate};
use goat2_mesh::pen::{DeliveryPin, PenChannel, ServiceKey, listen_deliveries};
#[path = "pen_support/pen_client.rs"]
mod pen_client;
use pen_client::{MESH_ID, PHONE_ID, PHONE_KEY, SELF_NODE_ID, pen_client_stream};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const UNKNOWN_PHONE_ID: &str = "zzzzzzzzzzzzzzzzzzzzzzzzzz";
const OTHER_KEY: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
const ENV_ID: &str = "mac-studio-env-1";
const ENV_LABEL: &str = "Mac Studio";

struct PhoneHarness {
    _dir: tempfile::TempDir,
    data_dir: std::path::PathBuf,
    host: Arc<Host>,
    phones: Arc<Phones>,
    access: Arc<PeerAccess>,
    gate: PhoneGate,
    port: u16,
    key: ServiceKey,
    peer_rx_probe: Arc<std::sync::atomic::AtomicUsize>,
    _tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for PhoneHarness {
    fn drop(&mut self) {
        self.gate.close_all();
        self.access.close_all();
        for task in &self._tasks {
            task.abort();
        }
    }
}

fn seed_phones(dir: &std::path::Path, phones: &[StoredPhone]) {
    std::fs::create_dir_all(dir.join("mesh")).unwrap();
    std::fs::write(
        dir.join("mesh/phones.json"),
        serde_json::to_vec(&json!({ "phones": phones })).unwrap(),
    )
    .unwrap();
}

/// Send one command frame on a phone socket and wait for its command_result.
macro_rules! phone_cmd {
    ($ws:expr, $req:expr, $frame:expr) => {{
        $ws.send(Message::text($frame.to_string())).await.unwrap();
        let req: &str = $req;
        let (res, _) = until(&mut $ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        res
    }};
}

async fn setup_harness() -> PhoneHarness {
    setup_harness_with_script(FakeScript::default()).await
}

async fn setup_harness_with_script(script: FakeScript) -> PhoneHarness {
    setup_harness_with_phones(
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            sign_pub: None,
            name: "Jun iPhone".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
            trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
            scopes: default_owner_scopes(),
            newer_fields: Default::default(),
        }],
        script,
    )
    .await
}

async fn setup_harness_with_phones(
    initial_phones: &[StoredPhone],
    script: FakeScript,
) -> PhoneHarness {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let fake_home = data_dir.join("fake-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    seed_phones(&data_dir, initial_phones);

    let mut opts = HostOptions::new(data_dir.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_scheduler_runner(Arc::new(goat2_host_scheduler::SchedulerDispatch))
        .with_slack_runtime(Arc::new(goat2_host_slack::SlackDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.usage_ledger_config = Some(goat2_host::providers::usage_ledger::UsageLedgerConfig::new(
        &fake_home,
        Some(data_dir.clone()),
    ));
    let (store, _) = LaneAStore::open(&data_dir).unwrap();
    let fake = FakeEngine::new(script);
    let stall = StallRecorder::open(&data_dir).unwrap();
    let host = Arc::new(Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap());
    let machine: MachineRef =
        serde_json::from_value(json!({ "nodeId": ENV_ID, "name": ENV_LABEL })).unwrap();
    host.set_machine(machine);
    host.start(&[]).await.unwrap();

    let phones = Arc::new(Phones::load(&data_dir));
    let access = PeerAccess::new(SELF_NODE_ID);
    access.set_members([SELF_NODE_ID.to_owned()].into_iter().collect());
    let gate = PhoneGate::new();

    let key = ServiceKey::random();
    let (_pin_tx, pin) = watch::channel(DeliveryPin {
        channel: PenChannel::Release,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: MESH_ID.into(),
        self_id: SELF_NODE_ID.into(),
    });
    let mut listener = listen_deliveries(pin).await.unwrap();
    let port = listener.port;

    let (peers_tx, mut peers_rx_raw) = mpsc::channel(16);
    let (peers_fwd_tx, peers_fwd_rx) = mpsc::channel(16);
    let peer_rx_probe = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let probe_clone = peer_rx_probe.clone();
    let peer_probe_task = tokio::spawn(async move {
        while let Some(item) = peers_rx_raw.recv().await {
            probe_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = peers_fwd_tx.send(item).await;
        }
    });
    let peer_server = tokio::spawn(serve_peers(
        peers_fwd_rx,
        peer_router(host.clone(), access.clone(), WsOptions::default()),
    ));

    let temp_web = goat2_host_ws::account_http::shared_temp_web_sessions_for_data_dir(&data_dir);
    let (phone_tx, phone_rx) = mpsc::channel(32);
    let phone_server = tokio::spawn(goat2_host::ws::phone::serve_phones_and_temp_web(
        phone_rx,
        goat2_host::ws::phone::phone_router_with_services(
            host.clone(),
            phones.clone(),
            gate.clone(),
            WsOptions::default(),
            goat2_host::ws::phone::PhoneServices {
                assets: host.assets(),
                uploads: host.uploads(),
                account_data_dir: Some(data_dir.clone()),
                temp_web_sessions: Some(temp_web.clone()),
                ..goat2_host::ws::phone::PhoneServices::default()
            },
        ),
    ));

    let (pairings_tx, _pairings_rx) = mpsc::channel(8);

    let dispatch_access = access.clone();
    let dispatch_phones = phones.clone();
    let dispatch_temp_web = temp_web.clone();
    let dispatch_task = tokio::spawn(async move {
        // Keep _pin_tx alive for the duration of the listener.
        let _keep_pin = _pin_tx;
        while let Some(delivery) = listener.deliveries.recv().await {
            dispatch_delivery(
                delivery,
                &dispatch_access,
                None,
                &dispatch_phones,
                &dispatch_temp_web,
                &pairings_tx,
                &phone_tx,
                &peers_tx,
            );
        }
    });

    PhoneHarness {
        _dir: dir,
        data_dir,
        host,
        phones,
        access,
        gate,
        port,
        key,
        peer_rx_probe,
        _tasks: vec![peer_probe_task, peer_server, phone_server, dispatch_task],
    }
}

async fn dial_phone_ws(
    port: u16,
    key: &ServiceKey,
    phone_id: &str,
    noise_pub: &str,
) -> Result<WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
    let stream = pen_client_stream(port, key, phone_id, noise_pub).await;
    let (ws, _) =
        tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), stream).await?;
    Ok(ws)
}

async fn dial_phone_ws_with_origin(
    port: u16,
    key: &ServiceKey,
    phone_id: &str,
    noise_pub: &str,
    origin: &str,
) -> Result<WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let stream = pen_client_stream(port, key, phone_id, noise_pub).await;
    let mut req = format!("ws://pen{PHONE_WS_PATH}")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        tokio_tungstenite::tungstenite::http::header::ORIGIN,
        origin.parse().unwrap(),
    );
    let (ws, _) = tokio_tungstenite::client_async(req, stream).await?;
    Ok(ws)
}

async fn next_json(ws: &mut WebSocketStream<TcpStream>) -> Option<Value> {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("frame within 10s")?;
        match msg {
            Ok(Message::Text(text)) => {
                let frame: Value = serde_json::from_str(&text).unwrap();
                if frame["type"] == "ping" {
                    let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
                    let _ = ws.send(Message::text(pong)).await;
                    continue;
                }
                return Some(frame);
            }
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
}

async fn until(
    ws: &mut WebSocketStream<TcpStream>,
    pred: impl Fn(&Value) -> bool,
) -> (Value, Vec<Value>) {
    let mut seen = Vec::new();
    loop {
        let frame = next_json(ws)
            .await
            .expect("stream closed before expected frame");
        if pred(&frame) {
            return (frame, seen);
        }
        seen.push(frame);
    }
}

#[tokio::test]
async fn paired_phone_end_to_end_hello_cards_start_thread_subscribe_and_presence() {
    let h = setup_harness().await;

    // Before connecting: connected == false, last_seen_at == None.
    let before = h.phones.rows();
    assert_eq!(before.len(), 1);
    assert!(!before[0].connected);
    assert!(before[0].last_seen_at.is_none());

    // 1. Connect over real Pen 3-line proof handshake -> GET /ws.
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .expect("listed phone upgrades on /ws");

    // 2. Very first frame MUST be HostFrame::PhoneHello with exact wire fields.
    let first = next_json(&mut ws).await.expect("phone_hello first frame");
    assert_eq!(first["type"], "phone_hello", "{first}");
    assert_eq!(first["environmentId"], ENV_ID);
    assert_eq!(first["label"], ENV_LABEL);
    assert_eq!(first["phoneId"], PHONE_ID);
    assert_eq!(first["hello"]["protocolVersion"], PHONE_PROTOCOL);
    assert_eq!(first["hello"]["minProtocolVersion"], PHONE_MIN_PROTOCOL);
    // push/1 is served by default (GOAT2_PUSH opts out; lane goat2_perf_host_push)
    let mut caps = json!([
        "secret_requests",
        "computer_use_stop",
        "host_memory",
        // Memory and Dreaming settings a paired phone may change (#5921).
        "host_memory_settings",
        // Model picker stars a paired phone may save (#6330).
        "model_favorites",
        "usage_ledger",
        "bot_chat_tabs",
        // Replies that quote a message (#7404).
        "quoted_reply/1",
        // An owner phone's model change of a Pool-mapped Hub bot, relayed by this host.
        "hub_bot_model",
        "effective_cwd/1",
        "http_tunnel",
        "attachments"
    ]);
    // Live view follows GOAT2_MOBILE_LIVE_VIEW (unset: full browser + desktop view and control,
    // owner mandate 2026-12-16).
    caps.as_array_mut().unwrap().extend(
        goat2_host::ws::phone::mobile_live_view_mode()
            .capabilities()
            .iter()
            .map(|cap| json!(cap)),
    );
    caps.as_array_mut().unwrap().extend([
        // Moving a thread to a project, as on the mesh (#7376).
        json!(goat2_host::ws::peer::MESH_CAP_UI_SET_PROJECT),
        json!(goat2_contracts::LAUNCH_PAGES_CAPABILITY),
        json!(goat2_contracts::CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY),
        json!(goat2_contracts::DESCENDANT_PAGES_CAPABILITY),
        json!(goat2_contracts::FLEET_THREAD_PAGES_CAPABILITY),
        json!(goat2_contracts::ARCHIVED_PAGES_CAPABILITY),
        json!(goat2_contracts::ZERO_IDLE_BOOTSTRAP_CAPABILITY),
    ]);
    if goat2_host::ws::push_from_env(std::env::var("GOAT2_PUSH").ok().as_deref()) {
        caps.as_array_mut().unwrap().push(json!("push/1"));
    }
    // Slack always runs natively (Node Exit EH-2): a retired GOAT2_SLACK_NATIVE only makes its transport answer with
    // the migration message, so every host serves slack_channel.
    caps.as_array_mut().unwrap().push(json!("slack_channel"));
    // This host enforces its remote live access on the phone (owner 2026-12-09 opt-out).
    caps.as_array_mut()
        .unwrap()
        .push(json!(goat2_contracts::LIVE_ACCESS_CAPABILITY));
    // Thread boards: board_ws/1 frames, board_ws/2 channel updates (Board v2, #6240), and the
    // person's resolve of a Needs-you item (board_resolve/1, #6280).
    caps.as_array_mut().unwrap().extend([
        json!(goat2_contracts::BOARD_WS_CAPABILITY),
        json!(goat2_contracts::BOARD_WS_V2_CAPABILITY),
        json!(goat2_contracts::BOARD_RESOLVE_CAPABILITY),
    ]);
    // Per-frame zstd on JSON frames and its pinned dictionary follow GOAT2_CLIENT_WS_ZSTD (served unless 0/false/off, P14-3).
    if goat2_host::ws::client_ws_zstd_from_env(
        std::env::var("GOAT2_CLIENT_WS_ZSTD").ok().as_deref(),
    ) {
        caps.as_array_mut().unwrap().extend([
            json!(goat2_contracts::CLIENT_WS_ZSTD_CAP),
            json!(goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP),
        ]);
    }
    assert_eq!(first["hello"]["capabilities"], caps);
    assert_eq!(first["hello"]["hostVersion"], goat2_host::server::version());

    // Round-trip through HostFrame serde and verify canonical JSON wire rules.
    let typed_hello: HostFrame =
        serde_json::from_value(first.clone()).expect("decodes as HostFrame::PhoneHello");
    assert!(matches!(typed_hello, HostFrame::PhoneHello { .. }));
    assert_eq!(serde_json::to_value(&typed_hello).unwrap(), first);

    // Verify Phones::rows() shows connected == true and last_seen_at populated.
    let live = h.phones.rows();
    assert!(live[0].connected, "phone must be marked connected");
    assert!(
        live[0].last_seen_at.is_some(),
        "last_seen_at must be set on connect"
    );

    // 3. SubscribeCards -> receive CardsCaughtUp.
    ws.send(Message::text(
        json!({"type": "subscribe_cards", "subId": "cards-1"}).to_string(),
    ))
    .await
    .unwrap();
    let (caught_up, _) = until(&mut ws, |f| {
        f["type"] == "cards_caught_up" && f["subId"] == "cards-1"
    })
    .await;
    assert_eq!(caught_up["subId"], "cards-1");

    // 4. StartThread -> receive CommandResult { ok: true } with threadId.
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-1",
            "clientRequestId": "cid-start-1",
            "kind": "user",
            "title": "Mobile hello thread",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": "/tmp",
            "text": "hello from phone"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (start_res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-1"
    })
    .await;
    assert_eq!(start_res["ok"], true, "{start_res}");
    let thread_id = start_res["value"]["threadId"]
        .as_str()
        .expect("threadId")
        .to_owned();

    // 5. SubscribeThread -> receive ThreadCaughtUp and thread_event(s).
    ws.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "thread-1",
            "threadId": thread_id
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (_, thread_frames) = until(&mut ws, |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "thread-1"
    })
    .await;
    assert!(
        thread_frames
            .iter()
            .any(|f| f["type"] == "thread_event" && f["subId"] == "thread-1"),
        "expected thread_event before thread_caught_up, got: {thread_frames:?}"
    );

    // 6. Disconnect -> Phones::rows() transitions to connected: false (with last_seen_at kept).
    let _ = ws.close(None).await;
    drop(ws);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let rows = h.phones.rows();
        if !rows[0].connected {
            assert!(rows[0].last_seen_at.is_some());
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "phone stayed connected after disconnect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Confirm nothing ever entered peer_router.
    assert_eq!(
        h.peer_rx_probe.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "ServiceFrom::Client must never reach peer_router"
    );
}

#[tokio::test]
async fn unlisted_client_is_rejected_before_upgrade_and_never_enters_peer_router() {
    let h = setup_harness().await;

    // Unknown phone id -> rejected before WS upgrade.
    assert!(
        dial_phone_ws(h.port, &h.key, UNKNOWN_PHONE_ID, PHONE_KEY)
            .await
            .is_err(),
        "unknown phone id must be refused"
    );

    // Known phone id with mismatched noisePub -> rejected before WS upgrade.
    assert!(
        dial_phone_ws(h.port, &h.key, PHONE_ID, OTHER_KEY)
            .await
            .is_err(),
        "mismatched noisePub must be refused"
    );

    assert_eq!(
        h.peer_rx_probe.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "unlisted client must never reach peer_router"
    );
}

#[tokio::test]
async fn revoking_a_connected_phone_immediately_closes_its_websocket() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    let hello = next_json(&mut ws).await.unwrap();
    assert_eq!(hello["type"], "phone_hello");
    let cua_state = next_json(&mut ws).await.unwrap();
    assert_eq!(cua_state["type"], "computer_use_state");
    assert!(h.phones.rows()[0].connected);

    // Revoke the phone live.
    h.phones.remove(&[PHONE_ID.into()]).await.unwrap();
    assert!(h.phones.rows().is_empty());

    // The active WebSocket stream must terminate promptly.
    let closed = tokio::time::timeout(Duration::from_secs(5), next_json(&mut ws))
        .await
        .expect("revoked phone stream closed in time");
    assert!(closed.is_none(), "expected stream close, got {closed:?}");

    // Reconnecting after revoke must fail.
    assert!(
        dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
            .await
            .is_err(),
        "revoked phone must not reconnect"
    );
}

#[tokio::test]
async fn closing_pen_session_gate_immediately_closes_active_phone_streams() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    let hello = next_json(&mut ws).await.unwrap();
    assert_eq!(hello["type"], "phone_hello");
    let cua_state = next_json(&mut ws).await.unwrap();
    assert_eq!(cua_state["type"], "computer_use_state");

    h.gate.close_all();

    let closed = tokio::time::timeout(Duration::from_secs(5), next_json(&mut ws))
        .await
        .expect("phone stream closed when session ended");
    assert!(closed.is_none(), "expected stream close, got {closed:?}");
}

/// A paired phone reaches the token-free `slack_channel` ops (the Slack runtime answers them: with
/// no connection that is an error of its own, never the phone policy's), while `configure`
/// (write-only Slack tokens) and `disconnect` answer `not_authorized` and never run.
#[tokio::test]
async fn phone_slack_channel_reaches_safe_ops_and_refuses_configure_and_disconnect() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    let hello = next_json(&mut ws).await.unwrap();
    assert_eq!(hello["type"], "phone_hello");
    let caps = hello["hello"]["capabilities"].as_array().unwrap();
    assert!(
        caps.iter().any(|c| c == "slack_channel"),
        "the phone hello advertises Slack, which every host serves natively: {hello}"
    );
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );
    let send = |req: &str, request: Value| {
        Message::text(
            json!({
                "type": "slack_channel",
                "reqId": req,
                "clientRequestId": format!("cid-{req}"),
                "request": request,
            })
            .to_string(),
        )
    };
    let allowed = [
        ("get", json!({ "op": "get_settings" })),
        ("list", json!({ "op": "list_channels" })),
        (
            "ping",
            json!({ "op": "test_ping", "connectionId": "slack-default" }),
        ),
        (
            "code",
            json!({ "op": "issue_link_code", "connectionId": "slack-default" }),
        ),
    ];
    for (req, request) in allowed {
        ws.send(send(req, request)).await.unwrap();
        let res = next_json(&mut ws).await.unwrap();
        assert_eq!(res["type"], "command_result", "{res}");
        assert_eq!(res["reqId"], req);
        assert_ne!(res["error"]["reason"], "not_authorized", "{res}");
        assert_ne!(res["error"]["code"], "permission_denied", "{res}");
    }
    let denied = [
        (
            "configure",
            json!({
                "op": "configure",
                "enabled": true,
                "authMode": "linked",
                "unlinkedRuntimeModeCeiling": "approval-required",
                "channelScope": "all",
                "credentials": {
                    "appToken": concat!("xap", "p-1-A0TEST-1234567890-abcdef"),
                    "botToken": concat!("xox", "b-1234567890-1234567890123-Secret"),
                },
            }),
        ),
        (
            "disconnect",
            json!({ "op": "disconnect", "connectionId": "slack-default" }),
        ),
    ];
    for (req, request) in denied {
        ws.send(send(req, request)).await.unwrap();
        let res = next_json(&mut ws).await.unwrap();
        assert_eq!(res["type"], "command_result", "{res}");
        assert_eq!(res["reqId"], req);
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["code"], "permission_denied", "{res}");
        assert_eq!(res["error"]["reason"], "not_authorized", "{res}");
    }
}

#[tokio::test]
async fn phone_storage_capability_is_hidden_and_command_denied() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"storage"}).to_string(),
    ))
    .await
    .unwrap();
    let (status, _) = until(&mut ws, |f| f["type"] == "host_status").await;
    assert_ne!(status["storageMeasure"], true, "{status}");
    assert_ne!(status["storageCompact"], true, "{status}");
    ws.send(Message::text(
        json!({"type":"measure_storage","reqId":"storage","clientRequestId":"storage"}).to_string(),
    ))
    .await
    .unwrap();
    let (denied, _) = until(&mut ws, |f| f["reqId"] == "storage").await;
    assert_eq!(denied["type"], "error", "{denied}");
    assert_eq!(denied["code"], "not_authorized", "{denied}");
    ws.send(Message::text(
        json!({"type":"compact_storage","reqId":"compact","clientRequestId":"compact"}).to_string(),
    ))
    .await
    .unwrap();
    let (denied, _) = until(&mut ws, |f| f["reqId"] == "compact").await;
    assert_eq!(denied["type"], "error", "{denied}");
    assert_eq!(denied["code"], "not_authorized", "{denied}");
    h.host.shutdown().await;
}

/// A phone follows this machine's look (devlog 2026-12-11 prompt themes, D8): with the scope it
/// reads threads with it reads the appearance, but Settings > Appearance (palette, theme list,
/// mode) stays with the desktop windows: it never sees appearanceSync and cannot change them.
#[tokio::test]
async fn phone_reads_the_appearance_but_cannot_change_desktop_settings() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"appearance"}).to_string(),
    ))
    .await
    .unwrap();
    let (status, _) = until(&mut ws, |f| f["type"] == "host_status").await;
    assert_ne!(status["appearanceSync"], true, "{status}");
    ws.send(Message::text(
        json!({"type":"read_appearance","reqId":"read","clientRequestId":"read"}).to_string(),
    ))
    .await
    .unwrap();
    let (read, _) = until(&mut ws, |f| f["reqId"] == "read").await;
    assert_eq!(read["type"], "command_result", "{read}");
    assert_eq!(read["ok"], true, "{read}");
    for (req, frame) in [
        (
            "mode",
            json!({"type":"update_appearance","reqId":"mode","clientRequestId":"mode","themeMode":"dark"}),
        ),
        (
            "palette",
            json!({"type":"update_appearance","reqId":"palette","clientRequestId":"palette","themeId":"grove"}),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let (denied, _) = until(&mut ws, |f| f["reqId"] == req).await;
        assert_eq!(denied["type"], "error", "{denied}");
        assert_eq!(denied["code"], "not_authorized", "{denied}");
    }
    assert!(!h.data_dir.join("settings").join("client.json").exists());
    h.host.shutdown().await;
}

#[tokio::test]
async fn denied_local_only_frames_return_not_authorized_without_executing() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    // 1. CreatePhoneInvite (command) -> command_result error with reason "not_authorized".
    ws.send(Message::text(
        json!({
            "type": "create_phone_invite",
            "reqId": "req-invite",
            "clientRequestId": "cid-invite"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let res = next_json(&mut ws).await.unwrap();
    assert_eq!(res["type"], "command_result", "{res}");
    assert_eq!(res["reqId"], "req-invite");
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "permission_denied");
    assert_eq!(res["error"]["reason"], "not_authorized");

    // 2. DeleteBot (destructive local-UI-only command) -> command_result error "not_authorized".
    ws.send(Message::text(
        json!({
            "type": "delete_bot",
            "reqId": "req-delete-bot",
            "clientRequestId": "cid-delete-bot",
            "botId": "bot-1"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let res = next_json(&mut ws).await.unwrap();
    assert_eq!(res["type"], "command_result", "{res}");
    assert_eq!(res["reqId"], "req-delete-bot");
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "permission_denied");
    assert_eq!(res["error"]["reason"], "not_authorized");

    // 2a. Soft-delete recovery commands are allowed on owner-paired devices under
    //     AuthStandardClientScopes (AuthOrchestrationReadScope / AuthOrchestrationOperateScope,
    //     matching GOAT 1 RpcAuthorization.ts:69,95). Revoked/unpaired phones stay denied.
    ws.send(Message::text(
        json!({
            "type": "list_delete_receipts",
            "reqId": "req-list-del",
            "clientRequestId": "cid-list-del"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let res = next_json(&mut ws).await.unwrap();
    assert_eq!(res["type"], "command_result", "{res}");
    assert_eq!(res["reqId"], "req-list-del");
    assert_eq!(res["ok"], true, "{res}");
    assert!(res["value"]["deleteReceipts"].is_array(), "{res}");

    // 2b. A save with an unknown thread must not create a file.
    let workspace_root = h.data_dir.join("ws-deny-test");
    std::fs::create_dir_all(&workspace_root).unwrap();
    let target_file = workspace_root.join("should-not-exist.txt");
    ws.send(Message::text(
        json!({
            "type": "workspace_write_file",
            "reqId": "req-write",
            "clientRequestId": "cid-write",
            "cwd": workspace_root.to_str().unwrap(),
            "threadId": "missing-thread",
            "relativePath": "should-not-exist.txt",
            "contents": "forbidden"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let res = next_json(&mut ws).await.unwrap();
    assert_eq!(res["type"], "command_result", "{res}");
    assert_eq!(res["reqId"], "req-write");
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "not_found");
    assert_eq!(res["error"]["reason"], "thread_not_found");
    assert!(
        !target_file.exists(),
        "WorkspaceWriteFile outside known workspaces must not create files"
    );

    // 3. desktop_screen_attach (raw pre-decode frame) -> HostFrame::Error with code "not_authorized".
    ws.send(Message::text(
        json!({
            "type": "desktop_screen_attach",
            "reqId": "req-attach",
            "version": 2,
            "epoch": "e1",
            "relayCredential": "fake-secret"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let res = next_json(&mut ws).await.unwrap();
    assert_eq!(res["type"], "error", "{res}");
    assert_eq!(res["reqId"], "req-attach");
    assert_eq!(res["code"], "not_authorized");

    // 4. SubscribePhones (subscription) -> HostFrame::Error with subId & code "not_authorized".
    ws.send(Message::text(
        json!({
            "type": "subscribe_phones",
            "subId": "sub-phones"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let res = next_json(&mut ws).await.unwrap();
    assert_eq!(res["type"], "error", "{res}");
    assert_eq!(res["subId"], "sub-phones");
    assert_eq!(res["code"], "not_authorized");
}

#[tokio::test]
async fn peer_accept_delivery_remains_strictly_member_only() {
    let key = ServiceKey::random();
    let (_pin_tx, pin) = watch::channel(DeliveryPin {
        channel: PenChannel::Release,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: MESH_ID.into(),
        self_id: SELF_NODE_ID.into(),
    });
    let mut listener = listen_deliveries(pin).await.unwrap();
    let access = PeerAccess::new(SELF_NODE_ID);
    // Even if the phone_id were mistakenly put into members, ServiceFrom::Client has caller() == None.
    access.set_members(
        [SELF_NODE_ID.to_owned(), PHONE_ID.to_owned()]
            .into_iter()
            .collect(),
    );

    let _client_stream = pen_client_stream(listener.port, &key, PHONE_ID, PHONE_KEY).await;
    let delivery = listener.deliveries.recv().await.unwrap();
    assert!(
        accept_delivery(&access, delivery).is_none(),
        "ws::peer::accept_delivery must NEVER admit ServiceFrom::Client"
    );
}

#[tokio::test]
async fn local_ui_ws_never_sends_phone_hello() {
    let h = setup_harness().await;
    let ui_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = ui_listener.local_addr().unwrap();
    let router = goat2_host::ws::router(h.host.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(ui_listener, router).await;
    });

    let (mut ui_ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    ui_ws
        .send(Message::text(
            json!({"type": "subscribe_cards", "subId": "ui-cards"}).to_string(),
        ))
        .await
        .unwrap();

    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ui_ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            assert_ne!(
                frame["type"], "phone_hello",
                "local UI /ws must NEVER emit phone_hello"
            );
            if frame["type"] == "cards_caught_up" {
                break;
            }
        }
    }
    server.abort();
}

#[tokio::test]
async fn phone_ws_rejects_any_browser_origin_header_with_403_forbidden() {
    let h = setup_harness().await;

    for origin in ["https://evil.example", "http://localhost:5733", "null"] {
        let err = dial_phone_ws_with_origin(h.port, &h.key, PHONE_ID, PHONE_KEY, origin)
            .await
            .expect_err("browser Origin header must be rejected before WebSocket upgrade");
        match err {
            tokio_tungstenite::tungstenite::Error::Http(resp) => {
                assert_eq!(
                    resp.status().as_u16(),
                    403,
                    "expected HTTP 403 Forbidden for Origin={origin}, got {}",
                    resp.status()
                );
            }
            other => panic!("expected HTTP 403 response for Origin={origin}, got {other:?}"),
        }
        let rows = h.phones.rows();
        assert_eq!(rows.len(), 1);
        assert!(
            !rows[0].connected,
            "refused Origin={origin} attempt must leave phone disconnected"
        );
        assert!(
            rows[0].last_seen_at.is_none(),
            "refused Origin={origin} attempt must never record last_seen_at"
        );
    }

    // Native mobile client with NO Origin header upgrades normally and receives PhoneHello.
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .expect("native phone without Origin upgrades cleanly");
    let hello = next_json(&mut ws).await.expect("phone_hello");
    assert_eq!(hello["type"], "phone_hello");
    assert!(h.phones.rows()[0].connected);
}

#[tokio::test]
async fn paired_phone_succeeds_on_machine_memory_usage_and_compact_fleet_summary_delta_frames() {
    let h = setup_harness_with_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;

    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .expect("paired phone without Origin upgrades");
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");

    // 1. OpenMachine (local machine ref) -> ok: true.
    ws.send(Message::text(
        json!({
            "type": "open_machine",
            "reqId": "req-om",
            "clientRequestId": "cid-om",
            "machine": { "nodeId": ENV_ID, "name": ENV_LABEL }
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-om"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // The saved machine switch is restricted to the local UI, even for paired phones.
    ws.send(Message::text(
        json!({
            "type": "set_machine_enabled", "reqId": "req-enable-denied",
            "clientRequestId": "cid-enable-denied",
            "machine": { "nodeId": ENV_ID, "name": ENV_LABEL }, "enabled": false
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (denied, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-enable-denied"
    })
    .await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    assert_eq!(denied["error"]["reason"], "not_authorized", "{denied}");

    ws.send(Message::text(
        json!({
            "type": "retry_machine", "reqId": "req-retry-denied",
            "clientRequestId": "cid-retry-denied",
            "machine": { "nodeId": ENV_ID, "name": ENV_LABEL }
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (denied, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-retry-denied"
    })
    .await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(denied["error"]["reason"], "not_authorized", "{denied}");

    // 2. SetMachineInterest (local machine ref) -> ok: true.
    ws.send(Message::text(
        json!({
            "type": "set_machine_interest",
            "reqId": "req-smi",
            "clientRequestId": "cid-smi",
            "machine": { "nodeId": ENV_ID, "name": ENV_LABEL },
            "level": "visible"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-smi"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // 3. SubscribeMemory -> memory_status.
    ws.send(Message::text(
        json!({"type": "subscribe_memory", "subId": "sub-mem"}).to_string(),
    ))
    .await
    .unwrap();
    let (mem_status, _) = until(&mut ws, |f| {
        f["type"] == "memory_status" && f["subId"] == "sub-mem"
    })
    .await;
    assert_eq!(mem_status["status"]["enabled"], true, "{mem_status}");

    // 4. MemoryWriteFile -> ok: true.
    ws.send(Message::text(
        json!({
            "type": "memory_write_file",
            "reqId": "req-mw",
            "clientRequestId": "cid-mw",
            "path": "MEMORY.md",
            "content": "# Memory\n\n- Phone memory write entry.\n"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-mw"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // 5. MemoryListFiles -> ok: true, contains MEMORY.md.
    ws.send(Message::text(
        json!({
            "type": "memory_list_files",
            "reqId": "req-ml",
            "clientRequestId": "cid-ml"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-ml"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert!(
        res["value"]["memoryFiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "MEMORY.md"),
        "{res}"
    );

    // 6. MemoryReadFile -> ok: true, returns content.
    ws.send(Message::text(
        json!({
            "type": "memory_read_file",
            "reqId": "req-mr",
            "clientRequestId": "cid-mr",
            "path": "MEMORY.md"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-mr"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert!(
        res["value"]["memoryFile"]["content"]
            .as_str()
            .unwrap()
            .contains("Phone memory write entry"),
        "{res}"
    );

    // 7. MemorySearch -> ok: true, finds entry.
    ws.send(Message::text(
        json!({
            "type": "memory_search",
            "reqId": "req-ms",
            "clientRequestId": "cid-ms",
            "query": "Phone memory write"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-ms"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert!(
        !res["value"]["memorySearch"]["hits"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{res}"
    );

    // 8. MemoryForget -> ok: true.
    ws.send(Message::text(
        json!({
            "type": "memory_forget",
            "reqId": "req-mf",
            "clientRequestId": "cid-mf",
            "sentence": "Phone memory write entry"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-mf"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // 9. SubscribeUsage -> usage frame.
    ws.send(Message::text(
        json!({"type": "subscribe_usage", "subId": "sub-usage"}).to_string(),
    ))
    .await
    .unwrap();
    let (usage_frame, _) = until(&mut ws, |f| {
        f["type"] == "usage" && f["subId"] == "sub-usage"
    })
    .await;
    assert!(usage_frame["snapshot"].is_object(), "{usage_frame}");

    // 10. QueryUsage -> command_result with usageLedger.
    ws.send(Message::text(
        json!({"type": "query_usage", "reqId": "req-qu", "refresh": true}).to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-qu"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert!(res["value"]["usageLedger"].is_object(), "{res}");

    // 11. SubscribeFleetSummary -> fleet_summary (seq == 1), then start a running thread -> fleet_delta!
    ws.send(Message::text(
        json!({"type": "subscribe_fleet_summary", "subId": "sub-fs"}).to_string(),
    ))
    .await
    .unwrap();
    let (summary, _) = until(&mut ws, |f| {
        f["type"] == "fleet_summary" && f["subId"] == "sub-fs"
    })
    .await;
    assert_eq!(summary["seq"], 1, "{summary}");
    assert_eq!(
        summary["machines"][0]["machine"]["nodeId"], ENV_ID,
        "{summary}"
    );
    let typed_summary: HostFrame =
        serde_json::from_value(summary.clone()).expect("decodes as HostFrame::FleetSummary");
    assert!(matches!(
        typed_summary,
        HostFrame::FleetSummary { seq: 1, .. }
    ));

    // Trigger a live running count change by starting a thread that stays running.
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-st-delta",
            "clientRequestId": "cid-st-delta",
            "kind": "user",
            "title": "Fleet delta trigger",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": "/tmp",
            "text": "keep running"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (delta, _) = until(&mut ws, |f| {
        f["type"] == "fleet_delta"
            && f["subId"] == "sub-fs"
            && f["updated"]
                .as_array()
                .is_some_and(|u| u.iter().any(|m| m["running"] == 1))
    })
    .await;
    assert!(delta["seq"].as_u64().unwrap() >= 2, "{delta}");
    assert_eq!(delta["updated"].as_array().unwrap().len(), 1, "{delta}");
    assert_eq!(delta["updated"][0]["machine"]["nodeId"], ENV_ID, "{delta}");
    assert_eq!(delta["updated"][0]["running"], 1, "{delta}");
    let typed_delta: HostFrame =
        serde_json::from_value(delta).expect("decodes as HostFrame::FleetDelta");
    assert!(matches!(typed_delta, HostFrame::FleetDelta { .. }));
}

#[tokio::test]
async fn admin_memory_and_machine_trust_frames_stay_denied_and_revoked_phone_fails_closed() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    let denied_commands = [
        json!({"type": "memory_sync_now", "reqId": "req-msync", "clientRequestId": "cid-msync"}),
        json!({"type": "memory_compact", "reqId": "req-mc", "clientRequestId": "cid-mc"}),
        json!({"type": "memory_rebuild_index", "reqId": "req-mri", "clientRequestId": "cid-mri"}),
        json!({"type": "forget_machine", "reqId": "req-fm", "clientRequestId": "cid-fm", "nodeId": ENV_ID}),
        json!({
            "type": "trust_machine",
            "reqId": "req-tm",
            "clientRequestId": "cid-tm",
            "penNodeId": SELF_NODE_ID,
            "deviceId": ENV_ID
        }),
    ];
    for cmd in denied_commands {
        let req_id = cmd["reqId"].as_str().unwrap().to_owned();
        ws.send(Message::text(cmd.to_string())).await.unwrap();
        let res = next_json(&mut ws).await.unwrap();
        assert_eq!(res["type"], "command_result", "{res}");
        assert_eq!(res["reqId"], req_id);
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["code"], "permission_denied");
        assert_eq!(res["error"]["reason"], "not_authorized");
    }

    // Revoke phone -> active stream terminates and future dials fail closed.
    h.phones.remove(&[PHONE_ID.into()]).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(5), next_json(&mut ws))
        .await
        .expect("revoked phone closes promptly");
    assert!(closed.is_none());
    assert!(
        dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
            .await
            .is_err(),
        "revoked phone cannot reconnect to access any frames"
    );
}

#[tokio::test]
async fn paired_owner_phone_manages_scheduled_tasks_but_never_gate_scripts_or_webhooks() {
    let h = setup_harness().await;

    // Seed one routine directly through the host's scheduled task service (as desktop would).
    let seeded = h
        .host
        .scheduled_tasks()
        .create_task(goat2_host::scheduled_tasks::CreateTaskRequest {
            project_id: "default".into(),
            title: "Morning digest".into(),
            prompt: "Summarize overnight checks".into(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: goat2_host::scheduled_tasks::StoredSchedule::Interval { every_ms: 600_000 },
            notification_policy: goat2_host::scheduled_tasks::StoredNotificationPolicy::AllRuns,
            webhook_secret: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: Some(
                serde_json::from_value(json!({ "instanceId": "codex", "model": "m" })).unwrap(),
            ),
            creator_runtime_mode: Some(serde_json::from_value(json!("full-access")).unwrap()),
            creator_cwd: Some("/tmp".into()),
            ..Default::default()
        })
        .expect("seed scheduled task");
    let task_id = seeded.scheduled_task_id.clone();

    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");

    // 1. ListScheduledTasks is allowed on the phone socket.
    ws.send(Message::text(
        json!({
            "type": "list_scheduled_tasks",
            "reqId": "req-sched-list",
            "clientRequestId": "cid-sched-list"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-list"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let tasks = res["value"]["scheduledTasks"]
        .as_array()
        .expect("scheduledTasks array");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["scheduledTaskId"], task_id);
    assert_eq!(tasks[0]["enabled"], true);

    // 2. Enabled-only UpdateScheduledTask is allowed (pause then resume).
    ws.send(Message::text(
        json!({
            "type": "update_scheduled_task",
            "reqId": "req-sched-pause",
            "clientRequestId": "cid-sched-pause",
            "scheduledTaskId": task_id,
            "enabled": false
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-pause"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["value"]["scheduledTask"]["enabled"], false);

    // 3. An owner phone with orchestration:operate and settings:write edits a routine (W2-B09).
    let res = phone_cmd!(
        ws,
        "req-sched-edit-title",
        json!({
            "type": "update_scheduled_task",
            "reqId": "req-sched-edit-title",
            "clientRequestId": "cid-sched-edit-title",
            "scheduledTaskId": task_id,
            "enabled": true,
            "title": "Edited from phone"
        })
    );
    assert_eq!(res["ok"], true, "{res}");
    let current = h
        .host
        .scheduled_tasks()
        .get_task(&task_id)
        .unwrap()
        .expect("task still exists");
    assert_eq!(current.title, "Edited from phone");
    assert!(current.enabled);

    // 4. Unbinding (present-nullable boundThreadId: null) moves where runs and gates execute: local-UI only.
    let res = phone_cmd!(
        ws,
        "req-sched-unbind",
        json!({
            "type": "update_scheduled_task",
            "reqId": "req-sched-unbind",
            "clientRequestId": "cid-sched-unbind",
            "scheduledTaskId": task_id,
            "boundThreadId": null
        })
    );
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["code"], "permission_denied");

    // 4b. A gate script is a shell command this machine runs: setting or clearing it stays local-UI only.
    for (req, gate) in [
        ("req-sched-gate-set", json!("echo hi")),
        ("req-sched-gate-clear", serde_json::Value::Null),
    ] {
        let res = phone_cmd!(
            ws,
            req,
            json!({
                "type": "update_scheduled_task",
                "reqId": req,
                "clientRequestId": format!("cid-{req}"),
                "scheduledTaskId": task_id,
                "gateScript": gate
            })
        );
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["code"], "permission_denied");
        assert_eq!(res["error"]["reason"], "not_authorized");
    }
    let res = phone_cmd!(
        ws,
        "req-sched-create-gate",
        json!({
            "type": "create_scheduled_task",
            "reqId": "req-sched-create-gate",
            "clientRequestId": "cid-sched-create-gate",
            "prompt": "Gate from phone",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "gateTimeoutMs": 1000
        })
    );
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["code"], "permission_denied");
    assert!(
        h.host
            .scheduled_tasks()
            .get_task(&task_id)
            .unwrap()
            .unwrap()
            .gate_script
            .is_none()
    );

    // 5. Create is allowed; a webhook schedule (and with it any signature, secret or secretRef) is
    //    refused at the phone boundary (webhook routines ship on the desktop, #6383), so a phone
    //    cannot name a host secret or set up a webhook trigger.
    let res = phone_cmd!(
        ws,
        "req-sched-create",
        json!({
            "type": "create_scheduled_task",
            "reqId": "req-sched-create",
            "clientRequestId": "cid-sched-create",
            "title": "Phone routine",
            "prompt": "Made on the phone",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        })
    );
    assert_eq!(res["ok"], true, "{res}");
    let created_id = res["value"]["scheduledTask"]["scheduledTaskId"]
        .as_str()
        .expect("created id")
        .to_owned();
    let res = phone_cmd!(
        ws,
        "req-sched-create-webhook",
        json!({
            "type": "create_scheduled_task",
            "reqId": "req-sched-create-webhook",
            "clientRequestId": "cid-sched-create-webhook",
            "prompt": "Webhook from phone",
            "schedule": {
                "type": "webhook",
                "signature": { "header": "x-sig", "secretRef": "host-secret" }
            }
        })
    );
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["code"], "permission_denied", "{res}");
    assert_eq!(res["error"]["reason"], "not_authorized", "{res}");
    for (req, frame) in [
        (
            "req-sched-create-token-webhook",
            json!({ "type": "create_scheduled_task", "reqId": "req-sched-create-token-webhook",
                    "clientRequestId": "cid-sched-create-token-webhook", "prompt": "Token hook",
                    "schedule": { "type": "webhook" } }),
        ),
        (
            "req-sched-update-webhook",
            json!({ "type": "update_scheduled_task", "reqId": "req-sched-update-webhook",
                    "clientRequestId": "cid-sched-update-webhook", "scheduledTaskId": created_id,
                    "schedule": { "type": "webhook",
                                  "signature": { "header": "x-sig", "secret": "phone-secret" } } }),
        ),
    ] {
        let res = phone_cmd!(ws, req, frame);
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "not_authorized", "{res}");
    }
    assert!(
        !h.host
            .scheduled_tasks()
            .get_task(&created_id)
            .unwrap()
            .expect("phone routine kept")
            .schedule
            .is_webhook(),
        "a phone never switches a routine to a webhook trigger"
    );

    // 5b. Rotating a routine that has no webhook trigger is refused, with nothing minted.
    let res = phone_cmd!(
        ws,
        "req-sched-rotate",
        json!({
            "type": "rotate_scheduled_task_webhook_token",
            "reqId": "req-sched-rotate",
            "clientRequestId": "cid-sched-rotate",
            "scheduledTaskId": task_id
        })
    );
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["code"], "invalid_request", "{res}");

    // 5c. Delete is allowed for the owner phone.
    let res = phone_cmd!(
        ws,
        "req-sched-delete",
        json!({
            "type": "delete_scheduled_task",
            "reqId": "req-sched-delete",
            "clientRequestId": "cid-sched-delete",
            "scheduledTaskId": created_id
        })
    );
    assert_eq!(res["ok"], true, "{res}");
    assert!(
        h.host
            .scheduled_tasks()
            .get_task(&created_id)
            .unwrap()
            .is_none()
    );

    // 6. RunScheduledTask is allowed on the phone socket.
    ws.send(Message::text(
        json!({
            "type": "run_scheduled_task",
            "reqId": "req-sched-run",
            "clientRequestId": "cid-sched-run",
            "scheduledTaskId": task_id
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-run"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["value"]["scheduledTaskRun"]["scheduledTaskId"], task_id);
}

#[tokio::test]
async fn phone_without_settings_write_only_lists_pauses_and_runs_scheduled_tasks() {
    let scopes: Vec<String> = default_owner_scopes()
        .into_iter()
        .filter(|s| s != "settings:write")
        .collect();
    let h = setup_harness_with_phones(
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            sign_pub: None,
            name: "Operate-only phone".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
            trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
            scopes,
            newer_fields: Default::default(),
        }],
        FakeScript::default(),
    )
    .await;
    let task_id = h
        .host
        .scheduled_tasks()
        .create_task(goat2_host::scheduled_tasks::CreateTaskRequest {
            project_id: "default".into(),
            title: "Morning digest".into(),
            prompt: "Summarize overnight checks".into(),
            enabled: true,
            schedule: goat2_host::scheduled_tasks::StoredSchedule::Interval { every_ms: 600_000 },
            notification_policy: goat2_host::scheduled_tasks::StoredNotificationPolicy::AllRuns,
            ..Default::default()
        })
        .expect("seed scheduled task")
        .scheduled_task_id;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");

    let res = phone_cmd!(
        ws,
        "req-pause",
        json!({
            "type": "update_scheduled_task",
            "reqId": "req-pause",
            "clientRequestId": "cid-pause",
            "scheduledTaskId": task_id,
            "enabled": false
        })
    );
    assert_eq!(res["ok"], true, "{res}");

    let denied = [
        json!({ "type": "update_scheduled_task", "reqId": "d1", "clientRequestId": "d1",
                "scheduledTaskId": task_id, "title": "Tampered" }),
        json!({ "type": "create_scheduled_task", "reqId": "d2", "clientRequestId": "d2",
                "prompt": "Denied", "schedule": { "type": "interval", "everyMs": 60_000 } }),
        json!({ "type": "delete_scheduled_task", "reqId": "d3", "clientRequestId": "d3",
                "scheduledTaskId": task_id }),
        json!({ "type": "rotate_scheduled_task_webhook_token", "reqId": "d4",
                "clientRequestId": "d4", "scheduledTaskId": task_id }),
    ];
    for frame in denied {
        let req = frame["reqId"].as_str().unwrap().to_owned();
        let res = phone_cmd!(ws, &req, frame);
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["code"], "permission_denied", "{res}");
    }
    let task = h
        .host
        .scheduled_tasks()
        .get_task(&task_id)
        .unwrap()
        .expect("kept");
    assert_eq!(task.title, "Morning digest");
}

#[tokio::test]
async fn paired_phone_browse_read_and_assets_succeed_and_preparing_worktree_fails_closed() {
    let h = setup_harness().await;

    // 1. Set up a real project folder outside the host data dir with a nested subdirectory,
    //    a readable text file, and a PNG.
    let project_temp = tempfile::tempdir().unwrap();
    let browse_root = project_temp.path().join("phone-browse-root");
    let workspace = browse_root.join("project-a");
    std::fs::create_dir_all(workspace.join("src")).unwrap();
    std::fs::create_dir_all(browse_root.join("project-b")).unwrap();
    std::fs::write(workspace.join("src/hello.txt"), "hello from phone read\n").unwrap();
    let png_bytes = b"\x89PNG\r\n\x1a\nphone-workspace-asset";
    std::fs::write(workspace.join("preview.png"), png_bytes).unwrap();
    let browse_root_s = browse_root.to_str().unwrap().to_owned();
    let workspace_s = workspace.to_str().unwrap().to_owned();

    // Initialize a minimal git repository so worktree thread creation can stage a Preparing card.
    let git = |args: &[&str]| {
        let status = goat2_host_testkit::git()
            .args(args)
            .current_dir(&workspace)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git available");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);

    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    // 2. Browse host folders (AddProjectScreen > Local folder).
    ws.send(Message::text(
        json!({
            "type": "browse_directory",
            "reqId": "req-browse",
            "clientRequestId": "cid-browse",
            "partialPath": format!("{browse_root_s}/")
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-browse"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let browse_names: Vec<&str> = res["value"]["directoryBrowse"]["entries"]
        .as_array()
        .expect("browse entries")
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert_eq!(browse_names, vec!["project-a", "project-b"]);

    // 3. Start a normal local thread in `workspace` and verify list/read/search/asset URL.
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-local",
            "clientRequestId": "cid-start-local",
            "kind": "user",
            "title": "Local phone files",
            "modelSelection": { "instanceId": "codex", "model": "test-model" },
            "cwd": workspace_s
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-local"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let local_thread_id = res["value"]["threadId"]
        .as_str()
        .expect("local thread id")
        .to_owned();

    ws.send(Message::text(
        json!({
            "type": "workspace_list_entries",
            "reqId": "req-list",
            "clientRequestId": "cid-list",
            "cwd": workspace_s,
            "directoryPath": "",
            "threadId": local_thread_id
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-list"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let listed_paths: Vec<&str> = res["value"]["workspaceListing"]["entries"]
        .as_array()
        .expect("workspace entries")
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert!(listed_paths.contains(&"src"), "{listed_paths:?}");
    assert!(listed_paths.contains(&"preview.png"), "{listed_paths:?}");

    ws.send(Message::text(
        json!({
            "type": "workspace_read_file",
            "reqId": "req-read",
            "clientRequestId": "cid-read",
            "cwd": workspace_s,
            "relativePath": "src/hello.txt",
            "threadId": local_thread_id
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-read"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(
        res["value"]["workspaceFile"]["contents"],
        "hello from phone read\n"
    );

    ws.send(Message::text(
        json!({
            "type": "workspace_asset_url",
            "reqId": "req-asset",
            "clientRequestId": "cid-asset",
            "cwd": workspace_s,
            "relativePath": "preview.png",
            "threadId": local_thread_id
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-asset"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let relative_url = res["value"]["assetUrl"]["relativeUrl"]
        .as_str()
        .expect("relativeUrl")
        .to_owned();
    assert!(relative_url.starts_with("/api/assets/"), "{relative_url}");

    // Fetch the minted asset URL over a real paired-phone Pen stream.
    let mut asset_stream = pen_client_stream(h.port, &h.key, PHONE_ID, PHONE_KEY).await;
    let http_req = format!("GET {relative_url} HTTP/1.1\r\nHost: pen\r\nConnection: close\r\n\r\n");
    asset_stream.write_all(http_req.as_bytes()).await.unwrap();
    let mut raw_response = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut asset_stream, &mut raw_response)
        .await
        .unwrap();
    let header_end = raw_response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response headers");
    let headers = std::str::from_utf8(&raw_response[..header_end]).unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 OK"), "{headers}");
    assert_eq!(&raw_response[header_end + 4..], png_bytes);

    // An image another live thread keeps shows in this thread; that thread's other files do not.
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-neighbour",
            "clientRequestId": "cid-start-neighbour",
            "kind": "user",
            "title": "Neighbour",
            "modelSelection": { "instanceId": "codex", "model": "test-model" },
            "cwd": workspace_s
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-neighbour"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let neighbour_dir = h
        .data_dir
        .join("threads")
        .join(res["value"]["threadId"].as_str().unwrap());
    std::fs::create_dir_all(neighbour_dir.join("blobs")).unwrap();
    std::fs::write(neighbour_dir.join("blobs/att_1.png"), png_bytes).unwrap();
    std::fs::write(neighbour_dir.join("card.png"), png_bytes).unwrap();
    let pdf = b"%PDF-1.7\n%ok\n".as_slice();
    let mp4 = b"\0\0\0\x18ftypisom\0\0\0\0isomiso2".as_slice();
    let mp3 = b"ID3\x04\0\0\0\0\0\0".as_slice();
    std::fs::create_dir_all(neighbour_dir.join("artifacts")).unwrap();
    for (file, bytes) in [
        ("blobs/report.pdf", pdf),
        ("artifacts/clip.mp4", mp4),
        ("blobs/song.mp3", mp3),
        ("blobs/fake.pdf", b"API_TOKEN=abc\n"),
        ("artifacts/fake.mp4", b"API_TOKEN=abc\n"),
        ("blobs/fake.mp3", b"API_TOKEN=abc\n"),
    ] {
        std::fs::write(neighbour_dir.join(file), bytes).unwrap();
    }
    for (req, file, shows) in [
        (
            "req-their-image",
            "blobs/att_1.png",
            Some(png_bytes.as_slice()),
        ),
        ("req-their-pdf", "blobs/report.pdf", Some(pdf)),
        ("req-their-video", "artifacts/clip.mp4", Some(mp4)),
        ("req-their-audio", "blobs/song.mp3", Some(mp3)),
        ("req-their-card", "card.png", None),
        ("req-fake-pdf", "blobs/fake.pdf", None),
        ("req-fake-video", "artifacts/fake.mp4", None),
        ("req-fake-audio", "blobs/fake.mp3", None),
    ] {
        ws.send(Message::text(
            json!({
                "type": "workspace_asset_url",
                "reqId": req,
                "clientRequestId": req,
                "cwd": workspace_s,
                "relativePath": neighbour_dir.join(file).to_str().unwrap(),
                "threadId": local_thread_id
            })
            .to_string(),
        ))
        .await
        .unwrap();
        let (res, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], shows.is_some(), "{res}");
        let Some(bytes) = shows else {
            assert_eq!(res["error"]["reason"], "workspace_path_outside_root");
            continue;
        };
        let url = res["value"]["assetUrl"]["relativeUrl"].as_str().unwrap();
        let mut stream = pen_client_stream(h.port, &h.key, PHONE_ID, PHONE_KEY).await;
        let request = format!("GET {url} HTTP/1.1\r\nHost: pen\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut raw)
            .await
            .unwrap();
        assert!(raw.starts_with(b"HTTP/1.1 200 OK"));
        assert!(raw.ends_with(bytes));
        let head = String::from_utf8_lossy(&raw[..raw.len() - bytes.len()]).to_lowercase();
        let content_type = match file.rsplit_once('.').unwrap().1 {
            "pdf" => "application/pdf",
            "mp4" => "video/mp4",
            "mp3" => "audio/mpeg",
            _ => "image/png",
        };
        assert!(
            head.contains(&format!("content-type: {content_type}\r\n")),
            "{head}"
        );
        assert!(
            head.contains("x-content-type-options: nosniff\r\n"),
            "{head}"
        );
    }

    // 4. Preparing worktree thread (commit 6f7dd55): thread-bound workspace reads must fail closed
    //    and never fall back to reading or minting assets from the project's main checkout.
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-wt",
            "clientRequestId": "cid-start-wt",
            "kind": "user",
            "title": "Preparing worktree thread",
            "modelSelection": { "instanceId": "codex", "model": "test-model" },
            "cwd": workspace_s,
            "workspaceStrategy": {
                "type": "worktree",
                "baseRef": "main",
                "startFromOrigin": false
            }
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-wt"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let preparing_thread_id = res["value"]["threadId"]
        .as_str()
        .expect("preparing thread id")
        .to_owned();

    for (req_id, frame) in [
        (
            "req-prep-list",
            json!({
                "type": "workspace_list_entries",
                "reqId": "req-prep-list",
                "clientRequestId": "cid-prep-list",
                "cwd": workspace_s,
                "directoryPath": "",
                "threadId": preparing_thread_id
            }),
        ),
        (
            "req-prep-read",
            json!({
                "type": "workspace_read_file",
                "reqId": "req-prep-read",
                "clientRequestId": "cid-prep-read",
                "cwd": workspace_s,
                "relativePath": "src/hello.txt",
                "threadId": preparing_thread_id
            }),
        ),
        (
            "req-prep-asset",
            json!({
                "type": "workspace_asset_url",
                "reqId": "req-prep-asset",
                "clientRequestId": "cid-prep-asset",
                "cwd": workspace_s,
                "relativePath": "preview.png",
                "threadId": preparing_thread_id
            }),
        ),
        (
            "req-prep-search-entries",
            json!({
                "type": "workspace_search_entries",
                "reqId": "req-prep-search-entries",
                "clientRequestId": "cid-prep-search-entries",
                "input": { "cwd": workspace_s, "query": "hello", "limit": 10 },
                "threadId": preparing_thread_id
            }),
        ),
        (
            "req-prep-search-contents",
            json!({
                "type": "workspace_search_contents",
                "reqId": "req-prep-search-contents",
                "clientRequestId": "cid-prep-search-contents",
                "input": {
                    "cwd": workspace_s,
                    "query": "hello",
                    "limit": 10,
                    "caseSensitive": false,
                    "wholeWord": false,
                    "useRegex": false
                },
                "threadId": preparing_thread_id
            }),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let (res, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req_id
        })
        .await;
        assert_eq!(
            res["ok"], false,
            "preparing worktree must fail closed for {req_id}: {res}"
        );
        assert_eq!(res["error"]["reason"], "not_available", "{req_id}: {res}");
    }
}

#[tokio::test]
async fn paired_phone_allows_catalog_cua_pr_reads_and_context_records_while_denying_writes() {
    let h = setup_harness().await;
    let project_temp = tempfile::tempdir().unwrap();
    let workspace_s = project_temp.path().to_str().unwrap().to_owned();

    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    // 1. Start a thread and send_input with structured contextRecords.
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-ctx",
            "clientRequestId": "cid-start-ctx",
            "kind": "user",
            "title": "Catalog thread",
            "modelSelection": { "instanceId": "codex", "model": "test-model" },
            "cwd": workspace_s
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-ctx"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let thread_id = res["value"]["threadId"].as_str().unwrap().to_owned();

    ws.send(Message::text(
        json!({
            "type": "send_input",
            "reqId": "req-send-ctx",
            "clientRequestId": "cid-send-ctx",
            "threadId": thread_id,
            "text": "Check Safari",
            "mode": "followup",
            "contextRecords": [
                {
                    "kind": "app",
                    "mentionId": "app_safari",
                    "appBundleId": "com.apple.Safari",
                    "name": "Safari"
                }
            ]
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-send-ctx"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // 2. Allowed read/catalog frames on paired phone: rescan_global_skills, computer_use_permissions,
    //    list_desktop_apps, list_computer_use_apps, pull_request_list (must NOT return not_authorized).
    for (req_id, frame) in [
        (
            "req-rescan-skills",
            json!({
                "type": "rescan_global_skills",
                "reqId": "req-rescan-skills",
                "clientRequestId": "cid-rescan-skills"
            }),
        ),
        (
            "req-cua-perms",
            json!({
                "type": "computer_use_permissions",
                "reqId": "req-cua-perms",
                "clientRequestId": "cid-cua-perms"
            }),
        ),
        (
            "req-desktop-apps",
            json!({
                "type": "list_desktop_apps",
                "reqId": "req-desktop-apps",
                "clientRequestId": "cid-desktop-apps"
            }),
        ),
        (
            "req-cua-apps",
            json!({
                "type": "list_computer_use_apps",
                "reqId": "req-cua-apps",
                "clientRequestId": "cid-cua-apps",
                "threadId": thread_id
            }),
        ),
        (
            "req-pr-list",
            json!({
                "type": "pull_request_list",
                "reqId": "req-pr-list",
                "clientRequestId": "cid-pr-list",
                "cwd": workspace_s,
                "state": "all",
                "involvement": "all",
                "limit": 20
            }),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let (res, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req_id
        })
        .await;
        assert_ne!(
            res["error"]["reason"], "not_authorized",
            "{req_id} must be authorized on a paired owner phone: {res}"
        );
    }

    // 3. Privileged / local-only writes stay denied (resume_computer_use, revoke_computer_use_app,
    //    remove_global_skill).
    for (req_id, frame) in [
        (
            "req-resume-cua",
            json!({
                "type": "resume_computer_use",
                "reqId": "req-resume-cua",
                "clientRequestId": "cid-resume-cua"
            }),
        ),
        (
            "req-revoke-cua-app",
            json!({
                "type": "revoke_computer_use_app",
                "reqId": "req-revoke-cua-app",
                "clientRequestId": "cid-revoke-cua-app",
                "threadId": thread_id,
                "app": "com.apple.Safari"
            }),
        ),
        (
            "req-remove-skill",
            json!({
                "type": "remove_global_skill",
                "reqId": "req-remove-skill",
                "clientRequestId": "cid-remove-skill",
                "name": "goat:example"
            }),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let (res, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req_id
        })
        .await;
        assert_eq!(res["ok"], false, "{req_id}: {res}");
        assert_eq!(res["error"]["reason"], "not_authorized", "{req_id}: {res}");
    }
}

#[tokio::test]
async fn paired_phone_hello_advertises_owner_trust_and_scopes() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    let hello = next_json(&mut ws).await.unwrap();
    assert_eq!(hello["type"], "phone_hello", "{hello}");
    assert_eq!(hello["trustLevel"], "owner", "{hello}");
    let scopes: Vec<&str> = hello["scopes"]
        .as_array()
        .expect("phone_hello must include scopes array")
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    for expected in [
        "orchestration:read",
        "orchestration:operate",
        "filesystem:read",
        "filesystem:write",
        "settings:write",
        "terminal:read",
        "terminal:operate",
        "source-control:write",
        "memory:read",
        "memory:write",
        "diagnostics:read",
    ] {
        assert!(
            scopes.contains(&expected),
            "expected scope {expected} in phone_hello.scopes: {scopes:?}"
        );
    }
}

#[tokio::test]
async fn narrowed_pairing_scopes_are_advertised_in_phone_hello_and_enforced_by_host() {
    let h = setup_harness_with_phones(
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            sign_pub: None,
            name: "Read-only Tablet".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
            trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
            scopes: vec!["orchestration:read".into()],
            newer_fields: Default::default(),
        }],
        FakeScript::default(),
    )
    .await;

    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    let hello = next_json(&mut ws).await.unwrap();
    assert_eq!(hello["type"], "phone_hello", "{hello}");
    assert_eq!(hello["trustLevel"], "owner", "{hello}");
    assert_eq!(hello["scopes"], json!(["orchestration:read"]), "{hello}");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    // Allowed under orchestration:read
    ws.send(Message::text(
        json!({"type": "subscribe_cards", "subId": "sub-ro"}).to_string(),
    ))
    .await
    .unwrap();
    let (cards_res, _) = until(&mut ws, |f| f["subId"] == "sub-ro").await;
    assert_ne!(cards_res["type"], "error", "{cards_res}");

    // Denied: missing filesystem:read, orchestration:operate, settings:write and source-control:write.
    for (req_id, frame) in [
        (
            "req-ro-pull",
            json!({"type": "git_pull", "reqId": "req-ro-pull", "clientRequestId": "cid-ro-pull", "cwd": "/repo", "cwdOnlyIntent": "project"}),
        ),
        (
            "req-ro-browse",
            json!({
                "type": "browse_directory",
                "reqId": "req-ro-browse",
                "clientRequestId": "cid-ro-browse",
                "partialPath": "/tmp/"
            }),
        ),
        (
            "req-ro-start",
            json!({
                "type": "start_thread",
                "reqId": "req-ro-start",
                "clientRequestId": "cid-ro-start",
                "kind": "user",
                "title": "Denied",
                "modelSelection": { "instanceId": "codex", "model": "test-model" }
            }),
        ),
        (
            "req-ro-git-init",
            json!({"type":"git_init", "reqId":"req-ro-git-init", "clientRequestId":"cid-ro-git-init", "cwd":"/tmp", "cwdOnlyIntent":"local_draft"}),
        ),
        (
            "req-ro-publish",
            json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"req-ro-publish", "clientRequestId":"cid-ro-publish", "cwd":"/tmp", "cwdOnlyIntent":"local_draft", "provider":"github", "repository":"owner/repo", "visibility":"private", "remoteName":"origin", "protocol":"ssh"}),
        ),
        (
            "req-ro-rescan",
            json!({
                "type": "rescan_global_skills",
                "reqId": "req-ro-rescan",
                "clientRequestId": "cid-ro-rescan"
            }),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let (res, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req_id
        })
        .await;
        assert_eq!(res["ok"], false, "{req_id}: {res}");
        assert_eq!(res["error"]["reason"], "not_authorized", "{req_id}: {res}");
    }
}

#[tokio::test]
async fn phone_orchestration_read_allows_live_vcs_subscriptions_and_refresh_upstream() {
    let repo = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Phone Test"][..],
        &["config", "user.email", "phone@example.com"][..],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(repo.path())
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(repo.path().join("README.md"), "hello\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-q", "-m", "init"][..]] {
        assert!(
            std::process::Command::new("git")
                .current_dir(repo.path())
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }

    let h = setup_harness_with_phones(
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            sign_pub: None,
            name: "Read-only Phone".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
            trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
            scopes: vec!["orchestration:read".into()],
            newer_fields: Default::default(),
        }],
        FakeScript::default(),
    )
    .await;

    // Register the repo as a known project on the host.
    let cwd = repo.path().to_string_lossy().into_owned();
    let _ = goat2_host::api::WsHost::command(
        &*h.host,
        goat2_contracts::ClientFrame::CreateProject {
            req_id: "proj-1".into(),
            client_request_id: "cid-proj-1".into(),
            title: goat2_contracts::ProjectText::parse("Phone Repo").unwrap(),
            workspace_root: Some(goat2_contracts::ProjectText::parse(&cwd).unwrap()),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        },
    )
    .await
    .expect("create project");

    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    // 1. host_status advertises vcsLiveStatus: true on paired phone socket.
    ws.send(Message::text(
        json!({"type": "subscribe_host_status", "subId": "sub-hs-phone"}).to_string(),
    ))
    .await
    .unwrap();
    let (hs, _) = until(&mut ws, |f| {
        f["type"] == "host_status" && f["subId"] == "sub-hs-phone"
    })
    .await;
    assert_eq!(hs["vcsLiveStatus"], true, "{hs}");

    // 2. subscribe_vcs_status allowed under orchestration:read and streams live edits.
    ws.send(Message::text(
        json!({
            "type": "subscribe_vcs_status",
            "subId": "sub-vcs-phone",
            "cwd": cwd,
            "includeBranchChanges": true
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (init_status, _) = until(&mut ws, |f| {
        f["type"] == "vcs_status_changed" && f["subId"] == "sub-vcs-phone"
    })
    .await;
    let rev1 = init_status["revision"].as_u64().unwrap();
    assert_eq!(init_status["status"]["refName"], "main", "{init_status}");

    // An installed watch may not deliver immediately. Retry a sacrificial edit until the
    // phone socket receives its dirty status, then restore and observe the clean state.
    let dirty = tokio::time::timeout(Duration::from_secs(30), async {
        let mut interval = tokio::time::interval(Duration::from_millis(250));
        let mut probe = 0u32;
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    std::fs::write(repo.path().join("README.md"), format!("probe {probe}\n")).unwrap();
                    probe += 1;
                }
                frame = next_json(&mut ws) => {
                    let frame = frame.expect("phone socket closed while waiting for watcher");
                    if frame["type"] == "vcs_status_changed"
                        && frame["subId"] == "sub-vcs-phone"
                        && frame["revision"].as_u64().unwrap_or(0) > rev1
                        && frame["status"]["hasWorkingTreeChanges"] == true
                    {
                        break frame;
                    }
                }
            }
        }
    })
    .await
    .expect("phone received a dirty watcher update within 30s");
    std::fs::write(repo.path().join("README.md"), "hello\n").unwrap();
    let (clean, _) = tokio::time::timeout(
        Duration::from_secs(30),
        until(&mut ws, |f| {
            f["type"] == "vcs_status_changed"
                && f["subId"] == "sub-vcs-phone"
                && f["revision"].as_u64().unwrap_or(0) > dirty["revision"].as_u64().unwrap()
                && f["status"]["hasWorkingTreeChanges"] == false
        }),
    )
    .await
    .expect("phone received the restored clean status within 30s");
    let clean_revision = clean["revision"].as_u64().unwrap();

    std::fs::write(repo.path().join("README.md"), "updated\n").unwrap();
    let (live_status, _) = tokio::time::timeout(
        Duration::from_secs(30),
        until(&mut ws, |f| {
            f["type"] == "vcs_status_changed"
                && f["subId"] == "sub-vcs-phone"
                && f["revision"].as_u64().unwrap_or(0) > clean_revision
                && f["status"]["hasWorkingTreeChanges"] == true
        }),
    )
    .await
    .expect("phone received the measured live edit within 30s");
    assert_eq!(
        live_status["status"]["hasWorkingTreeChanges"], true,
        "{live_status}"
    );

    // 3. subscribe_vcs_branch allowed under orchestration:read.
    ws.send(Message::text(
        json!({
            "type": "subscribe_vcs_branch",
            "subId": "sub-branch-phone",
            "cwd": cwd
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (branch_frame, _) = until(&mut ws, |f| {
        f["type"] == "vcs_branch_changed" && f["subId"] == "sub-branch-phone"
    })
    .await;
    assert_eq!(branch_frame["refName"], "main", "{branch_frame}");
    assert_eq!(branch_frame["isRepo"], true, "{branch_frame}");

    // 4. vcs_refresh_upstream allowed under orchestration:read.
    ws.send(Message::text(
        json!({
            "type": "vcs_refresh_upstream",
            "reqId": "req-up-phone",
            "clientRequestId": "cid-up-phone",
            "cwd": cwd
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (refresh_res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-up-phone"
    })
    .await;
    assert_eq!(refresh_res["ok"], true, "{refresh_res}");
    assert_eq!(
        refresh_res["value"]["gitStatus"]["refName"], "main",
        "{refresh_res}"
    );
}

#[tokio::test]
async fn phone_workspace_rebind_requires_known_sibling() {
    let h = setup_harness_with_phones(
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            sign_pub: None,
            name: "Test phone".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
            trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
            scopes: vec!["source-control:write".into()],
            newer_fields: Default::default(),
        }],
        FakeScript::default(),
    )
    .await;
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let sibling = root.path().join("sibling");
    std::fs::create_dir(&repo).unwrap();
    let subdir = repo.join("subdir");
    std::fs::create_dir(&subdir).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    std::fs::write(repo.join("README"), "base\n").unwrap();
    git(&["add", "README"]);
    git(&["commit", "-m", "initial"]);
    git(&[
        "worktree",
        "add",
        "-b",
        "feature",
        sibling.to_str().unwrap(),
    ]);
    let start = |id: &str, cwd: &std::path::Path| {
        serde_json::from_value(json!({"type":"start_thread", "reqId":id, "clientRequestId":id, "kind":"user", "title":"test", "modelSelection":{"instanceId":"codex", "model":"test-model"}, "cwd":cwd})).unwrap()
    };
    let thread = h
        .host
        .command(start("known-source", &repo))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let local_thread = h
        .host
        .command(start("local-source", &repo))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    ws.send(Message::text(json!({"type":"change_thread_workspace", "reqId":"unlisted", "clientRequestId":"unlisted", "threadId":thread.as_str(), "workspaceStrategy":{"type":"existing_worktree", "worktreePath":subdir, "branch":"main"}}).to_string())).await.unwrap();
    let (unlisted, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "unlisted"
    })
    .await;
    assert_eq!(unlisted["ok"], false, "{unlisted}");
    assert_eq!(unlisted["error"]["reason"], "invalid_request", "{unlisted}");
    let frame = |req: &str| json!({"type":"change_thread_workspace", "reqId":req, "clientRequestId":req, "threadId":thread.as_str(), "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"feature"}});
    ws.send(Message::text(frame("unknown").to_string()))
        .await
        .unwrap();
    let (unknown, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "unknown"
    })
    .await;
    assert_eq!(unknown["ok"], false, "{unknown}");
    assert_eq!(unknown["error"]["reason"], "not_allowed", "{unknown}");
    assert_eq!(
        h.host.store().card(&thread).unwrap().resolved_cwd(),
        repo.to_str().unwrap()
    );
    // The very same checkout is available to the local UI, and its move makes it a known workspace.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(h.host.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let (mut ui, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    ui.send(Message::text(json!({"type":"change_thread_workspace", "reqId":"local-move", "clientRequestId":"local-move", "threadId":local_thread.as_str(), "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"feature"}}).to_string())).await.unwrap();
    let local = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(Ok(Message::Text(text))) = ui.next().await {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "command_result" && value["reqId"] == "local-move" {
                    break value;
                }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(local["ok"], true, "{local}");
    assert_eq!(
        h.host.store().card(&local_thread).unwrap().resolved_cwd(),
        sibling.canonicalize().unwrap().to_str().unwrap()
    );
    ws.send(Message::text(frame("known").to_string()))
        .await
        .unwrap();
    let (known, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "known"
    })
    .await;
    assert_eq!(known["ok"], true, "{known}");
    assert_eq!(
        h.host.store().card(&thread).unwrap().resolved_cwd(),
        sibling.canonicalize().unwrap().to_str().unwrap()
    );
    server.abort();
}

#[tokio::test]
async fn owner_phone_can_initialize_git_with_source_control_write_scope() {
    let h = setup_harness().await;
    let work = tempfile::tempdir().unwrap();
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    ws.send(Message::text(json!({"type":"start_thread", "reqId":"phone-start-init", "clientRequestId":"phone-start-init", "kind":"user", "title":"Git init", "modelSelection":{"instanceId":"codex","model":"test-model"}, "cwd":work.path().to_string_lossy()}).to_string())).await.unwrap();
    let (started, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "phone-start-init"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let thread_id = started["value"]["threadId"].as_str().unwrap();
    ws.send(Message::text(json!({"type":"git_init", "reqId":"init-phone", "clientRequestId":"init-phone", "cwd":work.path().to_string_lossy(), "threadId":thread_id}).to_string())).await.unwrap();
    let (reply, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "init-phone"
    })
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(work.path().join(".git").exists());
}

#[tokio::test]
async fn phone_branch_operations_require_source_control_write() {
    let h = setup_harness().await;
    let work = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(work.path())
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    ws.send(Message::text(json!({"type":"start_thread", "reqId":"branch-start", "clientRequestId":"branch-start", "kind":"user", "title":"Branch operations", "modelSelection":{"instanceId":"codex","model":"test-model"}, "cwd":work.path().to_string_lossy()}).to_string())).await.unwrap();
    let (started, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "branch-start"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let thread = started["value"]["threadId"].as_str().unwrap();
    let id = goat2_contracts::ThreadId::new(thread.to_owned());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":work.path(), "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null})).unwrap();
    h.host
        .append(
            &id,
            vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
        )
        .unwrap();
    for (op, branch) in [
        ("git_create_branch", "phone-feature"),
        ("git_checkout_branch", "main"),
    ] {
        ws.send(Message::text(json!({"type":op, "reqId":op, "clientRequestId":op, "cwd":work.path(), "threadId":thread, "branch":branch}).to_string())).await.unwrap();
        let (reply, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == op
        })
        .await;
        assert_eq!(reply["ok"], true, "{reply}");
        let head = std::process::Command::new("git")
            .current_dir(work.path())
            .args(["branch", "--show-current"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(head.stdout).unwrap().trim(), branch);
        assert_eq!(
            h.host
                .store()
                .card(&id)
                .unwrap()
                .workspace
                .unwrap()
                .branch
                .as_deref(),
            Some(branch)
        );
    }
    ws.send(Message::text(json!({"type":"git_delete_branch", "reqId":"delete", "clientRequestId":"delete", "cwd":work.path(), "threadId":thread, "branch":"phone-feature"}).to_string())).await.unwrap();
    let (reply, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "delete"
    })
    .await;
    assert_eq!(reply["error"]["reason"], "not_authorized", "{reply}");

    let ro = setup_harness_with_phones(
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            sign_pub: None,
            name: "Read only".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
            trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
            scopes: vec!["orchestration:read".into()],
            newer_fields: Default::default(),
        }],
        FakeScript::default(),
    )
    .await;
    let mut ws = dial_phone_ws(ro.port, &ro.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    for op in ["git_create_branch", "git_checkout_branch"] {
        ws.send(Message::text(json!({"type":op, "reqId":op, "clientRequestId":op, "cwd":work.path(), "threadId":thread, "branch":"main"}).to_string())).await.unwrap();
        let (reply, _) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == op
        })
        .await;
        assert_eq!(reply["error"]["reason"], "not_authorized", "{reply}");
    }
}

fn hub_model_change(req_id: &str, extra: Value) -> String {
    let mut frame = json!({
        "type": "update_bot", "reqId": req_id, "clientRequestId": format!("cid-{req_id}"),
        "botId": "goat", "defaultModelSelection": {"instanceId": "codex", "model": "test-model-2"},
        "machine": {"nodeId": "hub-node", "name": "Hub"},
        "expectedPoolOwner": {"clusterId": "cluster", "nodeId": "hub-node", "generation": "7", "rosterRevision": "4"},
    });
    for (key, value) in extra.as_object().unwrap() {
        if value.is_null() {
            frame.as_object_mut().unwrap().remove(key);
        } else {
            frame[key] = value.clone();
        }
    }
    frame.to_string()
}

async fn command_reply(ws: &mut WebSocketStream<TcpStream>, req_id: &str) -> Value {
    let (res, _) = until(ws, |f| {
        f["type"] == "command_result" && f["reqId"] == req_id
    })
    .await;
    res
}

#[tokio::test]
async fn owner_phone_hub_bot_model_change_is_admitted_model_only_and_bound_to_the_live_pool() {
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    assert_eq!(
        next_json(&mut ws).await.unwrap()["type"],
        "computer_use_state"
    );

    // A model-only change naming the Hub is admitted for an owner phone, then bound to this
    // host's applied Pool owner: with no Ready Hub here it is refused as stale, never as a local write.
    ws.send(Message::text(hub_model_change("req-model", json!({}))))
        .await
        .unwrap();
    let res = command_reply(&mut ws, "req-model").await;
    assert_eq!(res["ok"], false, "{res}");
    assert_ne!(res["error"]["reason"], "not_authorized", "{res}");
    assert!(
        res["error"]["message"]
            .as_str()
            .unwrap()
            .contains("changed or is unavailable"),
        "{res}"
    );

    // Anything beyond the model, or without the owner the phone saw, stays closed.
    for (req_id, extra) in [
        ("req-rename", json!({"name": "Renamed"})),
        (
            "req-instructions",
            json!({"instructions": "Do something else"}),
        ),
        ("req-no-owner", json!({"expectedPoolOwner": null})),
        (
            "req-no-model",
            json!({"defaultModelSelection": null, "purpose": "Other"}),
        ),
    ] {
        ws.send(Message::text(hub_model_change(req_id, extra)))
            .await
            .unwrap();
        let res = command_reply(&mut ws, req_id).await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "not_authorized", "{req_id}: {res}");
    }
}

#[tokio::test]
async fn hub_bot_model_change_needs_settings_and_operate_scopes_and_fails_closed_on_revoke() {
    for scopes in [
        vec!["orchestration:read", "orchestration:operate"],
        vec!["orchestration:read", "settings:write"],
    ] {
        let h = setup_harness_with_phones(
            &[StoredPhone {
                id: PHONE_ID.into(),
                noise_pub: PHONE_KEY.into(),
                sign_pub: None,
                name: "Narrowed Phone".into(),
                platform: "ios".into(),
                paired_at: "2026-12-01T00:00:00Z".into(),
                last_seen_at: None,
                trust_level: goat2_contracts::PhoneTrustLevel::Owner.into(),
                scopes: scopes.iter().map(|s| s.to_string()).collect(),
                newer_fields: Default::default(),
            }],
            FakeScript::default(),
        )
        .await;
        let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
            .await
            .unwrap();
        assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
        ws.send(Message::text(hub_model_change("req-narrow", json!({}))))
            .await
            .unwrap();
        let res = command_reply(&mut ws, "req-narrow").await;
        assert_eq!(
            res["error"]["reason"], "not_authorized",
            "{scopes:?}: {res}"
        );
    }

    // A revoked phone's socket closes; nothing it sent afterwards runs.
    let h = setup_harness().await;
    let mut ws = dial_phone_ws(h.port, &h.key, PHONE_ID, PHONE_KEY)
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await.unwrap()["type"], "phone_hello");
    h.phones.remove(&[PHONE_ID.into()]).await.unwrap();
    let _ = ws
        .send(Message::text(hub_model_change("req-revoked", json!({}))))
        .await;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match next_json(&mut ws).await {
                None => return true,
                Some(f) if f["reqId"] == "req-revoked" => return false,
                Some(_) => {}
            }
        }
    })
    .await
    .expect("revoked phone stream closed in time");
    assert!(closed, "a revoked phone got an answer");
}
