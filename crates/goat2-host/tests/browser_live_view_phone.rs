//! Owner decision 2026-12-16: the owner's paired phone, in the default live-view mode, watches an
//! agent's browser tab as it is and drives it (take control, tap, type, Korean text), so a Naver or
//! Google sign-in and Gmail work from the phone too. Desktop (computer use) control stays opt-in and
//! URL navigation stays off for paired phones (Rule 6).

use goat2_host_testkit as _;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
};
use goat2_host::phones::Phones;
use goat2_host::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
use goat2_host::screen::relay::TabSend;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{PeerIo, peer_io};
use goat2_host::ws::phone::{
    MobileLiveView, PhoneGate, PhoneServices, phone_router_with_services_and_mode, serve_phones,
};
use goat2_mesh::pen::ServiceClient;
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Answers frames and the person's control ops, recording what reached the browser.
#[derive(Default)]
struct OwnerBrowser {
    ops: Mutex<Vec<String>>,
}

fn ok(value: Value) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: None,
        value: ScreenRelayValue::new(value),
        receipt: None,
        truncated: false,
    })
}

#[async_trait::async_trait]
impl BrowserLiveFramePort for OwnerBrowser {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("goat2-local:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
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
                ok(json!({"viewportWidth": 390, "viewportHeight": 844}))
            }
            ScreenTabRequest::HumanReleaseControl { .. } => {
                self.ops.lock().unwrap().push("release".into());
                ok(json!({}))
            }
            ScreenTabRequest::HumanInput { event, .. } => {
                self.ops
                    .lock()
                    .unwrap()
                    .push(format!("input:{}", serde_json::to_string(&event).unwrap()));
                ok(json!({}))
            }
            _ => ok(json!({
                "mimeType": "image/jpeg",
                "base64": base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9]),
                "width": 390,
                "height": 844,
                "capturedAt": 1_700_000_000_000u64
            })),
        }
    }
}

type PhoneWs = tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>;

async fn read_json(ws: &mut PhoneWs) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("phone ws read timeout")
        .expect("phone ws open")
        .expect("phone ws ok");
    serde_json::from_str(msg.to_text().expect("text frame")).expect("json")
}

async fn send_json(ws: &mut PhoneWs, value: Value) {
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        value.to_string().into(),
    ))
    .await
    .unwrap();
}

/// The command result for `req_id`, skipping frames and pushes in between.
async fn result(ws: &mut PhoneWs, req_id: &str) -> Value {
    for _ in 0..32 {
        let msg = read_json(ws).await;
        if msg["reqId"] == req_id {
            return msg;
        }
    }
    panic!("no answer to {req_id}");
}

#[tokio::test]
async fn a_default_mode_phone_watches_and_drives_the_owners_browser_tab() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn goat2_host::store::ThreadStore> =
        Arc::new(goat2_host::store::LaneAStore::open(dir.path()).unwrap().0);
    let port = Arc::new(OwnerBrowser::default());
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.browser_preview_frames = Some(BrowserLiveFramesHub::new(port.clone()));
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
        serde_json::from_value(json!({"nodeId": "host-env-p", "name": "Host P"})).unwrap(),
    );
    let phones = Arc::new(Phones::in_memory());
    let phone = ServiceClient {
        id: "eeeeeeeeeeeeeeeeeeeeeeeeee".into(),
        noise_pub: "ZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWVlZWU".into(),
        account_verified: false,
    };
    phones.add_phone_for_test(&phone.id, &phone.noise_pub);
    let router = phone_router_with_services_and_mode(
        host.clone(),
        phones.clone(),
        PhoneGate::new(),
        WsOptions::default(),
        PhoneServices::default(),
        // The default when GOAT2_MOBILE_LIVE_VIEW is unset.
        MobileLiveView::parse(None),
    );
    let (streams, rx) = mpsc::channel::<(PeerIo, ServiceClient)>(8);
    let task = tokio::spawn(serve_phones(rx, router));
    let (client_io, server_io) = tokio::io::duplex(1 << 16);
    streams
        .send((peer_io(Vec::new(), server_io), phone.clone()))
        .await
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async("ws://pen.invalid/ws", client_io)
        .await
        .expect("phone ws handshake");
    let hello = read_json(&mut ws).await;
    let caps = hello["hello"]["capabilities"].as_array().unwrap().clone();
    for cap in ["browser_preview_frames", "live_view_control"] {
        assert!(caps.iter().any(|c| c == cap), "{cap}: {caps:?}");
    }
    assert!(
        !caps.iter().any(|c| c == "desktop_live_view_control"),
        "{caps:?}"
    );

    send_json(
        &mut ws,
        json!({"type": "subscribe_preview_frames", "subId": "pf", "threadId": "t-1", "surface": "browser", "tabId": "tab-1", "maxWidth": 720, "frameIntervalMs": 100}),
    )
    .await;
    let mut framed = false;
    for _ in 0..8 {
        let msg = read_json(&mut ws).await;
        if msg["type"] == "preview_frame" && msg["event"]["type"] == "frame" {
            framed = true;
            break;
        }
    }
    assert!(framed, "the phone watches the tab");

    send_json(
        &mut ws,
        json!({"type": "live_view_take_control", "reqId": "take", "clientRequestId": "c-take", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
    )
    .await;
    let taken = result(&mut ws, "take").await;
    assert_eq!(taken["ok"], true, "{taken}");
    assert_eq!(taken["value"]["liveViewControl"]["controller"], "you");

    // Tap the email field, type, then Korean text from the IME.
    for (req, event) in [
        (
            "tap-down",
            json!({"type": "mouse", "action": "down", "x": 100, "y": 200, "button": "left", "buttons": 1, "clickCount": 1, "modifiers": 0}),
        ),
        (
            "tap-up",
            json!({"type": "mouse", "action": "up", "x": 100, "y": 200, "button": "left", "buttons": 0, "clickCount": 1, "modifiers": 0}),
        ),
        ("type", json!({"type": "text", "text": "owner@example.com"})),
        ("korean", json!({"type": "text", "text": "김병준"})),
    ] {
        send_json(
            &mut ws,
            json!({"type": "live_view_input", "reqId": req, "threadId": "t-1", "surface": "browser", "tabId": "tab-1", "event": event}),
        )
        .await;
        let answered = result(&mut ws, req).await;
        assert_eq!(answered["ok"], true, "{req}: {answered}");
    }
    let ops = port.ops.lock().unwrap().clone();
    assert_eq!(ops.first().map(String::as_str), Some("take"), "{ops:?}");
    assert!(
        ops.iter().any(|op| op.contains("owner@example.com")),
        "{ops:?}"
    );
    assert!(ops.iter().any(|op| op.contains("김병준")), "{ops:?}");

    // The phone gives control back: the browser lets go of everything the person held.
    send_json(
        &mut ws,
        json!({"type": "live_view_release_control", "reqId": "release", "clientRequestId": "c-release", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
    )
    .await;
    let released = result(&mut ws, "release").await;
    assert_eq!(released["ok"], true, "{released}");
    assert_eq!(
        port.ops.lock().unwrap().last().map(String::as_str),
        Some("release")
    );

    // Desktop (computer use) control stays opt-in.
    send_json(
        &mut ws,
        json!({"type": "live_view_take_control", "reqId": "take-desktop", "clientRequestId": "c-td", "threadId": "t-1", "surface": "desktop"}),
    )
    .await;
    let mut refused = Value::Null;
    for _ in 0..32 {
        let msg = read_json(&mut ws).await;
        // Preview frames of the still-open subscription keep arriving in between.
        if msg["type"] != "preview_frame" {
            refused = msg;
            break;
        }
    }
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "not_authorized", "{refused}");
    drop(ws);
    task.abort();
}
