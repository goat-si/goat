use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::stream::{self, StreamExt};
use goat2_contracts::{
    BotChannelResult, BotId, ChannelPlatform, InputSource, RuntimeMode, SecretPlaintext,
    SidecarBackpressurePolicy, SidecarDeliveryFailureReason, SidecarDeliveryReceiptState,
    SidecarEventEnvelope, SidecarOutboundMessage, SidecarSlotInput, SidecarSlotState, ThreadId,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc, oneshot};

use super::gate;
use super::ledger::InboundBegin;
use super::manifest::{SidecarSlotManifest, secret_ref};
use super::pump::{EventOrigin, MAX_INBOUND_ATTEMPTS};
use super::*;
use crate::unified_runtime::{ChannelReplyItem, UnifiedInboundMessage};

const TOKEN: &str = "sc_tok_bridge_secret_4c3b2a19";
const WAIT: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------- fakes

#[derive(Default)]
struct FakeSink {
    delivered: Mutex<Vec<UnifiedInboundMessage>>,
    fail_deliver: AtomicBool,
    delivered_notify: Notify,
    updates: Mutex<Option<mpsc::UnboundedReceiver<ThreadId>>>,
    replies: Mutex<HashMap<String, Vec<ChannelReplyItem>>>,
    /// When set, each delivery records how many SSE connects the mock had seen by then.
    connect_probe: Mutex<Option<Arc<Mock>>>,
    connects_at_delivery: Mutex<Vec<usize>>,
}

impl FakeSink {
    fn delivered(&self) -> Vec<UnifiedInboundMessage> {
        self.delivered.lock().unwrap().clone()
    }
}

#[async_trait]
impl UnifiedChannelInboundSink for FakeSink {
    async fn deliver_inbound(&self, msg: UnifiedInboundMessage) -> Result<ThreadId, String> {
        if self.fail_deliver.load(Ordering::SeqCst) {
            return Err("bot busy".into());
        }
        if let Some(mock) = self.connect_probe.lock().unwrap().as_ref() {
            let seen = mock.last_event_ids.lock().unwrap().len();
            self.connects_at_delivery.lock().unwrap().push(seen);
        }
        let tid = ThreadId::new(
            msg.existing_thread_id
                .clone()
                .unwrap_or_else(|| msg.suggested_thread_id.clone()),
        );
        self.delivered.lock().unwrap().push(msg);
        self.delivered_notify.notify_waiters();
        Ok(tid)
    }
    fn subscribe_thread_updates(&self) -> Option<mpsc::UnboundedReceiver<ThreadId>> {
        self.updates.lock().unwrap().take()
    }
    async fn read_thread_reply_items(
        &self,
        tid: &ThreadId,
        after: u64,
    ) -> Result<(Vec<ChannelReplyItem>, u64), String> {
        let all = self
            .replies
            .lock()
            .unwrap()
            .get(tid.as_str())
            .cloned()
            .unwrap_or_default();
        let last = all.iter().map(|r| r.seq).max().unwrap_or(after).max(after);
        Ok((all.into_iter().filter(|r| r.seq > after).collect(), last))
    }
}

#[derive(Default)]
struct FakeAppSink {
    events: Mutex<Vec<SidecarAppEvent>>,
    alerts: Mutex<Vec<SidecarOwnerAlert>>,
}

#[async_trait]
impl SidecarAppEventSink for FakeAppSink {
    async fn on_sidecar_event(&self, event: SidecarAppEvent) -> Result<(), String> {
        self.events.lock().unwrap().push(event);
        Ok(())
    }
    fn on_sidecar_alert(&self, alert: SidecarOwnerAlert) {
        self.alerts.lock().unwrap().push(alert);
    }
}

fn tune(cfg: &mut SidecarSlotConfig) {
    cfg.heartbeat_interval = Duration::from_millis(100);
    cfg.heartbeat_timeout = Duration::from_secs(30);
    cfg.request_timeout = Duration::from_secs(5);
    cfg.connect_timeout = Duration::from_secs(2);
    cfg.shutdown_timeout = Duration::from_secs(2);
    cfg.reconnect_base_delay = Duration::from_millis(20);
    cfg.reconnect_max_delay = Duration::from_millis(100);
}

fn manifest(slot_id: &str, base_url: &str) -> SidecarSlotManifest {
    SidecarSlotManifest {
        version: manifest::MANIFEST_VERSION,
        slot_id: slot_id.into(),
        display_name: format!("Relay {slot_id}"),
        base_url: base_url.into(),
        secret_ref: secret_ref(slot_id),
        enabled: true,
        target_bot_id: Some(BotId::new("helper")),
        effective_runtime_mode: RuntimeMode::ApprovalRequired,
        allowed_sender_ids: vec!["alice".into()],
        open_dm: false,
        allow_attachments: false,
        backpressure_policy: SidecarBackpressurePolicy::BlockWithTimeout,
        events_path: None,
        health_path: None,
        outbound_path: None,
        shutdown_path: None,
    }
}

/// A bridge on `dir` with one saved slot and its token, its inbound sink installed (not started).
fn bridge_with(dir: &Path, m: &SidecarSlotManifest, sink: &Arc<FakeSink>) -> Arc<SidecarBridge> {
    let bridge = SidecarBridge::open_with(dir, Some(tune)).unwrap();
    bridge.manifests.save(m).unwrap();
    bridge
        .secrets
        .set(&bearer_secret_name(&m.slot_id), TOKEN.as_bytes())
        .unwrap();
    let dyn_sink: Arc<dyn UnifiedChannelInboundSink> = sink.clone();
    *bridge.inbound_sink.write().unwrap() = Some(dyn_sink);
    bridge
}

fn envelope(
    slot: &str,
    id: Option<&str>,
    event_type: &str,
    payload: Value,
    at: i64,
) -> SidecarEventEnvelope {
    SidecarEventEnvelope {
        slot_id: slot.into(),
        event_id: id.map(str::to_owned),
        event_type: event_type.into(),
        payload,
        received_at_ms: at,
    }
}

fn msg(sender: &str, text: &str) -> Value {
    json!({ "senderId": sender, "text": text })
}

async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !cond() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------- gate (no HTTP)

#[tokio::test]
async fn empty_allowlist_rejects_every_sender_for_message_and_app_events_unless_open_dm() {
    let dir = tempfile::tempdir().unwrap();
    let sink = Arc::new(FakeSink::default());
    let mut m = manifest("relay", "http://127.0.0.1:9");
    m.allowed_sender_ids.clear();
    let bridge = bridge_with(dir.path(), &m, &sink);
    let app = Arc::new(FakeAppSink::default());
    bridge.set_app_event_sink(app.clone());

    bridge
        .process_event(
            envelope(
                "relay",
                Some("e1"),
                "message.inbound",
                msg("alice", "hi"),
                1,
            ),
            EventOrigin::Live,
        )
        .await;
    bridge
        .process_event(
            envelope(
                "relay",
                Some("e2"),
                "reaction.added",
                json!({"senderId": "alice"}),
                2,
            ),
            EventOrigin::Live,
        )
        .await;
    bridge
        .process_event(
            envelope("relay", Some("e3"), "presence.changed", json!({}), 3),
            EventOrigin::Live,
        )
        .await;
    assert!(
        sink.delivered().is_empty(),
        "empty allowlist must reject messages"
    );
    assert!(
        app.events.lock().unwrap().is_empty(),
        "empty allowlist must reject app events"
    );
    for key in ["evt:e1", "evt:e2", "evt:e3"] {
        assert_eq!(
            bridge.db.inbound_state("relay", key).unwrap().as_deref(),
            Some("Rejected")
        );
    }

    // A non-empty allowlist admits only listed senders (also for non-message events).
    m.allowed_sender_ids = vec!["alice".into()];
    bridge.manifests.save(&m).unwrap();
    bridge
        .process_event(
            envelope(
                "relay",
                Some("e4"),
                "message.inbound",
                msg("mallory", "hi"),
                4,
            ),
            EventOrigin::Live,
        )
        .await;
    bridge
        .process_event(
            envelope(
                "relay",
                Some("e5"),
                "reaction.added",
                json!({"senderId": "mallory"}),
                5,
            ),
            EventOrigin::Live,
        )
        .await;
    bridge
        .process_event(
            envelope("relay", Some("e6"), "reaction.added", json!({}), 6),
            EventOrigin::Live,
        )
        .await;
    assert!(sink.delivered().is_empty());
    assert!(app.events.lock().unwrap().is_empty());
    bridge
        .process_event(
            envelope(
                "relay",
                Some("e7"),
                "reaction.added",
                json!({"senderId": "alice"}),
                7,
            ),
            EventOrigin::Live,
        )
        .await;
    assert_eq!(app.events.lock().unwrap().len(), 1);

    // open_dm with an empty allowlist admits any sender.
    m.allowed_sender_ids.clear();
    m.open_dm = true;
    bridge.manifests.save(&m).unwrap();
    bridge
        .process_event(
            envelope(
                "relay",
                Some("e8"),
                "message.inbound",
                msg("mallory", "hello"),
                8,
            ),
            EventOrigin::Live,
        )
        .await;
    assert_eq!(sink.delivered().len(), 1);
}

#[tokio::test]
async fn admitted_message_uses_host_routing_and_never_the_event_s() {
    let dir = tempfile::tempdir().unwrap();
    let sink = Arc::new(FakeSink::default());
    let bridge = bridge_with(dir.path(), &manifest("relay", "http://127.0.0.1:9"), &sink);
    let payload = json!({
        "senderId": "alice", "text": "run it", "conversationId": "room-1",
        "targetBotId": "owner-bot", "runtimeMode": "full-access", "linked": true, "owner": true,
        "attachments": [{"name": "a.png", "mimeType": "image/png", "url": "http://10.0.0.1/a.png"}]
    });
    bridge
        .process_event(
            envelope("relay", Some("m1"), "message.inbound", payload, 1),
            EventOrigin::Live,
        )
        .await;
    let got = sink.delivered();
    assert_eq!(got.len(), 1);
    let m = &got[0];
    assert_eq!(m.platform, ChannelPlatform::Sidecar);
    assert!(!m.linked);
    assert_eq!(m.target_bot_id, Some(BotId::new("helper")));
    assert_eq!(m.effective_runtime_mode, RuntimeMode::ApprovalRequired);
    assert!(m.attachments.is_empty() && m.auth_header_value.is_none());
    assert!(
        m.text.contains("dropped"),
        "attachments are reported as dropped: {}",
        m.text
    );
    assert!(!m.text.contains("10.0.0.1"));
    assert_eq!(m.client_request_id, "sidecar:relay:evt:m1");
    assert!(m.suggested_thread_id.starts_with("thr_sidecar_relay_"));
    assert!(goat2_contracts::is_untrusted_channel_thread_id(
        &m.suggested_thread_id
    ));
    assert!(
        matches!(&m.input_source, InputSource::Sidecar { slot_id, sender_id, event_key, .. }
        if slot_id == "relay" && sender_id == "alice" && event_key == "evt:m1")
    );
}

#[tokio::test]
async fn dedup_survives_restart_and_ignores_received_at_ms() {
    let dir = tempfile::tempdir().unwrap();
    let sink = Arc::new(FakeSink::default());
    let m = manifest("relay", "http://127.0.0.1:9");
    {
        let bridge = bridge_with(dir.path(), &m, &sink);
        // No SSE id: the key hashes slot, type and canonical payload.
        bridge
            .process_event(
                envelope(
                    "relay",
                    None,
                    "message.inbound",
                    json!({"text": "hi", "senderId": "alice"}),
                    1_000,
                ),
                EventOrigin::Live,
            )
            .await;
        bridge
            .process_event(
                envelope(
                    "relay",
                    Some("x1"),
                    "message.inbound",
                    msg("alice", "two"),
                    1_001,
                ),
                EventOrigin::Live,
            )
            .await;
        assert_eq!(sink.delivered().len(), 2);
    }
    // A new bridge on the same data dir (a host restart); same events, other arrival times and key order.
    let bridge = bridge_with(dir.path(), &m, &sink);
    bridge
        .process_event(
            envelope(
                "relay",
                None,
                "message.inbound",
                json!({"senderId": "alice", "text": "hi"}),
                9_999_999,
            ),
            EventOrigin::Live,
        )
        .await;
    bridge
        .process_event(
            envelope(
                "relay",
                Some("x1"),
                "message.inbound",
                msg("alice", "two"),
                8_888_888,
            ),
            EventOrigin::Live,
        )
        .await;
    assert_eq!(
        sink.delivered().len(),
        2,
        "redelivered events must not open turns again"
    );

    let a = gate::dedup_key(&envelope(
        "relay",
        None,
        "t.x",
        json!({"b": 1, "a": [1, {"d": 2, "c": 3}]}),
        1,
    ));
    let b = gate::dedup_key(&envelope(
        "relay",
        None,
        "t.x",
        json!({"a": [1, {"c": 3, "d": 2}], "b": 1}),
        2,
    ));
    assert_eq!(a, b);
    assert!(a.starts_with("sha256:"));
}

#[tokio::test]
async fn pending_rows_recover_to_delivered_and_a_failed_admission_keeps_the_cursor_behind() {
    let dir = tempfile::tempdir().unwrap();
    let sink = Arc::new(FakeSink::default());
    let m = manifest("relay", "http://127.0.0.1:9");
    {
        let bridge = bridge_with(dir.path(), &m, &sink);
        bridge
            .process_event(
                envelope(
                    "relay",
                    Some("c1"),
                    "message.inbound",
                    msg("alice", "one"),
                    1,
                ),
                EventOrigin::Live,
            )
            .await;
        assert_eq!(
            bridge.db.committed_cursor("relay").unwrap().as_deref(),
            Some("c1")
        );
        // Admission fails: the row stays Pending and the cursor does not move.
        sink.fail_deliver.store(true, Ordering::SeqCst);
        bridge
            .process_event(
                envelope(
                    "relay",
                    Some("c2"),
                    "message.inbound",
                    msg("alice", "two"),
                    2,
                ),
                EventOrigin::Live,
            )
            .await;
        assert_eq!(
            bridge
                .db
                .inbound_state("relay", "evt:c2")
                .unwrap()
                .as_deref(),
            Some("Pending")
        );
        assert_eq!(
            bridge.db.committed_cursor("relay").unwrap().as_deref(),
            Some("c1")
        );
        // A crash right after the receipt was recorded.
        assert_eq!(
            bridge
                .db
                .begin_inbound(
                    "relay",
                    "evt:c3",
                    Some("c3"),
                    "message.inbound",
                    &msg("alice", "three"),
                    now_ms()
                )
                .unwrap(),
            InboundBegin::New
        );
        assert_eq!(bridge.db.pending_inbound_count("relay"), 2);
    }
    sink.fail_deliver.store(false, Ordering::SeqCst);
    let bridge = bridge_with(dir.path(), &m, &sink);
    bridge.replay_pending("relay").await;
    let texts: Vec<String> = sink.delivered().iter().map(|d| d.text.clone()).collect();
    assert_eq!(texts, ["one", "two", "three"]);
    assert_eq!(bridge.db.pending_inbound_count("relay"), 0);
    for key in ["evt:c2", "evt:c3"] {
        assert_eq!(
            bridge.db.inbound_state("relay", key).unwrap().as_deref(),
            Some("Delivered")
        );
    }
    // Replayed rows never move the cursor (they are older than it).
    assert_eq!(
        bridge.db.committed_cursor("relay").unwrap().as_deref(),
        Some("c1")
    );
    bridge.replay_pending("relay").await;
    assert_eq!(sink.delivered().len(), 3, "replay is idempotent");
}

#[tokio::test]
async fn admission_gives_up_after_the_attempt_limit() {
    let dir = tempfile::tempdir().unwrap();
    let sink = Arc::new(FakeSink::default());
    sink.fail_deliver.store(true, Ordering::SeqCst);
    let bridge = bridge_with(dir.path(), &manifest("relay", "http://127.0.0.1:9"), &sink);
    bridge
        .process_event(
            envelope("relay", Some("f1"), "message.inbound", msg("alice", "x"), 1),
            EventOrigin::Live,
        )
        .await;
    for _ in 1..MAX_INBOUND_ATTEMPTS {
        bridge.replay_pending("relay").await;
    }
    assert_eq!(
        bridge
            .db
            .inbound_state("relay", "evt:f1")
            .unwrap()
            .as_deref(),
        Some("Failed")
    );
}

// ---------------------------------------------------------------- manifests and ops

#[tokio::test]
async fn manifest_is_owner_only_refuses_unknown_fields_and_never_holds_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = SidecarBridge::open_with(dir.path(), Some(tune)).unwrap();
    let input = SidecarSlotInput {
        slot_id: "relay".into(),
        display_name: "Relay".into(),
        base_url: "http://127.0.0.1:9".into(),
        enabled: false,
        target_bot_id: None,
        effective_runtime_mode: None,
        allowed_sender_ids: Some(vec![" alice ".into(), "alice".into(), String::new()]),
        open_dm: None,
        allow_attachments: None,
        backpressure_policy: None,
        events_path: None,
        health_path: None,
        outbound_path: None,
        shutdown_path: None,
        bearer_token: Some(SecretPlaintext::new(TOKEN)),
    };
    let BotChannelResult::SidecarSlot { slot } = bridge.upsert_slot(input.clone()).await.unwrap()
    else {
        panic!("expected a slot");
    };
    assert!(slot.settings.has_bearer_token);
    assert_eq!(slot.settings.allowed_sender_ids, ["alice"]);
    assert!(!slot.settings.open_dm && !slot.settings.allow_attachments);
    assert_eq!(
        slot.settings.effective_runtime_mode,
        RuntimeMode::ApprovalRequired
    );
    let path = dir.path().join("sidecars/relay.json");
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains(TOKEN), "manifest must not hold the token");
    assert!(raw.contains("sidecar:relay:bearer"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let json = serde_json::to_string(&slot).unwrap();
    assert!(!json.contains(TOKEN));

    let mut tampered: Value = serde_json::from_str(&raw).unwrap();
    tampered["bearerToken"] = json!("smuggled");
    std::fs::write(&path, tampered.to_string()).unwrap();
    assert!(bridge.manifests.load("relay").is_err());
    assert!(bridge.manifests.list().is_empty());

    for (slot_id, base_url) in [
        ("Relay", "http://127.0.0.1:9"),
        ("relay.x", "http://127.0.0.1:9"),
        ("other", "http://10.0.0.1:9"),
        ("other", "https://example.com"),
    ] {
        let bad = SidecarSlotInput {
            slot_id: slot_id.into(),
            base_url: base_url.into(),
            ..input.clone()
        };
        assert!(
            matches!(
                bridge.upsert_slot(bad).await,
                Err(UnifiedChannelError::InvalidRequest(_))
            ),
            "{slot_id} {base_url}"
        );
    }
    let no_token = SidecarSlotInput {
        slot_id: "fresh".into(),
        bearer_token: None,
        ..input.clone()
    };
    assert!(matches!(
        bridge.upsert_slot(no_token).await,
        Err(UnifiedChannelError::InvalidRequest(_))
    ));

    // The unreadable manifest can be removed from Settings, which also deletes its token.
    assert!(bridge.remove_slot("relay").await.is_ok());
    assert!(!path.exists());
    assert!(
        bridge
            .secrets
            .get(&bearer_secret_name("relay"))
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        bridge.remove_slot("relay").await,
        Err(UnifiedChannelError::NotFound(_))
    ));
}

// ---------------------------------------------------------------- loopback mock sidecar

struct Mock {
    expected_token: String,
    streams: Mutex<VecDeque<mpsc::UnboundedReceiver<(String, String, Value)>>>,
    last_event_ids: Mutex<Vec<Option<String>>>,
    messages_status: AtomicU16,
    messages_gate: Mutex<Option<oneshot::Receiver<()>>>,
    message_calls: AtomicUsize,
    messages: Mutex<Vec<SidecarOutboundMessage>>,
    shutdown_calls: AtomicUsize,
}

async fn start_mock(
    streams: Vec<mpsc::UnboundedReceiver<(String, String, Value)>>,
) -> (String, Arc<Mock>) {
    let mock = Arc::new(Mock {
        expected_token: TOKEN.into(),
        streams: Mutex::new(streams.into()),
        last_event_ids: Mutex::new(Vec::new()),
        messages_status: AtomicU16::new(200),
        messages_gate: Mutex::new(None),
        message_calls: AtomicUsize::new(0),
        messages: Mutex::new(Vec::new()),
        shutdown_calls: AtomicUsize::new(0),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let app = Router::new()
        .route("/events", get(mock_events))
        .route("/health", get(mock_health))
        .route("/messages", post(mock_messages))
        .route("/shutdown", post(mock_shutdown))
        .with_state(mock.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (base, mock)
}

fn authorized(headers: &HeaderMap, mock: &Mock) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok())
        == Some(&format!("Bearer {}", mock.expected_token))
}

async fn mock_health(State(mock): State<Arc<Mock>>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &mock) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({"status": "ok"})).into_response()
}

async fn mock_events(State(mock): State<Arc<Mock>>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &mock) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let last = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    mock.last_event_ids.lock().unwrap().push(last);
    let rx = mock.streams.lock().unwrap().pop_front();
    let events = stream::unfold(rx, |rx| async move {
        let mut rx = match rx {
            Some(rx) => rx,
            None => std::future::pending().await,
        };
        let (id, kind, data) = rx.recv().await?;
        Some((
            Ok::<Event, Infallible>(Event::default().id(id).event(kind).data(data.to_string())),
            Some(rx),
        ))
    })
    .boxed();
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn mock_messages(
    State(mock): State<Arc<Mock>>,
    headers: HeaderMap,
    axum::Json(message): axum::Json<SidecarOutboundMessage>,
) -> Response {
    if !authorized(&headers, &mock) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    mock.message_calls.fetch_add(1, Ordering::SeqCst);
    let gate = mock.messages_gate.lock().unwrap().take();
    if let Some(gate) = gate {
        let _ = gate.await;
    }
    let status = mock.messages_status.load(Ordering::SeqCst);
    if status != 200 {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    mock.messages.lock().unwrap().push(message);
    axum::Json(json!({
        "accepted": true,
        "externalMessageId": "ext-42",
        "debugEcho": "upstream raw body that must never be stored",
        "nested": {"token": "nope"}
    }))
    .into_response()
}

async fn mock_shutdown(State(mock): State<Arc<Mock>>) -> Response {
    mock.shutdown_calls.fetch_add(1, Ordering::SeqCst);
    StatusCode::OK.into_response()
}

#[tokio::test]
async fn every_reconnect_resumes_from_the_committed_cursor_not_the_last_id_read() {
    let dir = tempfile::tempdir().unwrap();
    let (tx1, rx1) = mpsc::unbounded_channel();
    let (tx2, rx2) = mpsc::unbounded_channel();
    let (_tx3, rx3) = mpsc::unbounded_channel();
    let (base, mock) = start_mock(vec![rx1, rx2, rx3]).await;
    let sink = Arc::new(FakeSink::default());
    let m = manifest("relay", &base);
    let bridge = bridge_with(dir.path(), &m, &sink);
    bridge.start(sink.clone());
    wait_until("first SSE connect", || {
        mock.last_event_ids.lock().unwrap().len() == 1
    })
    .await;
    assert_eq!(mock.last_event_ids.lock().unwrap()[0], None);

    tx1.send(("k1".into(), "message.inbound".into(), msg("alice", "one")))
        .unwrap();
    wait_until("k1 committed", || {
        bridge
            .db
            .committed_cursor("relay")
            .ok()
            .flatten()
            .as_deref()
            == Some("k1")
    })
    .await;
    sink.fail_deliver.store(true, Ordering::SeqCst);
    tx1.send(("k2".into(), "message.inbound".into(), msg("alice", "two")))
        .unwrap();
    wait_until("k2 read but not admitted", || {
        bridge.db.pending_inbound_count("relay") == 1
    })
    .await;
    let slot = bridge.registry.get("relay").unwrap();
    assert_eq!(
        slot.summary().last_event_id.as_deref(),
        Some("k2"),
        "the slot read k2"
    );

    // Mid-run reconnect: resumes from the committed k1, so the sidecar resends k2.
    bridge.reconnect_slot("relay").await.unwrap();
    wait_until("second SSE connect", || {
        mock.last_event_ids.lock().unwrap().len() == 2
    })
    .await;
    assert_eq!(
        mock.last_event_ids.lock().unwrap()[1].as_deref(),
        Some("k1")
    );
    assert_eq!(
        mock.shutdown_calls.load(Ordering::SeqCst),
        0,
        "reconnect never sends POST /shutdown"
    );
    sink.fail_deliver.store(false, Ordering::SeqCst);
    tx2.send(("k2".into(), "message.inbound".into(), msg("alice", "two")))
        .unwrap();
    wait_until("k2 committed", || {
        bridge
            .db
            .committed_cursor("relay")
            .ok()
            .flatten()
            .as_deref()
            == Some("k2")
    })
    .await;
    assert_eq!(sink.delivered().len(), 2);
    bridge.shutdown().await;
    assert_eq!(
        mock.shutdown_calls.load(Ordering::SeqCst),
        0,
        "host shutdown leaves the sidecar running"
    );

    // Boot: a new bridge resumes from the committed cursor in SQLite.
    let bridge = bridge_with(dir.path(), &m, &sink);
    bridge.start(sink.clone());
    wait_until("boot SSE connect", || {
        mock.last_event_ids.lock().unwrap().len() == 3
    })
    .await;
    assert_eq!(
        mock.last_event_ids.lock().unwrap()[2].as_deref(),
        Some("k2")
    );
    bridge.shutdown().await;
}

#[tokio::test]
async fn pending_rows_replay_before_the_stream_opens_on_start() {
    let dir = tempfile::tempdir().unwrap();
    let (base, mock) = start_mock(Vec::new()).await;
    let sink = Arc::new(FakeSink::default());
    let m = manifest("relay", &base);
    {
        let bridge = bridge_with(dir.path(), &m, &sink);
        bridge
            .db
            .begin_inbound(
                "relay",
                "evt:p1",
                Some("p1"),
                "message.inbound",
                &msg("alice", "held"),
                1,
            )
            .unwrap();
    }
    let bridge = bridge_with(dir.path(), &m, &sink);
    *sink.connect_probe.lock().unwrap() = Some(mock.clone());
    bridge.start(sink.clone());
    wait_until("replayed delivery", || !sink.delivered().is_empty()).await;
    wait_until("SSE connect", || {
        !mock.last_event_ids.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(sink.delivered()[0].text, "held");
    assert_eq!(
        *sink.connects_at_delivery.lock().unwrap(),
        [0],
        "replay ran before the stream opened"
    );
    bridge.shutdown().await;
}

#[tokio::test]
async fn replies_persist_before_send_keep_only_allowlisted_ack_fields_and_confirm_upstream() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let (base, mock) = start_mock(vec![rx]).await;
    let sink = Arc::new(FakeSink::default());
    let (updates_tx, updates_rx) = mpsc::unbounded_channel();
    *sink.updates.lock().unwrap() = Some(updates_rx);
    let bridge = bridge_with(dir.path(), &manifest("relay", &base), &sink);
    bridge.start(sink.clone());
    wait_until("SSE connect", || {
        !mock.last_event_ids.lock().unwrap().is_empty()
    })
    .await;
    tx.send((
        "in1".into(),
        "message.inbound".into(),
        json!({"senderId": "alice", "text": "hi", "conversationId": "room-9"}),
    ))
    .unwrap();
    wait_until("delivery", || sink.delivered().len() == 1).await;
    let tid = sink.delivered()[0].suggested_thread_id.clone();
    sink.replies.lock().unwrap().insert(
        tid.clone(),
        vec![ChannelReplyItem {
            seq: 7,
            run_id: Some("run-1".into()),
            text: "pong".into(),
        }],
    );

    // Hold the sidecar's answer: the row must already be PendingSend while the POST is in flight.
    let (release, gate_rx) = oneshot::channel();
    *mock.messages_gate.lock().unwrap() = Some(gate_rx);
    updates_tx.send(ThreadId::new(tid.clone())).unwrap();
    wait_until("POST in flight", || {
        mock.message_calls.load(Ordering::SeqCst) == 1
    })
    .await;
    let request_id = gate::outbound_request_id(&tid, "run-1", 7);
    let row = bridge
        .db
        .outbound(&request_id)
        .unwrap()
        .expect("persisted before send");
    assert_eq!(row.state, SidecarDeliveryReceiptState::PendingSend);
    release.send(()).unwrap();
    wait_until("accepted", || {
        bridge.db.outbound(&request_id).unwrap().unwrap().state
            == SidecarDeliveryReceiptState::SidecarAccepted
    })
    .await;
    let row = bridge.db.outbound(&request_id).unwrap().unwrap();
    assert_eq!(
        (row.status_code, row.external_message_id.as_deref()),
        (Some(200), Some("ext-42"))
    );
    let sent = mock.messages.lock().unwrap()[0].clone();
    assert_eq!(
        (
            sent.request_id.as_str(),
            sent.thread_id.as_deref(),
            sent.text.as_deref()
        ),
        (request_id.as_str(), Some("room-9"), Some("pong"))
    );
    let db_bytes =
        std::fs::read(dir.path().join("channels/sidecars/sidecar_state.sqlite")).unwrap();
    assert!(
        !String::from_utf8_lossy(&db_bytes).contains("debugEcho"),
        "raw ack body is never stored"
    );

    // A second wake reads nothing new: no second send.
    updates_tx.send(ThreadId::new(tid.clone())).unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(mock.message_calls.load(Ordering::SeqCst), 1);

    // delivery.confirmed from the recipient upgrades the receipt; it never opens a bot turn.
    tx.send((
        "in2".into(),
        "delivery.confirmed".into(),
        json!({"requestId": request_id, "externalMessageId": "ext-43"}),
    ))
    .unwrap();
    wait_until("confirmed", || {
        bridge.db.outbound(&request_id).unwrap().unwrap().state
            == SidecarDeliveryReceiptState::UpstreamConfirmed
    })
    .await;
    assert_eq!(sink.delivered().len(), 1);
    let BotChannelResult::SidecarSlots { slots } = bridge.list_slots() else {
        panic!()
    };
    assert_eq!(
        slots[0].last_receipt.as_ref().unwrap().state,
        SidecarDeliveryReceiptState::UpstreamConfirmed
    );
    bridge.shutdown().await;
}

#[tokio::test]
async fn unauthorized_send_fails_the_receipt_without_a_retry_loop_and_alerts_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let (base, mock) = start_mock(vec![rx]).await;
    let sink = Arc::new(FakeSink::default());
    let (updates_tx, updates_rx) = mpsc::unbounded_channel();
    *sink.updates.lock().unwrap() = Some(updates_rx);
    let bridge = bridge_with(dir.path(), &manifest("relay", &base), &sink);
    let app = Arc::new(FakeAppSink::default());
    bridge.set_app_event_sink(app.clone());
    bridge.start(sink.clone());
    wait_until("SSE connect", || {
        !mock.last_event_ids.lock().unwrap().is_empty()
    })
    .await;
    tx.send(("in1".into(), "message.inbound".into(), msg("alice", "hi")))
        .unwrap();
    wait_until("delivery", || sink.delivered().len() == 1).await;
    let tid = sink.delivered()[0].suggested_thread_id.clone();
    sink.replies.lock().unwrap().insert(
        tid.clone(),
        vec![
            ChannelReplyItem {
                seq: 3,
                run_id: None,
                text: "a".into(),
            },
            ChannelReplyItem {
                seq: 4,
                run_id: None,
                text: "b".into(),
            },
        ],
    );
    mock.messages_status.store(401, Ordering::SeqCst);
    updates_tx.send(ThreadId::new(tid.clone())).unwrap();
    let first = gate::outbound_request_id(&tid, "", 3);
    wait_until("unauthorized", || {
        bridge
            .db
            .outbound(&first)
            .unwrap()
            .is_some_and(|r| r.state == SidecarDeliveryReceiptState::Failed)
    })
    .await;
    let row = bridge.db.outbound(&first).unwrap().unwrap();
    assert_eq!(
        (row.failure_reason, row.status_code),
        (Some(SidecarDeliveryFailureReason::Unauthorized), Some(401))
    );
    let second = bridge
        .db
        .outbound(&gate::outbound_request_id(&tid, "", 4))
        .unwrap()
        .unwrap();
    assert_eq!(
        second.state,
        SidecarDeliveryReceiptState::PendingSend,
        "held, not retried in a loop"
    );
    assert_eq!(app.alerts.lock().unwrap().len(), 1);
    wait_until("slot halted", || {
        bridge.registry.get("relay").unwrap().summary().state == SidecarSlotState::Failed
    })
    .await;
    // The retry tick and further wakes send nothing more while the slot is failed.
    updates_tx.send(ThreadId::new(tid)).unwrap();
    bridge.flush_all().await;
    assert_eq!(mock.message_calls.load(Ordering::SeqCst), 1);
    bridge.shutdown().await;
}

#[tokio::test]
async fn stop_and_restart_and_remove_send_shutdown_and_remove_forgets_the_slot() {
    let dir = tempfile::tempdir().unwrap();
    let (base, mock) = start_mock(Vec::new()).await;
    let sink = Arc::new(FakeSink::default());
    let bridge = bridge_with(dir.path(), &manifest("relay", &base), &sink);
    bridge.start(sink.clone());
    wait_until("SSE connect", || {
        mock.last_event_ids.lock().unwrap().len() == 1
    })
    .await;
    bridge.stop_and_restart_slot("relay").await.unwrap();
    assert_eq!(mock.shutdown_calls.load(Ordering::SeqCst), 1);
    wait_until("SSE reconnect", || {
        mock.last_event_ids.lock().unwrap().len() == 2
    })
    .await;
    let removed = bridge.remove_slot("relay").await.unwrap();
    assert!(
        matches!(removed, BotChannelResult::Removed { connection_id, .. } if connection_id == "relay")
    );
    assert_eq!(mock.shutdown_calls.load(Ordering::SeqCst), 2);
    assert!(bridge.registry.get("relay").is_none());
    assert!(
        bridge
            .secrets
            .get(&bearer_secret_name("relay"))
            .unwrap()
            .is_none()
    );
    assert!(!dir.path().join("sidecars/relay.json").exists());
    bridge.shutdown().await;
}

#[tokio::test]
async fn a_second_bridge_on_the_same_data_dir_replaces_the_first_without_double_streaming() {
    let dir = tempfile::tempdir().unwrap();
    let (base, mock) = start_mock(Vec::new()).await;
    let sink = Arc::new(FakeSink::default());
    let m = manifest("relay", &base);
    let first = bridge_with(dir.path(), &m, &sink);
    first.start(sink.clone());
    wait_until("first connect", || {
        mock.last_event_ids.lock().unwrap().len() == 1
    })
    .await;
    let second = bridge_with(dir.path(), &m, &sink);
    second.start(sink.clone());
    wait_until("second bridge streams", || {
        second.registry.get("relay").is_some()
    })
    .await;
    wait_until("first bridge halted", || {
        first.registry.get("relay").is_none()
    })
    .await;
    assert!(*first.shutdown_tx.borrow());
    assert_eq!(
        mock.shutdown_calls.load(Ordering::SeqCst),
        0,
        "a replaced bridge never stops the sidecar"
    );
    second.shutdown().await;
}
