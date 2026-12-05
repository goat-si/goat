//! Integration tests for paired-phone browser live view (`subscribe_preview_frames` with
//! `surface: "browser"`) gated behind `PhoneServices.mobile_live_view`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
        _request: ScreenTabRequest,
        _deadline: tokio::time::Instant,
    ) -> TabSend {
        if self.private_mode.load(Ordering::Acquire) {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::RedactionRefused,
                receipt: None,
            });
        }
        let jpeg_b64 =
            base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9]);
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg",
                "base64": jpeg_b64,
                "width": 720,
                "height": 450,
                "capturedAt": 4242
            })),
            receipt: None,
            truncated: false,
        })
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
    let port = Arc::new(FakeBrowserLivePort {
        private_mode: AtomicBool::new(false),
    });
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
