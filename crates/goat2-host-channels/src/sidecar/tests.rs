use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::stream;
use goat2_contracts::sidecar::{
    SidecarBackpressurePolicy, SidecarHealthPayload, SidecarOutboundMessage, SidecarSlotState,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc, oneshot};

use super::client::SidecarHttpClient;
use super::config::{
    SidecarBackpressure, SidecarSecret, SidecarSlotConfig, ValidatedLoopbackEndpoint,
};
use super::registry::SidecarRegistry;
use super::slot::{ExternalBotSidecar, SidecarSlot};
use super::sse::{MAX_SSE_RETRY_MS, MIN_SSE_RETRY_MS, SseDecoder};
use super::{SidecarError, redact_sidecar_message};

const TEST_SECRET_VALUE: &str = "sc_tok_super_secret_value_9f8e7d6c";

fn test_secret() -> SidecarSecret {
    SidecarSecret::new(TEST_SECRET_VALUE).expect("valid test secret")
}

// ============================================================================
// Unit tests: config, loopback URL, token validation, secret redaction
// ============================================================================

#[test]
fn config_accepts_valid_loopback_hosts() {
    let ipv4 = ValidatedLoopbackEndpoint::parse("http://127.0.0.1:4100").unwrap();
    assert_eq!(ipv4.connect_host(), "127.0.0.1");
    assert_eq!(ipv4.host_header(), "127.0.0.1:4100");
    assert_eq!(ipv4.port(), 4100);
    assert_eq!(ipv4.sanitized_base_url(), "http://127.0.0.1:4100");
    assert_eq!(ipv4.join_path("/events"), "/events");

    let ipv6 = ValidatedLoopbackEndpoint::parse("http://[::1]:4200/v1/").unwrap();
    assert_eq!(ipv6.connect_host(), "::1");
    assert_eq!(ipv6.host_header(), "[::1]:4200");
    assert_eq!(ipv6.port(), 4200);
    assert_eq!(ipv6.sanitized_base_url(), "http://[::1]:4200/v1");
    assert_eq!(ipv6.join_path("/events"), "/v1/events");

    let localhost = ValidatedLoopbackEndpoint::parse("http://LOCALHOST:4300").unwrap();
    assert_eq!(localhost.connect_host(), "localhost");
    assert_eq!(localhost.host_header(), "localhost:4300");
    assert_eq!(localhost.sanitized_base_url(), "http://localhost:4300");
}

#[test]
fn config_rejects_non_loopback_and_malformed_urls() {
    let invalid_urls = [
        "https://127.0.0.1:4100",
        "ws://127.0.0.1:4100",
        "http://example.com:4100",
        "http://192.168.1.10:4100",
        "http://0.0.0.0:4100",
        "http://127.0.0.2:4100",
        "http://user:pass@127.0.0.1:4100",
        "http://user@127.0.0.1:4100",
        "http://127.0.0.1:4100?token=abc",
        "http://127.0.0.1:4100#frag",
        "http://127.0.0.1:0",
        "http://127.0.0.1:4100/\r\nX-Injected: 1",
        "not-a-url",
    ];
    for url in invalid_urls {
        assert!(
            ValidatedLoopbackEndpoint::parse(url).is_err(),
            "expected URL to be rejected: {url:?}"
        );
    }
}

#[test]
fn config_rejects_header_injection_in_token_and_paths() {
    for bad_token in [
        "",
        "tok\r\nX-Evil: 1",
        "tok\nline2",
        "tok with space",
        "tok\twith\ttab",
        "tok\0nul",
        "non-ascii-\u{00e9}",
    ] {
        assert!(
            SidecarSecret::new(bad_token).is_err(),
            "expected bad token to fail: {bad_token:?}"
        );
    }

    let mut cfg =
        SidecarSlotConfig::new("slot-1", "Bot Slot", "http://127.0.0.1:4100", test_secret());
    cfg.events_path = "events".into();
    assert!(cfg.validate().is_err());

    cfg.events_path = "/events\r\nX-Inject: 1".into();
    assert!(cfg.validate().is_err());

    cfg.events_path = "/events with space".into();
    assert!(cfg.validate().is_err());

    cfg.events_path = "/events#frag".into();
    assert!(cfg.validate().is_err());

    cfg.events_path = "/events".into();
    cfg.reconnect_base_delay = Duration::from_secs(5);
    cfg.reconnect_max_delay = Duration::from_secs(1);
    assert!(cfg.validate().is_err());

    cfg.reconnect_base_delay = Duration::from_millis(50);
    cfg.reconnect_max_delay = Duration::from_secs(1);
    cfg.backpressure_policy = SidecarBackpressure::BlockWithTimeout(Duration::ZERO);
    assert!(cfg.validate().is_err());

    cfg.backpressure_policy = SidecarBackpressure::DropNewest;
    cfg.inbound_queue_capacity = 0;
    assert!(cfg.validate().is_err());
}

#[test]
fn secret_redaction_in_debug_display_and_error_messages() {
    let secret = test_secret();
    assert_eq!(format!("{secret}"), "[REDACTED]");
    assert_eq!(format!("{secret:?}"), "SidecarSecret([REDACTED])");
    assert!(!format!("{secret:?}").contains(TEST_SECRET_VALUE));

    let cfg = SidecarSlotConfig::new(
        "slot-1",
        "Bot Slot",
        "http://127.0.0.1:4100",
        secret.clone(),
    );
    let cfg_debug = format!("{cfg:?}");
    assert!(!cfg_debug.contains(TEST_SECRET_VALUE));
    assert!(cfg_debug.contains("[REDACTED]"));

    let raw = format!("Authorization: Bearer {TEST_SECRET_VALUE} rejected by upstream");
    let scrubbed = redact_sidecar_message(&raw, Some(&secret));
    assert!(!scrubbed.contains(TEST_SECRET_VALUE));
    assert!(scrubbed.contains("[REDACTED]"));
}

// ============================================================================
// Unit tests: bounded SSE decoder
// ============================================================================

#[test]
fn sse_decoder_handles_multiline_data_event_id_comments_and_line_endings() {
    let mut dec = SseDecoder::new(1024, 4096);
    let input = concat!(
        ": keepalive comment\r\n",
        "event: bot.reply\r\n",
        "id: 42\r\n",
        "data: line one\r\n",
        "data:  line two\r",
        "data:line three\n",
        "\r\n",
        "data: default type\n\n",
        "event: ignored-without-data\n\n"
    );

    let out = dec.feed(input.as_bytes()).unwrap();
    assert!(out.saw_comment);
    assert_eq!(out.events.len(), 2);

    assert_eq!(out.events[0].event_type, "bot.reply");
    assert_eq!(out.events[0].id.as_deref(), Some("42"));
    assert_eq!(out.events[0].data, "line one\n line two\nline three");

    assert_eq!(out.events[1].event_type, "message");
    assert_eq!(out.events[1].id.as_deref(), Some("42"));
    assert_eq!(out.events[1].data, "default type");
}

#[test]
fn sse_decoder_handles_utf8_bom_and_chunked_splits() {
    let mut dec = SseDecoder::new(1024, 4096);
    // Prefix with UTF-8 BOM and include multi-byte UTF-8 emoji + CRLF split across 1-byte chunks.
    let mut wire = Vec::from([0xEF, 0xBB, 0xBF]);
    wire.extend_from_slice("event: ping\r\nid: id-1\r\ndata: hello 🚀 world\r\n\r\n".as_bytes());

    let mut all = Vec::new();
    for b in wire {
        let out = dec.feed(&[b]).unwrap();
        all.extend(out.events);
    }

    assert_eq!(all.len(), 1);
    assert_eq!(all[0].event_type, "ping");
    assert_eq!(all[0].id.as_deref(), Some("id-1"));
    assert_eq!(all[0].data, "hello 🚀 world");
}

#[test]
fn sse_decoder_ignores_nul_in_id_and_clamps_retry() {
    let mut dec = SseDecoder::new(1024, 4096);
    let chunk = concat!(
        "id: first-id\n",
        "retry: 5\n",
        "data: one\n\n",
        "id: bad\0id\n",
        "retry: 99999999\n",
        "data: two\n\n",
        "id:\n",
        "retry: not-a-number\n",
        "data: three\n\n"
    );
    let out = dec.feed(chunk.as_bytes()).unwrap();
    assert_eq!(out.events.len(), 3);
    assert_eq!(out.events[0].id.as_deref(), Some("first-id"));
    assert!(out.events[0].id_updated);
    assert_eq!(out.events[0].retry_ms, Some(MIN_SSE_RETRY_MS));
    // NUL id was ignored so previous id persists:
    assert_eq!(out.events[1].id.as_deref(), Some("first-id"));
    assert!(!out.events[1].id_updated);
    assert_eq!(out.events[1].retry_ms, Some(MAX_SSE_RETRY_MS));
    // Empty `id:` cleared last_event_id and invalid retry was ignored:
    assert_eq!(out.events[2].id, None);
    assert!(out.events[2].id_updated);
    assert_eq!(out.events[2].retry_ms, None);

    // Explicit `id: ` (space after colon) also resets last_event_id per WHATWG SSE spec.
    let reset_chunk = concat!("id: keep-me\ndata: a\n\n", "id: \ndata: b\n\n");
    let reset_out = dec.feed(reset_chunk.as_bytes()).unwrap();
    assert_eq!(reset_out.events.len(), 2);
    assert_eq!(reset_out.events[0].id.as_deref(), Some("keep-me"));
    assert!(reset_out.events[0].id_updated);
    assert_eq!(reset_out.events[1].id, None);
    assert!(reset_out.events[1].id_updated);
}

#[test]
fn sse_decoder_rejects_oversized_line_and_event() {
    let mut line_dec = SseDecoder::new(16, 1024);
    let err = line_dec
        .feed(b"data: 0123456789abcdef0123456789\n\n")
        .unwrap_err();
    assert_eq!(
        err,
        SidecarError::FrameTooLarge {
            kind: "line",
            limit: 16
        }
    );

    let mut evt_dec = SseDecoder::new(64, 32);
    let err = evt_dec
        .feed(b"data: 01234567890123456789\ndata: 01234567890123456789\n\n")
        .unwrap_err();
    assert_eq!(
        err,
        SidecarError::FrameTooLarge {
            kind: "event",
            limit: 32
        }
    );
}

// ============================================================================
// Mock local axum HTTP+SSE sidecar server for deterministic integration tests
// ============================================================================

#[derive(Clone)]
struct SseWireItem {
    id: Option<String>,
    event: Option<String>,
    data: String,
}

enum SseStreamBehavior {
    /// Streams queued batches: each connection receives its next `mpsc::Receiver` or scripted items.
    Live {
        rx_slot: Mutex<VecDeque<mpsc::UnboundedReceiver<SseWireItem>>>,
    },
    /// Redirects with 302.
    Redirect,
}

struct MockServerState {
    expected_token: String,
    unauthorized_status: AtomicU16,
    health_status_code: AtomicU16,
    health_payload_status: Mutex<String>,
    health_calls: AtomicUsize,
    health_notify: Notify,
    messages_status_code: AtomicU16,
    redirect_all: AtomicBool,

    sse_connections: AtomicUsize,
    sse_connected_notify: Notify,
    sse_connect_gates: Mutex<VecDeque<oneshot::Receiver<()>>>,
    recorded_last_event_ids: Mutex<Vec<Option<String>>>,

    outbound_messages: Mutex<Vec<SidecarOutboundMessage>>,
    outbound_notify: Notify,

    shutdown_calls: AtomicUsize,
    shutdown_notify: Notify,
    shutdown_release: Mutex<Option<oneshot::Receiver<()>>>,

    sse_behavior: SseStreamBehavior,
}

struct MockSidecarServer {
    base_url: String,
    state: Arc<MockServerState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: tokio::task::JoinHandle<()>,
}

impl MockSidecarServer {
    async fn start_with_streams(
        expected_token: &str,
        receivers: Vec<mpsc::UnboundedReceiver<SseWireItem>>,
    ) -> Self {
        let state = Arc::new(MockServerState {
            expected_token: expected_token.to_owned(),
            unauthorized_status: AtomicU16::new(401),
            health_status_code: AtomicU16::new(200),
            health_payload_status: Mutex::new("ok".to_owned()),
            health_calls: AtomicUsize::new(0),
            health_notify: Notify::new(),
            messages_status_code: AtomicU16::new(200),
            redirect_all: AtomicBool::new(false),
            sse_connections: AtomicUsize::new(0),
            sse_connected_notify: Notify::new(),
            sse_connect_gates: Mutex::new(VecDeque::new()),
            recorded_last_event_ids: Mutex::new(Vec::new()),
            outbound_messages: Mutex::new(Vec::new()),
            outbound_notify: Notify::new(),
            shutdown_calls: AtomicUsize::new(0),
            shutdown_notify: Notify::new(),
            shutdown_release: Mutex::new(None),
            sse_behavior: SseStreamBehavior::Live {
                rx_slot: Mutex::new(VecDeque::from(receivers)),
            },
        });
        Self::bind_and_serve(state).await
    }

    async fn start_redirect_server(expected_token: &str) -> Self {
        let state = Arc::new(MockServerState {
            expected_token: expected_token.to_owned(),
            unauthorized_status: AtomicU16::new(401),
            health_status_code: AtomicU16::new(200),
            health_payload_status: Mutex::new("ok".to_owned()),
            health_calls: AtomicUsize::new(0),
            health_notify: Notify::new(),
            messages_status_code: AtomicU16::new(200),
            redirect_all: AtomicBool::new(true),
            sse_connections: AtomicUsize::new(0),
            sse_connected_notify: Notify::new(),
            sse_connect_gates: Mutex::new(VecDeque::new()),
            recorded_last_event_ids: Mutex::new(Vec::new()),
            outbound_messages: Mutex::new(Vec::new()),
            outbound_notify: Notify::new(),
            shutdown_calls: AtomicUsize::new(0),
            shutdown_notify: Notify::new(),
            shutdown_release: Mutex::new(None),
            sse_behavior: SseStreamBehavior::Redirect,
        });
        Self::bind_and_serve(state).await
    }

    async fn bind_and_serve(state: Arc<MockServerState>) -> Self {
        // Bind TcpListener BEFORE spawning axum::serve so the port is guaranteed live.
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback listener");
        let addr = listener.local_addr().expect("listener addr");
        let base_url = format!("http://127.0.0.1:{}", addr.port());

        let app = Router::new()
            .route("/events", get(handle_events))
            .route("/health", get(handle_health))
            .route("/messages", post(handle_messages))
            .route("/shutdown", post(handle_shutdown))
            .with_state(Arc::clone(&state));

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        Self {
            base_url,
            state,
            shutdown_tx: Some(shutdown_tx),
            server_task,
        }
    }

    fn url(&self) -> &str {
        &self.base_url
    }

    async fn wait_for_sse_connections(&self, count: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.state.sse_connected_notify.notified();
            if self.state.sse_connections.load(Ordering::SeqCst) >= count {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for SSE connection");
        }
    }

    async fn wait_for_health_calls(&self, count: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.state.health_notify.notified();
            if self.state.health_calls.load(Ordering::SeqCst) >= count {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for health probe");
        }
    }

    async fn wait_for_shutdown_calls(&self, count: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.state.shutdown_notify.notified();
            if self.state.shutdown_calls.load(Ordering::SeqCst) >= count {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for shutdown call");
        }
    }

    async fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), self.server_task).await;
    }
}

fn check_bearer(headers: &HeaderMap, state: &MockServerState) -> Option<Response> {
    if state.redirect_all.load(Ordering::SeqCst) {
        return Some(
            (
                StatusCode::FOUND,
                [("location", "http://example.com/off-loopback")],
                "redirect",
            )
                .into_response(),
        );
    }
    let expected = format!("Bearer {}", state.expected_token);
    let provided = headers.get("authorization").and_then(|v| v.to_str().ok());
    if provided == Some(expected.as_str()) {
        None
    } else {
        let code = StatusCode::from_u16(state.unauthorized_status.load(Ordering::SeqCst))
            .unwrap_or(StatusCode::UNAUTHORIZED);
        // Deliberately echo the provided Authorization header in the error body to prove
        // the sidecar client NEVER leaks the token into errors or summaries!
        let echo = provided.unwrap_or("missing");
        Some((code, format!("rejected credential: {echo}")).into_response())
    }
}

async fn handle_health(State(state): State<Arc<MockServerState>>, headers: HeaderMap) -> Response {
    if let Some(resp) = check_bearer(&headers, &state) {
        return resp;
    }
    state.health_calls.fetch_add(1, Ordering::SeqCst);
    state.health_notify.notify_waiters();
    let status_u16 = state.health_status_code.load(Ordering::SeqCst);
    let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    let payload = SidecarHealthPayload {
        status: state.health_payload_status.lock().unwrap().clone(),
        version: Some("1.2.3".to_owned()),
        uptime_secs: Some(99),
    };
    (status, axum::Json(payload)).into_response()
}

async fn handle_messages(
    State(state): State<Arc<MockServerState>>,
    headers: HeaderMap,
    axum::Json(msg): axum::Json<SidecarOutboundMessage>,
) -> Response {
    if let Some(resp) = check_bearer(&headers, &state) {
        return resp;
    }
    let status_u16 = state.messages_status_code.load(Ordering::SeqCst);
    if status_u16 != 200 {
        let code = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (code, "configured failure").into_response();
    }
    let req_id = msg.request_id.clone();
    state.outbound_messages.lock().unwrap().push(msg);
    state.outbound_notify.notify_waiters();
    (
        StatusCode::OK,
        axum::Json(json!({ "accepted": true, "requestId": req_id })),
    )
        .into_response()
}

async fn handle_shutdown(
    State(state): State<Arc<MockServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Some(resp) = check_bearer(&headers, &state) {
        return resp;
    }
    state.shutdown_calls.fetch_add(1, Ordering::SeqCst);
    state.shutdown_notify.notify_waiters();
    let gate = state.shutdown_release.lock().unwrap().take();
    if let Some(rx) = gate {
        let _ = rx.await;
    }
    (StatusCode::OK, axum::Json(json!({ "stopping": true }))).into_response()
}

async fn handle_events(State(state): State<Arc<MockServerState>>, headers: HeaderMap) -> Response {
    if let Some(resp) = check_bearer(&headers, &state) {
        return resp;
    }

    let gate = state.sse_connect_gates.lock().unwrap().pop_front();
    if let Some(rx) = gate {
        let _ = rx.await;
    }

    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    state
        .recorded_last_event_ids
        .lock()
        .unwrap()
        .push(last_event_id);
    state.sse_connections.fetch_add(1, Ordering::SeqCst);
    state.sse_connected_notify.notify_waiters();

    match &state.sse_behavior {
        SseStreamBehavior::Redirect => (
            StatusCode::FOUND,
            [("location", "http://example.com/redirect-sse")],
            "redirect",
        )
            .into_response(),
        SseStreamBehavior::Live { rx_slot } => {
            let rx = rx_slot.lock().unwrap().pop_front();
            let stream = stream::unfold(rx, |maybe_rx| async move {
                let mut rx = maybe_rx?;
                let item = rx.recv().await?;
                let mut evt = Event::default().data(item.data);
                if let Some(id) = item.id {
                    evt = evt.id(id);
                }
                if let Some(name) = item.event {
                    evt = evt.event(name);
                }
                Some((Ok::<Event, Infallible>(evt), Some(rx)))
            });
            Sse::new(stream).into_response()
        }
    }
}

fn fast_slot_config(slot_id: &str, base_url: &str, token: SidecarSecret) -> SidecarSlotConfig {
    let mut cfg = SidecarSlotConfig::new(slot_id, format!("Sidecar {slot_id}"), base_url, token);
    cfg.heartbeat_interval = Duration::from_millis(60);
    cfg.heartbeat_timeout = Duration::from_millis(400);
    cfg.request_timeout = Duration::from_secs(2);
    cfg.connect_timeout = Duration::from_secs(2);
    cfg.shutdown_timeout = Duration::from_secs(2);
    cfg.reconnect_base_delay = Duration::from_millis(25);
    cfg.reconnect_max_delay = Duration::from_millis(100);
    cfg
}

// ============================================================================
// Integration tests against local loopback axum HTTP+SSE servers
// ============================================================================

#[tokio::test]
async fn integration_happy_path_sse_auth_and_outbound_round_trip() {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

    let cfg = fast_slot_config("happy-1", server.url(), test_secret());
    let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

    let summary = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy && s.healthy
        })
        .await
        .expect("slot becomes healthy");
    assert_eq!(summary.id, "happy-1");
    assert_eq!(summary.base_url, server.url());
    assert_eq!(
        summary.backpressure_policy,
        SidecarBackpressurePolicy::DropNewest
    );

    tx.send(SseWireItem {
        id: Some("evt-1".into()),
        event: Some("bot.message".into()),
        data: r#"{"text":"hello from sidecar"}"#.into(),
    })
    .unwrap();
    tx.send(SseWireItem {
        id: Some("evt-2".into()),
        event: None,
        data: "plain text payload".into(),
    })
    .unwrap();

    let first = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("receive first event timeout")
        .expect("first event");
    assert_eq!(first.slot_id, "happy-1");
    assert_eq!(first.event_id.as_deref(), Some("evt-1"));
    assert_eq!(first.event_type, "bot.message");
    assert_eq!(first.payload, json!({"text": "hello from sidecar"}));

    let second = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("receive second event timeout")
        .expect("second event");
    assert_eq!(second.event_id.as_deref(), Some("evt-2"));
    assert_eq!(second.event_type, "message");
    assert_eq!(second.payload, json!("plain text payload"));

    // Outbound POST /messages round-trip via ExternalBotSidecar trait
    let outbound = SidecarOutboundMessage {
        request_id: "req-42".into(),
        kind: "reply".into(),
        thread_id: Some("thread-9".into()),
        text: Some("ack".into()),
        metadata: Some(json!({"source": "host"})),
    };
    let sidecar_ref: &dyn ExternalBotSidecar = slot.as_ref();
    let ack = sidecar_ref
        .send_message(outbound.clone())
        .await
        .expect("outbound message succeeds");
    assert_eq!(ack.status, 200);
    assert_eq!(
        ack.body,
        Some(json!({ "accepted": true, "requestId": "req-42" }))
    );

    let recorded = server.state.outbound_messages.lock().unwrap().clone();
    assert_eq!(recorded, vec![outbound]);

    let final_summary = slot.summary();
    assert_eq!(final_summary.events_received, 2);
    assert_eq!(final_summary.events_dropped, 0);
    assert_eq!(final_summary.last_event_id.as_deref(), Some("evt-2"));

    drop(tx);
    slot.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn integration_unauthorized_401_and_403_never_leak_bearer_token() {
    for status in [401u16, 403u16] {
        let (_tx, rx) = mpsc::unbounded_channel();
        let server = MockSidecarServer::start_with_streams("expected-other-secret", vec![rx]).await;
        server
            .state
            .unauthorized_status
            .store(status, Ordering::SeqCst);

        let wrong_token = SidecarSecret::new("wrong_secret_never_leak_12345").unwrap();
        let cfg = fast_slot_config("auth-fail", server.url(), wrong_token);
        let (slot, _events_rx) = SidecarSlot::start(cfg).expect("start slot");

        let summary = slot
            .wait_for_summary(Duration::from_secs(3), |s| {
                s.state == SidecarSlotState::Failed
            })
            .await
            .expect("slot enters Failed state on auth error");
        assert!(!summary.healthy);
        let last_err = summary.last_error.as_deref().unwrap_or("");
        assert!(
            last_err.contains(&status.to_string()),
            "expected HTTP {status} in last_error, got: {last_err}"
        );
        assert!(
            !last_err.contains("wrong_secret_never_leak_12345"),
            "bearer token leaked in last_error!"
        );
        assert!(
            !format!("{summary:?}").contains("wrong_secret_never_leak_12345"),
            "bearer token leaked in summary Debug!"
        );

        let send_err = slot
            .send_message(SidecarOutboundMessage {
                request_id: "r1".into(),
                kind: "ping".into(),
                thread_id: None,
                text: None,
                metadata: None,
            })
            .await
            .unwrap_err();
        assert_eq!(send_err, SidecarError::Unauthorized { status });
        assert!(
            !send_err
                .to_string()
                .contains("wrong_secret_never_leak_12345")
        );

        slot.stop().await.unwrap();
        server.stop().await;
    }
}

#[tokio::test]
async fn integration_reconnect_propagates_last_event_id() {
    let (tx1, rx1) = mpsc::unbounded_channel();
    let (tx2, rx2) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx1, rx2]).await;

    let cfg = fast_slot_config("reconnect-1", server.url(), test_secret());
    let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

    server.wait_for_sse_connections(1).await;
    tx1.send(SseWireItem {
        id: Some("evt-100".into()),
        event: Some("chat".into()),
        data: r#"{"seq":1}"#.into(),
    })
    .unwrap();

    let first = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("first event timeout")
        .expect("first event");
    assert_eq!(first.event_id.as_deref(), Some("evt-100"));

    // Close the first SSE stream to trigger automatic reconnect.
    drop(tx1);

    server.wait_for_sse_connections(2).await;
    tx2.send(SseWireItem {
        id: Some("evt-101".into()),
        event: Some("chat".into()),
        data: r#"{"seq":2}"#.into(),
    })
    .unwrap();

    let second = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("second event timeout")
        .expect("second event");
    assert_eq!(second.event_id.as_deref(), Some("evt-101"));

    let recorded_ids = server.state.recorded_last_event_ids.lock().unwrap().clone();
    assert!(recorded_ids.len() >= 2);
    assert_eq!(recorded_ids[0], None);
    assert_eq!(recorded_ids[1].as_deref(), Some("evt-100"));

    let summary = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy && s.reconnect_count >= 1
        })
        .await
        .expect("recovered healthy summary");
    assert!(summary.healthy);
    assert!(summary.reconnect_count >= 1);

    drop(tx2);
    slot.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn integration_health_watchdog_degrades_and_recovers() {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

    let mut cfg = fast_slot_config("health-1", server.url(), test_secret());
    // Keep SSE idle timeout comfortably above the multi-probe health transition cycle.
    cfg.heartbeat_timeout = Duration::from_secs(5);
    let (slot, _events_rx) = SidecarSlot::start(cfg).expect("start slot");

    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Healthy && s.healthy
    })
    .await
    .expect("initial healthy state");

    // Flip /health to 503 Service Unavailable -> watchdog marks slot Degraded.
    server.state.health_status_code.store(503, Ordering::SeqCst);
    let degraded = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Degraded && !s.healthy && s.consecutive_failures >= 1
        })
        .await
        .expect("degraded state after 503");
    assert!(degraded.last_error.is_some());

    // Recover /health to 200 OK -> watchdog transitions back to Healthy.
    server.state.health_status_code.store(200, Ordering::SeqCst);
    let recovered = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy && s.healthy && s.consecutive_failures == 0
        })
        .await
        .expect("recovered healthy state");
    assert!(recovered.last_error.is_none());

    // Unhealthy JSON payload status on 200 OK also degrades cleanly.
    *server.state.health_payload_status.lock().unwrap() = "unhealthy".to_owned();
    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Degraded && !s.healthy
    })
    .await
    .expect("degraded on unhealthy payload");

    *server.state.health_payload_status.lock().unwrap() = "ok".to_owned();
    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Healthy && s.healthy
    })
    .await
    .expect("recovered healthy after payload ok");

    drop(tx);
    slot.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn integration_oversized_sse_event_triggers_bounded_error_without_oom() {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

    let mut cfg = fast_slot_config("bounded-1", server.url(), test_secret());
    cfg.max_sse_line_bytes = 256;
    cfg.max_sse_event_bytes = 256;
    let (slot, _events_rx) = SidecarSlot::start(cfg).expect("start slot");

    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Healthy
    })
    .await
    .expect("healthy");

    // Emit an event larger than max_sse_line_bytes (256).
    tx.send(SseWireItem {
        id: Some("big-1".into()),
        event: Some("overflow".into()),
        data: "x".repeat(1024),
    })
    .unwrap();

    let summary = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.last_error
                .as_deref()
                .is_some_and(|e| e.contains("exceeded limit"))
        })
        .await
        .expect("frame-too-large error recorded");
    assert_eq!(summary.events_received, 0);

    drop(tx);
    slot.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn integration_backpressure_drop_newest_and_block_with_timeout() {
    // 1. DropNewest policy
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

        let mut cfg = fast_slot_config("bp-drop", server.url(), test_secret());
        cfg.inbound_queue_capacity = 2;
        cfg.backpressure_policy = SidecarBackpressure::DropNewest;
        let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

        slot.wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy
        })
        .await
        .expect("healthy");

        for i in 1..=8 {
            tx.send(SseWireItem {
                id: Some(format!("e-{i}")),
                event: Some("burst".into()),
                data: format!(r#"{{"n":{i}}}"#),
            })
            .unwrap();
        }

        let summary = slot
            .wait_for_summary(Duration::from_secs(3), |s| {
                s.events_received == 8 && s.events_dropped == 6
            })
            .await
            .expect("burst processed with drops");
        assert_eq!(summary.events_received, 8);
        assert_eq!(summary.events_dropped, 6);

        // First two events are preserved in FIFO order.
        let e1 = events_rx.recv().await.unwrap();
        let e2 = events_rx.recv().await.unwrap();
        assert_eq!(e1.event_id.as_deref(), Some("e-1"));
        assert_eq!(e2.event_id.as_deref(), Some("e-2"));

        drop(tx);
        slot.stop().await.unwrap();
        server.stop().await;
    }

    // 2. BlockWithTimeout policy (drops after bounded wait and never deadlocks shutdown)
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

        let mut cfg = fast_slot_config("bp-block", server.url(), test_secret());
        cfg.inbound_queue_capacity = 1;
        cfg.backpressure_policy = SidecarBackpressure::BlockWithTimeout(Duration::from_millis(25));
        let (slot, _events_rx) = SidecarSlot::start(cfg).expect("start slot");

        slot.wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy
        })
        .await
        .expect("healthy");

        for i in 1..=4 {
            tx.send(SseWireItem {
                id: Some(format!("b-{i}")),
                event: Some("burst".into()),
                data: format!(r#"{{"n":{i}}}"#),
            })
            .unwrap();
        }

        let summary = slot
            .wait_for_summary(Duration::from_secs(3), |s| {
                s.events_received == 4 && s.events_dropped == 3
            })
            .await
            .expect("block-with-timeout dropped timed-out events");
        assert_eq!(
            summary.backpressure_policy,
            SidecarBackpressurePolicy::BlockWithTimeout
        );
        assert_eq!(summary.events_dropped, 3);

        // Stop must complete promptly even with a full, unread receiver.
        tokio::time::timeout(Duration::from_secs(2), slot.stop())
            .await
            .expect("stop did not deadlock")
            .expect("stop succeeded");
        drop(tx);
        server.stop().await;
    }
}

#[tokio::test]
async fn integration_graceful_shutdown_idempotent_and_registry_shutdown_all() {
    let (tx1, rx1) = mpsc::unbounded_channel();
    let (tx2, rx2) = mpsc::unbounded_channel();
    let server1 = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx1]).await;
    let server2 = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx2]).await;

    let registry = SidecarRegistry::with_max_slots(2);

    let (slot1, _events1) = registry
        .register(fast_slot_config("slot-a", server1.url(), test_secret()))
        .expect("register slot-a");
    let (slot2, _events2) = registry
        .register(fast_slot_config("slot-b", server2.url(), test_secret()))
        .expect("register slot-b");

    // Duplicate ID and registry cap are rejected.
    let dup_err = registry
        .register(fast_slot_config("slot-a", server1.url(), test_secret()))
        .unwrap_err();
    assert_eq!(dup_err, SidecarError::DuplicateSlot("slot-a".into()));

    let full_err = registry
        .register(fast_slot_config("slot-c", server1.url(), test_secret()))
        .unwrap_err();
    assert_eq!(full_err, SidecarError::RegistryFull { max_slots: 2 });

    assert_eq!(registry.len(), 2);
    assert!(registry.get("slot-a").is_some());
    let summaries = registry.list_summaries();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].id, "slot-a");
    assert_eq!(summaries[1].id, "slot-b");

    slot1
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy
        })
        .await
        .expect("slot-a healthy");
    slot2
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy
        })
        .await
        .expect("slot-b healthy");

    // Unregister and stop slot-a; verify /shutdown called once and second stop() is idempotent.
    assert!(registry.unregister_and_stop("slot-a").await.unwrap());
    assert!(!registry.unregister_and_stop("slot-a").await.unwrap());
    assert_eq!(slot1.summary().state, SidecarSlotState::Stopped);
    assert_eq!(server1.state.shutdown_calls.load(Ordering::SeqCst), 1);

    // Second stop() must be a no-op and NOT call /shutdown again.
    slot1.stop().await.unwrap();
    assert_eq!(server1.state.shutdown_calls.load(Ordering::SeqCst), 1);

    // Outbound send on a stopped slot fails with SlotStopped.
    let err = slot1
        .send_message(SidecarOutboundMessage {
            request_id: "after-stop".into(),
            kind: "reply".into(),
            thread_id: None,
            text: None,
            metadata: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err, SidecarError::SlotStopped);

    // shutdown_all stops remaining slot-b cleanly.
    registry.shutdown_all().await.unwrap();
    assert!(registry.is_empty());
    assert_eq!(slot2.summary().state, SidecarSlotState::Stopped);
    assert_eq!(server2.state.shutdown_calls.load(Ordering::SeqCst), 1);

    drop(tx1);
    drop(tx2);
    server1.stop().await;
    server2.stop().await;
}

#[tokio::test]
async fn integration_redirect_302_rejected_fail_closed() {
    let server = MockSidecarServer::start_redirect_server(TEST_SECRET_VALUE).await;
    let cfg = fast_slot_config("redir-1", server.url(), test_secret())
        .validate()
        .expect("valid config");
    let client = SidecarHttpClient::new(cfg);

    assert_eq!(
        client.health_check().await.unwrap_err(),
        SidecarError::RedirectRejected { status: 302 }
    );
    assert_eq!(
        client.open_sse(None).await.err().unwrap(),
        SidecarError::RedirectRejected { status: 302 }
    );
    assert_eq!(
        client
            .send_message(&SidecarOutboundMessage {
                request_id: "r1".into(),
                kind: "ping".into(),
                thread_id: None,
                text: None,
                metadata: None,
            })
            .await
            .unwrap_err(),
        SidecarError::RedirectRejected { status: 302 }
    );

    server.stop().await;
}

#[tokio::test]
async fn integration_http_smuggling_conflicting_te_cl_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server_task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 1024];
        let _ = socket.read(&mut req_buf).await;
        let raw_resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Transfer-Encoding: chunked\r\n",
            "Content-Length: 5\r\n",
            "Content-Type: application/json\r\n",
            "\r\n",
            "0\r\n\r\n"
        );
        let _ = socket.write_all(raw_resp.as_bytes()).await;
    });

    let cfg = fast_slot_config(
        "smuggle-1",
        &format!("http://127.0.0.1:{port}"),
        test_secret(),
    )
    .validate()
    .unwrap();
    let client = SidecarHttpClient::new(cfg);
    let err = client.health_check().await.unwrap_err();
    assert!(
        matches!(err, SidecarError::Protocol(ref msg) if msg.contains("conflicting")),
        "expected smuggling rejection, got: {err:?}"
    );
    let _ = server_task.await;
}

#[tokio::test]
async fn integration_stalled_sse_stream_times_out_and_reconnects_despite_ok_health() {
    let (tx1, rx1) = mpsc::unbounded_channel();
    let (tx2, rx2) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx1, rx2]).await;

    // Allow connection 1 immediately; gate connection 2 so we can deterministically observe
    // that the slot stays unhealthy even while /health continues returning 200 OK.
    let (gate1_tx, gate1_rx) = oneshot::channel();
    let _ = gate1_tx.send(());
    let (gate2_tx, gate2_rx) = oneshot::channel();
    {
        let mut gates = server.state.sse_connect_gates.lock().unwrap();
        gates.push_back(gate1_rx);
        gates.push_back(gate2_rx);
    }

    let mut cfg = fast_slot_config("stall-1", server.url(), test_secret());
    cfg.heartbeat_interval = Duration::from_millis(30);
    cfg.heartbeat_timeout = Duration::from_millis(120);
    cfg.reconnect_base_delay = Duration::from_millis(20);
    cfg.reconnect_max_delay = Duration::from_millis(40);
    let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

    server.wait_for_sse_connections(1).await;
    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Healthy && s.healthy
    })
    .await
    .expect("initial healthy state");

    tx1.send(SseWireItem {
        id: Some("evt-before-stall".into()),
        event: Some("ping".into()),
        data: r#"{"seq":1}"#.into(),
    })
    .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("first event timeout")
        .expect("first event");
    assert_eq!(first.event_id.as_deref(), Some("evt-before-stall"));

    // Keep tx1 alive and silent (stalled SSE stream) while /health keeps returning 200 OK.
    let stalled = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            !s.healthy
                && s.state != SidecarSlotState::Healthy
                && s.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("SSE stream idle timeout"))
        })
        .await
        .expect("stalled SSE stream drops out of Healthy");
    assert!(!stalled.healthy);

    // Wait for additional /health 200 OK probes while SSE is still disconnected (conn 2 gated)
    // and assert that /health 200 OK does NOT falsely mark the slot Healthy.
    let probes_before = server.state.health_calls.load(Ordering::SeqCst);
    server.wait_for_health_calls(probes_before + 2).await;
    let still_unhealthy = slot.summary();
    assert!(
        !still_unhealthy.healthy && still_unhealthy.state != SidecarSlotState::Healthy,
        "slot must not become Healthy on /health 200 OK while SSE is disconnected/stalled: {still_unhealthy:?}"
    );

    // Unblock connection 2 and verify reconnect propagates Last-Event-ID and recovers Healthy.
    let _ = gate2_tx.send(());
    server.wait_for_sse_connections(2).await;

    let recorded_ids = server.state.recorded_last_event_ids.lock().unwrap().clone();
    assert!(recorded_ids.len() >= 2);
    assert_eq!(recorded_ids[1].as_deref(), Some("evt-before-stall"));

    tx2.send(SseWireItem {
        id: Some("evt-after-stall".into()),
        event: Some("ping".into()),
        data: r#"{"seq":2}"#.into(),
    })
    .unwrap();
    let second = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("second event timeout")
        .expect("second event");
    assert_eq!(second.event_id.as_deref(), Some("evt-after-stall"));

    let recovered = slot
        .wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy && s.healthy && s.reconnect_count >= 1
        })
        .await
        .expect("slot recovers to Healthy after SSE reconnect");
    assert!(recovered.healthy);

    drop(tx1);
    drop(tx2);
    slot.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn integration_unauthorized_on_health_or_send_immediately_stops_open_sse_stream() {
    // 1. 401 on /health while SSE stream is open
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

        let mut cfg = fast_slot_config("auth-health-sse", server.url(), test_secret());
        cfg.heartbeat_interval = Duration::from_millis(40);
        cfg.heartbeat_timeout = Duration::from_secs(5);
        let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

        slot.wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy && s.healthy
        })
        .await
        .expect("slot healthy");

        tx.send(SseWireItem {
            id: Some("e-1".into()),
            event: Some("chat".into()),
            data: r#"{"ok":true}"#.into(),
        })
        .unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
            .await
            .expect("recv first event")
            .expect("first event");
        assert_eq!(ev.event_id.as_deref(), Some("e-1"));

        // Flip /health to 401 Unauthorized while SSE remains open.
        server.state.health_status_code.store(401, Ordering::SeqCst);

        slot.wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Failed && !s.healthy
        })
        .await
        .expect("slot enters Failed on /health 401");

        // Attempt to push another SSE event after Failed; it must never be delivered.
        let _ = tx.send(SseWireItem {
            id: Some("after-health-401".into()),
            event: Some("chat".into()),
            data: r#"{"should_not_deliver":true}"#.into(),
        });

        // The SSE loop must halt immediately and close the inbound channel without delivering
        // further events.
        let closed = tokio::time::timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("SSE loop must exit promptly on Failed");
        assert!(
            closed.is_none(),
            "no further SSE events may be delivered after Failed; got {closed:?}"
        );

        drop(tx);
        slot.stop().await.unwrap();
        server.stop().await;
    }

    // 2. 401 on outbound send_message while SSE stream is open
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

        let mut cfg = fast_slot_config("auth-send-sse", server.url(), test_secret());
        cfg.heartbeat_interval = Duration::from_secs(5);
        cfg.heartbeat_timeout = Duration::from_secs(10);
        let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

        slot.wait_for_summary(Duration::from_secs(3), |s| {
            s.state == SidecarSlotState::Healthy && s.healthy
        })
        .await
        .expect("slot healthy");

        server
            .state
            .messages_status_code
            .store(401, Ordering::SeqCst);

        let err = slot
            .send_message(SidecarOutboundMessage {
                request_id: "req-401".into(),
                kind: "reply".into(),
                thread_id: None,
                text: Some("hi".into()),
                metadata: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err, SidecarError::Unauthorized { status: 401 });
        assert_eq!(slot.summary().state, SidecarSlotState::Failed);

        // Attempt to push another SSE event after Failed; it must never be delivered.
        let _ = tx.send(SseWireItem {
            id: Some("after-send-401".into()),
            event: Some("chat".into()),
            data: r#"{"should_not_deliver":true}"#.into(),
        });

        let closed = tokio::time::timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("SSE loop must exit promptly on send_message 401");
        assert!(
            closed.is_none(),
            "no further SSE events may be delivered after send_message 401; got {closed:?}"
        );

        drop(tx);
        slot.stop().await.unwrap();
        server.stop().await;
    }
}

#[tokio::test]
async fn integration_concurrent_stop_awaits_full_drain() {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

    let (release_tx, release_rx) = oneshot::channel();
    *server.state.shutdown_release.lock().unwrap() = Some(release_rx);

    let mut cfg = fast_slot_config("conc-stop", server.url(), test_secret());
    cfg.shutdown_timeout = Duration::from_secs(5);
    let (slot, _events_rx) = SidecarSlot::start(cfg).expect("start slot");

    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Healthy && s.healthy
    })
    .await
    .expect("slot healthy");

    let slot1 = Arc::clone(&slot);
    let mut stop1 = tokio::spawn(async move { slot1.stop().await });

    // Deterministically wait until caller 1 is inside POST /shutdown.
    server.wait_for_shutdown_calls(1).await;

    let slot2 = Arc::clone(&slot);
    let mut stop2 = tokio::spawn(async move { slot2.stop().await });

    // Caller 2 must NOT return early before caller 1 finishes draining.
    let early = tokio::time::timeout(Duration::from_millis(100), &mut stop2).await;
    assert!(
        early.is_err(),
        "concurrent stop() returned before draining finished"
    );
    assert!(!stop1.is_finished());
    assert_eq!(slot.summary().state, SidecarSlotState::Stopping);

    // Release /shutdown and verify both callers finish cleanly with Stopped state.
    let _ = release_tx.send(());
    tokio::time::timeout(Duration::from_secs(3), &mut stop1)
        .await
        .expect("stop1 timeout")
        .expect("stop1 join")
        .expect("stop1 ok");
    tokio::time::timeout(Duration::from_secs(3), &mut stop2)
        .await
        .expect("stop2 timeout")
        .expect("stop2 join")
        .expect("stop2 ok");

    assert_eq!(slot.summary().state, SidecarSlotState::Stopped);
    assert_eq!(server.state.shutdown_calls.load(Ordering::SeqCst), 1);

    drop(tx);
    server.stop().await;
}

#[tokio::test]
async fn integration_empty_sse_id_resets_last_event_id_and_omits_header_on_reconnect() {
    let (tx1, rx1) = mpsc::unbounded_channel();
    let (tx2, rx2) = mpsc::unbounded_channel();
    let (tx3, rx3) = mpsc::unbounded_channel();
    let server =
        MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx1, rx2, rx3]).await;

    let mut cfg = fast_slot_config("empty-id", server.url(), test_secret());
    cfg.heartbeat_timeout = Duration::from_secs(5);
    let (slot, mut events_rx) = SidecarSlot::start(cfg).expect("start slot");

    server.wait_for_sse_connections(1).await;

    // 1. Set last_event_id to "evt-set".
    tx1.send(SseWireItem {
        id: Some("evt-set".into()),
        event: Some("chat".into()),
        data: r#"{"step":1}"#.into(),
    })
    .unwrap();
    let e1 = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("e1 timeout")
        .expect("e1");
    assert_eq!(e1.event_id.as_deref(), Some("evt-set"));
    assert_eq!(slot.summary().last_event_id.as_deref(), Some("evt-set"));

    // 2. Explicit empty `id:` field resets last_event_id to None.
    tx1.send(SseWireItem {
        id: Some(String::new()),
        event: Some("chat".into()),
        data: r#"{"step":2}"#.into(),
    })
    .unwrap();
    let e2 = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("e2 timeout")
        .expect("e2");
    assert_eq!(e2.event_id, None);
    assert_eq!(
        slot.summary().last_event_id,
        None,
        "explicit empty id: must reset slot last_event_id to None"
    );

    // 3. Reconnect after reset must NOT send Last-Event-ID header.
    drop(tx1);
    server.wait_for_sse_connections(2).await;

    {
        let recorded = server.state.recorded_last_event_ids.lock().unwrap().clone();
        assert!(recorded.len() >= 2);
        assert_eq!(recorded[0], None);
        assert_eq!(
            recorded[1], None,
            "reconnect after empty id: reset must not send Last-Event-ID"
        );
    }

    // 4. Set an id on conn 2, reconnect to conn 3, send a frame with NO id: field, and verify
    //    the prior id is preserved (distinguishing absent id: from explicit empty id:).
    tx2.send(SseWireItem {
        id: Some("evt-keep".into()),
        event: Some("chat".into()),
        data: r#"{"step":3}"#.into(),
    })
    .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("e3 timeout")
        .expect("e3");
    drop(tx2);

    server.wait_for_sse_connections(3).await;
    tx3.send(SseWireItem {
        id: None,
        event: Some("chat".into()),
        data: r#"{"step":4}"#.into(),
    })
    .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), events_rx.recv())
        .await
        .expect("e4 timeout")
        .expect("e4");
    assert_eq!(
        slot.summary().last_event_id.as_deref(),
        Some("evt-keep"),
        "frame with no id: field must preserve existing last_event_id"
    );

    drop(tx3);
    slot.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test]
async fn integration_registry_register_after_shutdown_all_fails_closed() {
    let (_tx, rx) = mpsc::unbounded_channel();
    let server = MockSidecarServer::start_with_streams(TEST_SECRET_VALUE, vec![rx]).await;

    let registry = SidecarRegistry::new();
    let (slot, _events) = registry
        .register(fast_slot_config(
            "before-close",
            server.url(),
            test_secret(),
        ))
        .expect("register before shutdown_all");
    slot.wait_for_summary(Duration::from_secs(3), |s| {
        s.state == SidecarSlotState::Healthy
    })
    .await
    .expect("slot healthy");

    registry.shutdown_all().await.unwrap();
    assert!(registry.is_empty());

    let err = registry
        .register(fast_slot_config("after-close", server.url(), test_secret()))
        .unwrap_err();
    assert_eq!(err, SidecarError::SlotStopped);
    assert!(registry.is_empty());

    server.stop().await;
}
