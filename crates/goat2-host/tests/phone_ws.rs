//! End-to-end integration tests for Wave B-1 P0-1:
//! Paired mobile `ServiceFrom::Client` delivery over real Pen 3-line proof handshake ->
//! `pen_service::dispatch_delivery` -> `ws::phone::serve_phones` + `phone_router` ->
//! real `tokio_tungstenite` WebSocket on `GET /ws` with `HostFrame::PhoneHello` first frame,
//! phone lifecycle tracking, live revocation, and strict phone frame authorization.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, MachineRef};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::pen_service::{SERVICE, dispatch_delivery};
use goat2_host::phones::{Phones, StoredPhone};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{PeerAccess, accept_delivery, peer_router, serve_peers};
use goat2_host::ws::phone::{
    PHONE_MIN_PROTOCOL, PHONE_PROTOCOL, PHONE_WS_PATH, PhoneGate, phone_router, serve_phones,
};
use goat2_mesh::pen::{
    DeliveryPin, PenChannel, ServiceKey, decode_key32, encode_key32, listen_deliveries,
};
use hmac::{Hmac, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const MESH_ID: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
const SELF_NODE_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const PHONE_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const UNKNOWN_PHONE_ID: &str = "zzzzzzzzzzzzzzzzzzzzzzzzzz";
const PHONE_KEY: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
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

async fn setup_harness() -> PhoneHarness {
    setup_harness_with_script(FakeScript::default()).await
}

async fn setup_harness_with_script(script: FakeScript) -> PhoneHarness {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let fake_home = data_dir.join("fake-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    seed_phones(
        &data_dir,
        &[StoredPhone {
            id: PHONE_ID.into(),
            noise_pub: PHONE_KEY.into(),
            name: "Jun iPhone".into(),
            platform: "ios".into(),
            paired_at: "2026-12-01T00:00:00Z".into(),
            last_seen_at: None,
        }],
    );

    let mut opts = HostOptions::new(data_dir.clone(), 1, "ui-token".into(), "/tmp".into());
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

    let (phone_tx, phone_rx) = mpsc::channel(32);
    let phone_server = tokio::spawn(serve_phones(
        phone_rx,
        phone_router(
            host.clone(),
            phones.clone(),
            gate.clone(),
            WsOptions::default(),
        ),
    ));

    let (pairings_tx, _pairings_rx) = mpsc::channel(8);

    let dispatch_access = access.clone();
    let dispatch_phones = phones.clone();
    let dispatch_task = tokio::spawn(async move {
        // Keep _pin_tx alive for the duration of the listener.
        let _keep_pin = _pin_tx;
        while let Some(delivery) = listener.deliveries.recv().await {
            dispatch_delivery(
                delivery,
                &dispatch_access,
                &dispatch_phones,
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

/// Complete the real Pen 3-line delivery handshake for a `ServiceFrom::Client` stream.
async fn pen_client_stream(
    port: u16,
    key: &ServiceKey,
    phone_id: &str,
    noise_pub: &str,
) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let nd = [0x42u8; 32];
    let line1 = format!("PENSVC/1 {}\n", encode_key32(&nd));
    stream.write_all(line1.as_bytes()).await.unwrap();

    let mut reader = BufReader::new(stream);
    let mut line2 = String::new();
    reader.read_line(&mut line2).await.unwrap();
    let mut parts = line2.trim_end_matches('\n').split(' ');
    let ng_str = parts.next().expect("ng");
    let a_str = parts.next().expect("A");
    let ng = decode_key32(ng_str).expect("valid ng");
    let a_got = decode_key32(a_str).expect("valid A");

    // Verify program's line 2 MAC (bidirectional proof of K).
    let mut mac_a = <Hmac<Sha256>>::new_from_slice(key.bytes()).unwrap();
    mac_a.update(format!("{}-svc/1 {SERVICE}", PenChannel::Release.proto()).as_bytes());
    mac_a.update(&nd);
    mac_a.update(&ng);
    mac_a
        .verify_slice(&a_got)
        .expect("program line 2 MAC must verify");

    let j = format!(
        r#"{{"v":1,"mesh":"{MESH_ID}","self":"{SELF_NODE_ID}","client":{{"id":"{phone_id}","noisePub":"{noise_pub}"}},"stream":"{SERVICE}"}}"#
    );
    let mut mac_b = <Hmac<Sha256>>::new_from_slice(key.bytes()).unwrap();
    mac_b.update(format!("{}-svc/1 pen", PenChannel::Release.proto()).as_bytes());
    mac_b.update(&nd);
    mac_b.update(&ng);
    mac_b.update(j.as_bytes());
    let b: [u8; 32] = mac_b.finalize().into_bytes().into();
    let line3 = format!("{j} {}\n", encode_key32(&b));

    let mut stream = reader.into_inner();
    stream.write_all(line3.as_bytes()).await.unwrap();
    stream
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
    assert_eq!(
        first["hello"]["capabilities"],
        json!([
            "secret_requests",
            "computer_use_stop",
            "host_memory",
            "usage_ledger",
            "effective_cwd/1",
            "http_tunnel",
            "attachments"
        ])
    );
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
async fn paired_phone_can_list_toggle_and_run_scheduled_tasks_but_not_create_edit_or_delete() {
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

    // 3. UpdateScheduledTask with any non-`enabled` field is denied with permission_denied.
    ws.send(Message::text(
        json!({
            "type": "update_scheduled_task",
            "reqId": "req-sched-edit-title",
            "clientRequestId": "cid-sched-edit-title",
            "scheduledTaskId": task_id,
            "enabled": true,
            "title": "Tampered from phone"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-edit-title"
    })
    .await;
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "permission_denied");
    assert_eq!(res["error"]["reason"], "not_authorized");

    // Verify neither title nor enabled changed.
    let current = h
        .host
        .scheduled_tasks()
        .get_task(&task_id)
        .unwrap()
        .expect("task still exists");
    assert_eq!(current.title, "Morning digest");
    assert!(!current.enabled);

    // 4. UpdateScheduledTask with boundThreadId: null (unbind) is denied.
    ws.send(Message::text(
        json!({
            "type": "update_scheduled_task",
            "reqId": "req-sched-unbind",
            "clientRequestId": "cid-sched-unbind",
            "scheduledTaskId": task_id,
            "enabled": true,
            "boundThreadId": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-unbind"
    })
    .await;
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "permission_denied");
    assert_eq!(res["error"]["reason"], "not_authorized");

    // 5. CreateScheduledTask and DeleteScheduledTask are denied with permission_denied.
    ws.send(Message::text(
        json!({
            "type": "create_scheduled_task",
            "reqId": "req-sched-create",
            "clientRequestId": "cid-sched-create",
            "title": "Phone routine",
            "prompt": "Should be denied",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-create"
    })
    .await;
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "permission_denied");
    assert_eq!(res["error"]["reason"], "not_authorized");

    ws.send(Message::text(
        json!({
            "type": "delete_scheduled_task",
            "reqId": "req-sched-delete",
            "clientRequestId": "cid-sched-delete",
            "scheduledTaskId": task_id
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let (res, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "req-sched-delete"
    })
    .await;
    assert_eq!(res["ok"], false);
    assert_eq!(res["error"]["code"], "permission_denied");
    assert_eq!(res["error"]["reason"], "not_authorized");
    assert!(
        h.host
            .scheduled_tasks()
            .get_task(&task_id)
            .unwrap()
            .is_some(),
        "DeleteScheduledTask must not delete task on a phone connection"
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
