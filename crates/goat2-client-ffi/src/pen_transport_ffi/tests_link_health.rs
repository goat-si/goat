//! `client-ping/1` on one socket, and what the socket reports about itself.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_client_core::domains::terminal::TERMINAL_WS_BINARY_CAP;
use goat2_contracts::{CLIENT_PING_CAP, CLIENT_WS_ZSTD_CAP};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::lifecycle::run_active_ws_session;
use super::link_health::HostPings;
use super::manager::SocketSlot;
use super::progress::CountingIo;
use super::{
    PenCloseEvent, PenListenerError, PenPathKind, PenSocketListener, PenTransportConfig,
    PenTransportError, PenTransportManager, Z1Processor,
};
use crate::supervisor_ffi::FfiLinkPhase;

#[derive(Default)]
struct Texts(Mutex<Vec<String>>);

impl PenSocketListener for Texts {
    fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, text: String) -> Result<(), PenListenerError> {
        self.0.lock().expect("texts").push(text);
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_close(&self, _: PenCloseEvent) -> Result<(), PenListenerError> {
        Ok(())
    }
}

struct Open {
    manager: Arc<PenTransportManager>,
    _slot: Arc<SocketSlot>,
    host: DuplexStream,
    seen: Arc<Texts>,
}

/// An open socket whose session runs, and the host's end of it.
async fn open() -> Open {
    let manager = PenTransportManager::with_binary_processor(
        PenTransportConfig::default(),
        Arc::new(Z1Processor),
    )
    .expect("manager");
    let seen = Arc::new(Texts::default());
    let listener = Arc::clone(&seen) as Arc<dyn PenSocketListener>;
    let slot = manager.insert_test_active_slot_with_listener("s", false, listener);
    slot.inbound.opened(None);
    let (phone, host) = tokio::io::duplex(1024 * 1024);
    let io = CountingIo::new(phone, Arc::clone(&slot.inbound));
    let ws = WebSocketStream::from_raw_socket(io, Role::Client, None).await;
    tokio::spawn(run_active_ws_session(
        manager.debug_inner(),
        Arc::clone(&slot),
        ws,
        None,
    ));
    Open {
        manager,
        _slot: slot,
        host,
        seen,
    }
}

impl Open {
    /// Sends one text frame and waits until the app got it.
    async fn say(&mut self, frame: Value) {
        let text = frame.to_string();
        let mut raw = vec![0x81, 127];
        raw.extend_from_slice(&(text.len() as u64).to_be_bytes());
        raw.extend_from_slice(text.as_bytes());
        self.host.write_all(&raw).await.expect("write");
        let delivered = async {
            while !self.seen.0.lock().expect("texts").contains(&text) {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), delivered)
            .await
            .expect("the app got the frame");
    }

    fn offer(&self, terminal: bool) {
        self.manager
            .offer_transport_capabilities_with_ping(
                "s".into(),
                "r".into(),
                false,
                false,
                terminal,
                true,
            )
            .expect("offer");
    }
}

#[tokio::test]
async fn a_ping_needs_the_grant_and_its_answer_is_measured_by_id() {
    let mut s = open().await;
    let refused = s.manager.send_client_ping("s".into());
    assert!(matches!(
        refused,
        Err(PenTransportError::NotNegotiated { .. })
    ));
    s.offer(true);
    s.say(json!({"type": "transport_negotiated", "reqId": "r", "granted": [TERMINAL_WS_BINARY_CAP, CLIENT_PING_CAP]}))
        .await;
    assert!(s.manager.is_client_ping_granted("s".into()));
    assert!(s.manager.is_terminal_binary_granted("s".into()));
    assert_eq!(s.manager.send_client_ping("s".into()), Ok(1));
    assert_eq!(s.manager.send_client_ping("s".into()), Ok(2));
    let health = |s: &Open| s.manager.socket_link_health("s".into()).expect("open");
    // An answer nobody asked for is delivered and measures nothing.
    s.say(json!({"type": "client_pong", "id": 9, "clientTsMs": 0, "hostTsMs": 0}))
        .await;
    assert_eq!(health(&s).host_last_rtt_ms, None);
    s.say(json!({"type": "client_pong", "id": 1, "clientTsMs": 0, "hostTsMs": 0}))
        .await;
    let now = health(&s);
    assert!(now.host_last_rtt_ms.is_some() && now.host_smoothed_rtt_ms.is_some());
    assert_eq!(
        (now.phase, now.show_slow_notice),
        (FfiLinkPhase::Connected, false)
    );
    assert_eq!(s.manager.socket_link_health("other".into()), None);
}

#[tokio::test]
async fn a_host_that_does_not_know_the_ping_grants_the_rest() {
    let mut s = open().await;
    s.offer(true);
    s.say(
        json!({"type": "transport_negotiated", "reqId": "r", "granted": [TERMINAL_WS_BINARY_CAP]}),
    )
    .await;
    assert!(s.manager.is_terminal_binary_granted("s".into()));
    assert!(!s.manager.is_client_ping_granted("s".into()));
    assert!(s.manager.send_client_ping("s".into()).is_err());
}

#[test]
fn the_offer_without_a_ping_keeps_its_fields() {
    let offer = |ping: Option<bool>| {
        let manager = PenTransportManager::with_binary_processor(
            PenTransportConfig::default(),
            Arc::new(Z1Processor),
        )
        .expect("manager");
        manager.insert_test_active_slot("s", false);
        match ping {
            None => manager.offer_transport_capabilities("s".into(), "r".into(), true, false, true),
            Some(ping) => manager.offer_transport_capabilities_with_ping(
                "s".into(),
                "r".into(),
                true,
                false,
                true,
                ping,
            ),
        }
        .expect("offer");
        let text = manager.drain_test_outbound_text("s").remove(0);
        // The order of an object's keys depends on the serde_json features of the whole build.
        serde_json::from_str::<serde_json::Value>(&text).expect("json")
    };
    let mut expected = json!({
        "type": "transport_negotiate",
        "reqId": "r",
        "offer": ["client_ws.zstd/1", "dict:09b78446ef28d6cc", "terminal_ws.binary/1"],
    });
    assert_eq!(offer(None), expected);
    assert_eq!(offer(Some(false)), expected);
    expected["offer"]
        .as_array_mut()
        .expect("offer")
        .push(json!("client-ping/1"));
    assert_eq!(offer(Some(true)), expected);
}

#[tokio::test]
async fn the_offer_of_a_managed_socket_grants_compression_and_the_ping() {
    let mut s = open().await;
    s.manager
        .offer_for_managed_socket("s", "r".into(), false)
        .expect("offer");
    s.say(json!({"type": "transport_negotiated", "reqId": "r", "granted": [CLIENT_WS_ZSTD_CAP, CLIENT_PING_CAP]}))
        .await;
    assert!(s.manager.is_client_ping_granted("s".into()));
    assert_eq!(
        s.manager.compression("s".into()),
        Some(super::PenCompression::Granted)
    );
}

#[test]
fn an_answer_drops_the_older_pings_and_the_list_stays_short() {
    let mut pings = HostPings::default();
    for now_ms in 0..20 {
        assert_eq!(pings.sent(now_ms), now_ms as u32 + 1);
    }
    assert_eq!(pings.waiting(), 8);
    pings.answered(1, 100);
    assert_eq!(
        (pings.waiting(), pings.last_rtt_ms()),
        (8, None),
        "forgotten"
    );
    pings.answered(19, 118);
    assert_eq!((pings.waiting(), pings.last_rtt_ms()), (1, Some(100)));
}
