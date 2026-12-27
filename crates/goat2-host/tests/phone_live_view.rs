//! Integration tests for paired-phone browser live view (`subscribe_preview_frames` with
//! `surface: "browser"`) gated behind `PhoneServices.mobile_live_view`.

use goat2_host_testkit as _;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason,
    ScreenTabRequest,
};
use goat2_host::phones::Phones;
use goat2_host::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
use goat2_host::screen::relay::TabSend;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{PeerIo, peer_io};
use goat2_host::ws::phone::{
    PhoneGate, PhoneServices, phone_router_with_services_and_live_view, serve_phones,
};
use goat2_mesh::pen::ServiceClient;
use serde_json::json;
use tokio::sync::mpsc;

struct FakeBrowserLivePort {
    private_mode: AtomicBool,
    ops: Mutex<Vec<String>>,
}

impl FakeBrowserLivePort {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            private_mode: AtomicBool::new(false),
            ops: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait::async_trait]
impl BrowserLiveFramePort for FakeBrowserLivePort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        let id = tab_id.unwrap_or("tab-1");
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("goat2-local:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(id)?,
            generation: 1,
        })
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}

    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: tokio::time::Instant,
    ) -> TabSend {
        match request {
            ScreenTabRequest::HumanTakeControl { .. } => {
                self.ops.lock().unwrap().push("take".into());
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({
                        "viewportWidth": 1280,
                        "viewportHeight": 800
                    })),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanReleaseControl { .. } => {
                self.ops.lock().unwrap().push("release".into());
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({})),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanInput { event, .. } => {
                self.ops.lock().unwrap().push("input".into());
                let val = match event {
                    goat2_contracts::LiveViewInputEvent::Probe { .. } => {
                        json!({ "editable": true })
                    }
                    _ => json!({}),
                };
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(val),
                    receipt: None,
                    truncated: false,
                })
            }
            _ => {
                if self.private_mode.load(Ordering::Acquire) {
                    return TabSend::Answered(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::RedactionRefused,
                        receipt: None,
                        diagnostic: None,
                    });
                }
                let jpeg_b64 = base64::engine::general_purpose::STANDARD
                    .encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9]);
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({
                        "mimeType": "image/jpeg",
                        "base64": jpeg_b64,
                        "width": 720,
                        "height": 450,
                        "viewportWidth": 1280,
                        "viewportHeight": 800,
                        "capturedAt": 1_700_000_000_000u64
                    })),
                    receipt: None,
                    truncated: false,
                })
            }
        }
    }
}

async fn open_phone_ws(
    streams: &mpsc::Sender<(PeerIo, ServiceClient)>,
    client: &ServiceClient,
) -> tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream> {
    let (client_io, server_io) = tokio::io::duplex(1 << 16);
    streams
        .send((peer_io(Vec::new(), server_io), client.clone()))
        .await
        .unwrap();
    let (ws, _) = tokio_tungstenite::client_async("ws://pen.invalid/ws", client_io)
        .await
        .expect("phone ws handshake");
    ws
}

async fn read_phone_json(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
) -> serde_json::Value {
    let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("phone ws read timeout")
        .expect("phone ws open")
        .expect("phone ws ok");
    serde_json::from_str(msg.to_text().expect("text frame")).expect("json")
}

async fn send_phone_json(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
    val: serde_json::Value,
) {
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        val.to_string().into(),
    ))
    .await
    .expect("send phone json");
}

#[tokio::test]
async fn phone_subscribe_preview_frames_browser_enforces_switch_redaction_and_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn goat2_host::store::ThreadStore> =
        Arc::new(goat2_host::store::LaneAStore::open(dir.path()).unwrap().0);
    let port = FakeBrowserLivePort::new();
    let browser_hub = BrowserLiveFramesHub::new(port.clone());
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.browser_preview_frames = Some(browser_hub.clone());
    let host = Arc::new(
        goat2_host::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            goat2_host::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    let machine: goat2_contracts::MachineRef = serde_json::from_value(json!({
        "nodeId": "host-env-1",
        "name": "Host Machine"
    }))
    .unwrap();
    host.set_machine(machine);

    let phones = Arc::new(Phones::in_memory());
    let paired = ServiceClient {
        id: "cccccccccccccccccccccccccc".into(),
        noise_pub: "Y2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2M".into(),
        account_verified: false,
    };
    phones.add_phone_for_test(&paired.id, &paired.noise_pub);
    let gate = PhoneGate::new();

    // 1. Switch OFF (default): phone_hello omits browser_preview_frames and subscribe is refused.
    let router_off = phone_router_with_services_and_live_view(
        host.clone(),
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
        PhoneServices::default(),
        false,
    );
    let (tx_off, rx_off) = mpsc::channel(8);
    let task_off = tokio::spawn(serve_phones(rx_off, router_off));
    let mut ws_off = open_phone_ws(&tx_off, &paired).await;
    let hello_off = read_phone_json(&mut ws_off).await;
    assert_eq!(hello_off["type"], "phone_hello");
    let caps_off = hello_off["hello"]["capabilities"].as_array().unwrap();
    assert!(!caps_off.iter().any(|c| c == "browser_preview_frames"));
    assert_eq!(
        read_phone_json(&mut ws_off).await["type"],
        "computer_use_state"
    );
    send_phone_json(
        &mut ws_off,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-off",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let err_off = read_phone_json(&mut ws_off).await;
    assert_eq!(err_off["type"], "error");
    assert_eq!(err_off["code"], "not_authorized");
    drop(ws_off);
    task_off.abort();

    // 2. Switch ON: phone_hello advertises browser_preview_frames, receives redacted JPEG,
    //    maps redaction refusal to Private wipe, and drops immediately on phone revocation.
    let router_on = phone_router_with_services_and_live_view(
        host.clone(),
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
        PhoneServices::default(),
        true,
    );
    let (tx_on, rx_on) = mpsc::channel(8);
    let task_on = tokio::spawn(serve_phones(rx_on, router_on));
    let mut ws_on = open_phone_ws(&tx_on, &paired).await;
    let hello_on = read_phone_json(&mut ws_on).await;
    assert_eq!(hello_on["type"], "phone_hello");
    let caps_on = hello_on["hello"]["capabilities"].as_array().unwrap();
    assert!(caps_on.iter().any(|c| c == "browser_preview_frames"));
    assert_eq!(
        read_phone_json(&mut ws_on).await["type"],
        "computer_use_state"
    );
    send_phone_json(
        &mut ws_on,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-on",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1",
            "maxWidth": 720,
            "frameIntervalMs": 100
        }),
    )
    .await;
    let frame_msg = read_phone_json(&mut ws_on).await;
    assert_eq!(frame_msg["type"], "preview_frame");
    assert_eq!(frame_msg["subId"], "pf-on");
    assert_eq!(frame_msg["event"]["type"], "frame");
    assert_eq!(frame_msg["event"]["width"], 720);
    assert!(frame_msg["event"].get("url").is_none());
    assert!(frame_msg["event"].get("title").is_none());

    // Trigger capture-time redaction refusal -> fail-closed Private wipe.
    port.private_mode.store(true, Ordering::Release);
    browser_hub.notify_state_change();
    let mut saw_private = false;
    for _ in 0..8 {
        let msg = read_phone_json(&mut ws_on).await;
        if msg["type"] == "preview_frame"
            && msg["event"]["type"] == "unavailable"
            && msg["event"]["reason"] == "private"
        {
            saw_private = true;
            break;
        }
    }
    assert!(saw_private, "expected Private wipe after RedactionRefused");

    // 3. Switch ON + narrowed scopes (missing orchestration:read): subscribe is refused not_authorized.
    let limited_phone = ServiceClient {
        id: "dddddddddddddddddddddddddd".into(),
        noise_pub: "ZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGQ".into(),
        account_verified: false,
    };
    phones.add_phone_with_grant_for_test(
        &limited_phone.id,
        &limited_phone.noise_pub,
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:operate".into()],
    );
    let mut ws_limited = open_phone_ws(&tx_on, &limited_phone).await;
    assert_eq!(
        read_phone_json(&mut ws_limited).await["type"],
        "phone_hello"
    );
    assert_eq!(
        read_phone_json(&mut ws_limited).await["type"],
        "computer_use_state"
    );
    send_phone_json(
        &mut ws_limited,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-no-read",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let err_limited = read_phone_json(&mut ws_limited).await;
    assert_eq!(err_limited["type"], "error");
    assert_eq!(err_limited["code"], "not_authorized");
    drop(ws_limited);

    // 4. Live single-phone revocation (`phones.remove`) closes an active live-view stream immediately.
    let revocable = ServiceClient {
        id: "eeeeeeeeeeeeeeeeeeeeeeeeee".into(),
        noise_pub: "ZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWU".into(),
        account_verified: false,
    };
    phones.add_phone_for_test(&revocable.id, &revocable.noise_pub);
    port.private_mode.store(false, Ordering::Release);
    browser_hub.notify_state_change();
    let mut ws_rev = open_phone_ws(&tx_on, &revocable).await;
    assert_eq!(read_phone_json(&mut ws_rev).await["type"], "phone_hello");
    assert_eq!(
        read_phone_json(&mut ws_rev).await["type"],
        "computer_use_state"
    );
    send_phone_json(
        &mut ws_rev,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-rev",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    assert_eq!(read_phone_json(&mut ws_rev).await["type"], "preview_frame");
    phones
        .remove(std::slice::from_ref(&revocable.id))
        .await
        .expect("remove phone");
    let rev_closed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match ws_rev.next().await {
                None
                | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))
                | Some(Err(_)) => return true,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await;
    assert_eq!(
        rev_closed,
        Ok(true),
        "expected stream close after live Phones::remove"
    );

    // 5. PhoneGate revocation closes the remaining live-view stream immediately.
    gate.close_all();
    let closed = tokio::time::timeout(Duration::from_secs(3), ws_on.next()).await;
    assert!(
        matches!(
            closed,
            Ok(None)
                | Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))))
                | Ok(Some(Err(_)))
        ),
        "expected stream close after PhoneGate close, got {closed:?}"
    );

    task_on.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn phone_live_view_takeover_and_input_enforces_switch_operate_scope_and_revocation_release() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn goat2_host::store::ThreadStore> =
        Arc::new(goat2_host::store::LaneAStore::open(dir.path()).unwrap().0);
    let port = FakeBrowserLivePort::new();
    let browser_hub = BrowserLiveFramesHub::new(port.clone());
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.browser_preview_frames = Some(browser_hub.clone());
    let host = Arc::new(
        goat2_host::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            goat2_host::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    host.set_machine(
        serde_json::from_value(json!({"nodeId": "host-env-2", "name": "Host 2"})).unwrap(),
    );

    let phones = Arc::new(Phones::in_memory());
    let phone1 = ServiceClient {
        id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
        account_verified: false,
    };
    let phone2 = ServiceClient {
        id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        noise_pub: "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI".into(),
        account_verified: false,
    };
    let readonly_phone = ServiceClient {
        id: "ffffffffffffffffffffffffff".into(),
        noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".into(),
        account_verified: false,
    };
    phones.add_phone_for_test(&phone1.id, &phone1.noise_pub);
    phones.add_phone_for_test(&phone2.id, &phone2.noise_pub);
    phones.add_phone_with_grant_for_test(
        &readonly_phone.id,
        &readonly_phone.noise_pub,
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:read".into()],
    );
    let gate = PhoneGate::new();

    // 1. Switch OFF refuses live_view_take_control and omits live_view_control capability.
    let router_off = phone_router_with_services_and_live_view(
        host.clone(),
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
        PhoneServices::default(),
        false,
    );
    let (tx_off, rx_off) = mpsc::channel(8);
    let task_off = tokio::spawn(serve_phones(rx_off, router_off));
    let mut ws_off = open_phone_ws(&tx_off, &phone1).await;
    let hello_off = read_phone_json(&mut ws_off).await;
    assert!(
        !hello_off["hello"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "live_view_control")
    );
    let _ = read_phone_json(&mut ws_off).await;
    send_phone_json(
        &mut ws_off,
        json!({
            "type": "live_view_take_control",
            "reqId": "r-off",
            "clientRequestId": "c-off",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let err_off = read_phone_json(&mut ws_off).await;
    assert_eq!(err_off["type"], "error");
    assert_eq!(err_off["code"], "not_authorized");
    drop(ws_off);
    task_off.abort();

    // 2. Switch ON: read-only phone refused operate frames; phone1 takes exclusive control,
    //    phone2 sees anotherViewer and cannot inject input, live revocation releases lease.
    let router_on = phone_router_with_services_and_live_view(
        host.clone(),
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
        PhoneServices::default(),
        true,
    );
    let (tx_on, rx_on) = mpsc::channel(8);
    let task_on = tokio::spawn(serve_phones(rx_on, router_on));

    let mut ws_ro = open_phone_ws(&tx_on, &readonly_phone).await;
    let _ = read_phone_json(&mut ws_ro).await;
    let _ = read_phone_json(&mut ws_ro).await;
    send_phone_json(
        &mut ws_ro,
        json!({
            "type": "live_view_take_control",
            "reqId": "r-ro",
            "clientRequestId": "c-ro",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let err_ro = read_phone_json(&mut ws_ro).await;
    assert_eq!(err_ro["code"], "not_authorized");
    drop(ws_ro);

    let mut ws1 = open_phone_ws(&tx_on, &phone1).await;
    let hello1 = read_phone_json(&mut ws1).await;
    assert!(
        hello1["hello"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "live_view_control")
    );
    let _ = read_phone_json(&mut ws1).await;

    // Input before taking control -> not_in_control.
    send_phone_json(
        &mut ws1,
        json!({
            "type": "live_view_input",
            "reqId": "r-pre",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1",
            "event": { "type": "probe", "x": 10, "y": 20 }
        }),
    )
    .await;
    let pre = read_phone_json(&mut ws1).await;
    assert_eq!(pre["ok"], false);
    assert_eq!(pre["error"]["reason"], "not_in_control");

    // Phone 1 takes control -> controller=you + viewport dims.
    send_phone_json(
        &mut ws1,
        json!({
            "type": "live_view_take_control",
            "reqId": "r-take1",
            "clientRequestId": "c-take1",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let take1 = read_phone_json(&mut ws1).await;
    assert_eq!(take1["ok"], true, "{take1}");
    assert_eq!(take1["value"]["liveViewControl"]["controller"], "you");
    assert_eq!(take1["value"]["liveViewControl"]["viewportWidth"], 1280);
    assert!(browser_hub.is_human_takeover(&ThreadId::new("t-1"), "tab-1"));

    // Phone 1 probe input succeeds; dangerous Meta+Q is blocked fail-closed.
    send_phone_json(
        &mut ws1,
        json!({
            "type": "live_view_input",
            "reqId": "r-probe1",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1",
            "event": { "type": "probe", "x": 40, "y": 50 }
        }),
    )
    .await;
    let probe1 = read_phone_json(&mut ws1).await;
    assert_eq!(probe1["ok"], true);
    assert_eq!(probe1["value"]["liveViewInput"]["editable"], true);

    send_phone_json(
        &mut ws1,
        json!({
            "type": "live_view_input",
            "reqId": "r-badkey",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1",
            "event": { "type": "key", "action": "down", "key": "q", "code": "KeyQ", "modifiers": 4 }
        }),
    )
    .await;
    let badkey = read_phone_json(&mut ws1).await;
    assert_eq!(badkey["ok"], false);
    assert_eq!(badkey["error"]["reason"], "invalid_request");

    // Phone 2 sees anotherViewer and cannot inject input.
    let mut ws2 = open_phone_ws(&tx_on, &phone2).await;
    let _ = read_phone_json(&mut ws2).await;
    let _ = read_phone_json(&mut ws2).await;
    send_phone_json(
        &mut ws2,
        json!({
            "type": "live_view_take_control",
            "reqId": "r-take2",
            "clientRequestId": "c-take2",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let take2 = read_phone_json(&mut ws2).await;
    assert_eq!(take2["ok"], true);
    assert_eq!(
        take2["value"]["liveViewControl"]["controller"],
        "anotherViewer"
    );

    // Revoking phone 1 mid-control closes its WS AND auto-releases human takeover + calls HumanReleaseControl.
    phones
        .remove(std::slice::from_ref(&phone1.id))
        .await
        .expect("revoke phone1");
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(_)) = ws1.next().await {}
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !browser_hub.is_human_takeover(&ThreadId::new("t-1"), "tab-1"),
        "revoking controlling phone must immediately clear human takeover lease"
    );
    assert!(
        port.ops.lock().unwrap().iter().any(|op| op == "release"),
        "revoking controlling phone must send HumanReleaseControl cleanup"
    );

    drop(ws2);
    task_on.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn phone_live_view_follows_the_owners_remote_live_access() {
    use goat2_contracts::LiveAccessMode;
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn goat2_host::store::ThreadStore> =
        Arc::new(goat2_host::store::LaneAStore::open(dir.path()).unwrap().0);
    let port = FakeBrowserLivePort::new();
    let browser_hub = BrowserLiveFramesHub::new(port.clone());
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.browser_preview_frames = Some(browser_hub.clone());
    let host = Arc::new(
        goat2_host::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            goat2_host::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    host.set_machine(
        serde_json::from_value(json!({"nodeId": "host-env-3", "name": "Host 3"})).unwrap(),
    );
    let phones = Arc::new(Phones::in_memory());
    let phone = ServiceClient {
        id: "cccccccccccccccccccccccccc".into(),
        noise_pub: "Y2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2M".into(),
        account_verified: false,
    };
    phones.add_phone_for_test(&phone.id, &phone.noise_pub);
    let router = phone_router_with_services_and_live_view(
        host.clone(),
        phones.clone(),
        PhoneGate::new(),
        WsOptions::default(),
        PhoneServices::default(),
        true,
    );
    let (tx, rx) = mpsc::channel(8);
    let task = tokio::spawn(serve_phones(rx, router));
    let mut ws = open_phone_ws(&tx, &phone).await;
    let hello = read_phone_json(&mut ws).await;
    assert!(
        hello["hello"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == goat2_contracts::LIVE_ACCESS_CAPABILITY),
        "{hello}"
    );
    let _ = read_phone_json(&mut ws).await;
    let take = json!({
        "type": "live_view_take_control",
        "reqId": "take",
        "clientRequestId": "c-take",
        "threadId": "t-1",
        "surface": "browser",
        "tabId": "tab-1"
    });
    send_phone_json(&mut ws, take.clone()).await;
    let took = read_phone_json(&mut ws).await;
    assert_eq!(took["ok"], true, "{took}");
    assert!(browser_hub.is_human_takeover(&ThreadId::new("t-1"), "tab-1"));

    // The owner lowers browser to view: the phone's lease ends inside that settings write.
    host.settings_store()
        .update(|s| s.remote_live_access.browser = LiveAccessMode::View)
        .unwrap();
    assert!(
        !browser_hub.is_human_takeover(&ThreadId::new("t-1"), "tab-1"),
        "lowering ends the takeover at once"
    );
    for (req, frame) in [
        ("take-again", take.clone()),
        (
            "input",
            json!({
                "type": "live_view_input",
                "reqId": "input",
                "threadId": "t-1",
                "surface": "browser",
                "tabId": "tab-1",
                "event": { "type": "probe", "x": 1, "y": 1 }
            }),
        ),
    ] {
        let mut frame = frame;
        frame["reqId"] = json!(req);
        send_phone_json(&mut ws, frame).await;
        let answer = loop {
            let v = read_phone_json(&mut ws).await;
            if v["reqId"] == req {
                break v;
            }
        };
        assert_eq!(answer["ok"], false, "{answer}");
        assert_eq!(
            answer["error"]["reason"], "live_access_view_only",
            "{answer}"
        );
    }

    // Off: no picture either.
    host.settings_store()
        .update(|s| s.remote_live_access.browser = LiveAccessMode::Off)
        .unwrap();
    send_phone_json(
        &mut ws,
        json!({"type": "subscribe_preview_frames", "subId": "p-off", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
    )
    .await;
    let refused = loop {
        let v = read_phone_json(&mut ws).await;
        if v["subId"] == "p-off" {
            break v;
        }
    };
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "live_access_off", "{refused}");
    drop(ws);
    task.abort();
    host.shutdown().await;
}
