//! Outbound webhook tests (B-07): payloads, signing, backoff, bus, and the dispatcher end to end
//! against a loopback receiver ([test_support::Receiver]) under
//! [NetGuard::isolated_test_loopback]. Retry timing uses an injected clock, never sleeps; the only
//! waits are bounded polls for a request the worker task sends.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{
    BoardEpoch, BoardEvent, BoardEventId, BoardEventKind, BoardId, BoardPrincipal, BoardProvenance,
    LogLine, ThreadCard, ThreadId,
};
use serde_json::{Value, json};

use super::dispatcher::Clock;
use super::test_support::Receiver;
use super::*;
use crate::gateway::webhooks::WebhookSecret;
use crate::secrets::store::FileSecretStore;

const SECRET: &str = "test-signing-secret-0123456789";
const T0: u64 = 1_800_000_000_000;

fn no_redact(text: &str) -> String {
    text.to_owned()
}

fn card(kind: &str) -> ThreadCard {
    serde_json::from_value(json!({
        "appliedSeq": 1,
        "botId": null,
        "cardSeq": 1,
        "children": { "running": 0, "total": 0 },
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "example" },
            "runtimeMode": "auto",
            "cwd": "example"
        },
        "engineRef": null,
        "epoch": "example",
        "followUpMode": "steer",
        "id": "thr_1",
        "kind": kind,
        "needsYou": null,
        "parent": null,
        "projectId": null,
        "status": "idle",
        "title": "Fix the build",
        "updatedAt": "2026-12-12T10:00:00Z",
        "latestAnswerExcerpt": "",
        "archivedAt": null
    }))
    .expect("card")
}

fn line(seq: u64, event: Value) -> LogLine {
    let mut line = json!({ "at": "2026-12-12T10:00:00Z", "seq": seq, "v": 1 });
    line.as_object_mut()
        .unwrap()
        .extend(event.as_object().unwrap().clone());
    serde_json::from_value(line).expect("log line")
}

fn finished(run: &str, outcome: &str, reason: Option<&str>) -> Value {
    let mut v = json!({ "type": "run.finished", "runId": run, "outcome": outcome });
    if let Some(reason) = reason {
        v["reason"] = json!(reason);
    }
    v
}

fn opened(request: &str, kind: &str, summary: &str) -> Value {
    json!({ "type": "request.opened", "requestId": request, "runId": "run_1", "itemId": null,
            "kind": kind, "summary": summary })
}

fn board_event(kind: BoardEventKind, urgent: bool, text: &str) -> BoardEvent {
    BoardEvent {
        channel: None,
        outcome_id: None,
        board_id: BoardId::new("brd_1"),
        epoch: BoardEpoch::new("epoch"),
        seq: 7,
        event_id: BoardEventId::new("bev_1"),
        author: BoardPrincipal::Person,
        kind,
        text: text.into(),
        to: vec![],
        broadcast: false,
        reply_to: None,
        root_event_id: BoardEventId::new("bev_1"),
        hop: 0,
        membership_generation: 1,
        urgent,
        attachment_ids: vec![],
        provenance: BoardProvenance::Trusted,
        created_at: "2026-12-12T10:00:00Z".into(),
        client_request_id: None,
        system: None,
    }
}

/// The run and approval events of a batch (the general thread events are tested in
/// thread_events_tests.rs).
fn run_events(events: Vec<OutboundEvent>) -> Vec<OutboundEvent> {
    events
        .into_iter()
        .filter(|e| {
            matches!(
                e.kind,
                OutboundEventKind::RunCompleted
                    | OutboundEventKind::RunFailed
                    | OutboundEventKind::ApprovalRequested
            )
        })
        .collect()
}

// ---- payloads -------------------------------------------------------------------------------

#[test]
fn run_and_approval_lines_map_to_their_kinds_only() {
    let id = ThreadId::new("thr_1");
    let lines = vec![
        line(1, finished("run_ok", "completed", None)),
        line(2, finished("run_bad", "failed", Some("boom"))),
        line(3, finished("run_stop", "interrupted", None)),
        line(4, opened("req_a", "approval", "run rm -rf build")),
        line(5, opened("req_q", "question", "which branch?")),
    ];
    let events = run_events(events_for_log_lines(
        &id,
        &card("user"),
        &lines,
        T0,
        &no_redact,
    ));
    let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            OutboundEventKind::RunCompleted,
            OutboundEventKind::RunFailed,
            OutboundEventKind::ApprovalRequested
        ]
    );
    assert_eq!(events[0].data["runId"], "run_ok");
    assert_eq!(events[0].data["threadId"], "thr_1");
    assert_eq!(events[0].data["outcome"], "completed");
    assert_eq!(events[0].data["title"], "Fix the build");
    assert!(events[0].data.get("reason").is_none());
    assert_eq!(events[1].data["reason"], "boom");
    assert_eq!(events[2].data["requestId"], "req_a");
    assert_eq!(events[2].data["summary"], "run rm -rf build");
    // Same fact, same id; different facts, different ids.
    let again = run_events(events_for_log_lines(
        &id,
        &card("user"),
        &lines,
        T0 + 5,
        &no_redact,
    ));
    assert_eq!(events[0].id, again[0].id);
    assert_ne!(events[0].id, events[1].id);
    assert!(events[0].id.starts_with("evt_") && events[0].id.len() == 36);
}

#[test]
fn payload_text_is_redacted_and_clamped() {
    let id = ThreadId::new("thr_1");
    let long = "x".repeat(MAX_TEXT_CHARS + 50);
    let redact = |text: &str| text.replace("hunter2", "[redacted]");
    let lines = vec![
        line(
            1,
            finished("run_1", "failed", Some("password hunter2 leaked")),
        ),
        line(2, opened("req_1", "approval", &long)),
    ];
    let events = run_events(events_for_log_lines(
        &id,
        &card("user"),
        &lines,
        T0,
        &redact,
    ));
    let reason = events[0].data["reason"].as_str().unwrap();
    assert!(!reason.contains("hunter2"), "{reason}");
    assert!(reason.contains("[redacted]"));
    let summary = events[1].data["summary"].as_str().unwrap();
    assert_eq!(summary.chars().count(), MAX_TEXT_CHARS + 1);
    assert!(summary.ends_with('…'));
    // Generic secret patterns are caught even when the host redactor misses them.
    let token = format!("ghp_{}", "a".repeat(36));
    let text = bounded_text(&format!("token {token}"), &no_redact);
    assert!(!text.contains(&token), "{text}");
}

#[test]
fn board_alerts_are_emergencies_blocked_or_urgent_posts() {
    for (kind, urgent, alert) in [
        (BoardEventKind::Emergency, false, true),
        (BoardEventKind::Blocked, false, true),
        (BoardEventKind::Ask, true, true),
        (BoardEventKind::Progress, true, true),
        (BoardEventKind::Progress, false, false),
        (BoardEventKind::Done, false, false),
        (BoardEventKind::Ask, false, false),
    ] {
        let event = board_alert_event(&board_event(kind.clone(), urgent, "help"), T0, &no_redact);
        assert_eq!(event.is_some(), alert, "{kind:?} urgent={urgent}");
    }
    let event = board_alert_event(
        &board_event(BoardEventKind::Emergency, false, "prod is down"),
        T0,
        &no_redact,
    )
    .unwrap();
    assert_eq!(event.kind, OutboundEventKind::BoardAlert);
    assert_eq!(event.data["boardId"], "brd_1");
    assert_eq!(event.data["eventId"], "bev_1");
    assert_eq!(event.data["kind"], "emergency");
    assert_eq!(event.data["author"]["kind"], "person");
    assert_eq!(event.data["text"], "prod is down");
}

#[test]
fn routine_payload_and_envelope() {
    let event = routine_fired_event(
        RoutineFiring {
            task_id: "task_1",
            task_name: "Nightly triage",
            firing_id: "fire_1",
            thread_id: "thr_9",
            run_id: Some("run_9"),
            dispatch_status: "accepted",
            trigger: "schedule",
        },
        T0,
        &no_redact,
    );
    assert_eq!(event.kind, OutboundEventKind::RoutineFired);
    let body: Value = serde_json::from_slice(&event.body()).unwrap();
    assert_eq!(body["type"], "routine.fired");
    assert_eq!(body["id"], event.id.as_str());
    assert_eq!(body["createdAtMs"], T0);
    assert_eq!(body["data"]["routineId"], "task_1");
    assert_eq!(body["data"]["routineName"], "Nightly triage");
    assert_eq!(body["data"]["firingId"], "fire_1");
    assert_eq!(body["data"]["runId"], "run_9");
    assert_eq!(body["data"]["trigger"], "schedule");
}

#[test]
fn event_kinds_round_trip_their_wire_names() {
    for kind in OutboundEventKind::ALL {
        assert_eq!(OutboundEventKind::parse(kind.as_str()), Some(kind));
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
    }
    assert_eq!(OutboundEventKind::parse("run.started"), None);
}

// ---- signing and backoff --------------------------------------------------------------------

#[test]
fn signatures_verify_and_reject_tampering() {
    let secret = WebhookSecret::new(SECRET).unwrap();
    let body = br#"{"id":"evt_1"}"#;
    let ts = T0 / 1000;
    let header = sign_payload(&secret, ts, body);
    assert!(header.starts_with(SIGNATURE_PREFIX));
    assert_eq!(header.len(), SIGNATURE_PREFIX.len() + 64);
    assert!(verify_signature(&secret, ts, body, &header, ts + 10, 300));
    assert!(!verify_signature(
        &secret,
        ts,
        br#"{"id":"evt_2"}"#,
        &header,
        ts,
        300
    ));
    assert!(!verify_signature(&secret, ts + 1, body, &header, ts, 300));
    let other = WebhookSecret::new("another-secret-0123456789").unwrap();
    assert!(!verify_signature(&other, ts, body, &header, ts, 300));
    assert!(!verify_signature(&secret, ts, body, &header, ts + 301, 300));
    // Interoperates with the inbound gateway's Standard scheme helper.
    assert_eq!(
        header,
        crate::gateway::webhooks::compute_webhook_signature(
            &secret,
            Some(&ts.to_string()),
            body,
            goat2_contracts::WebhookSignatureEncoding::Hex,
            Some("v1="),
        )
    );
}

#[test]
fn backoff_doubles_per_retry_with_bounded_jitter() {
    let expected = [30_000, 60_000, 120_000, 240_000, 480_000];
    for (i, base) in expected.iter().enumerate() {
        let retry = u32::try_from(i).unwrap() + 1;
        assert_eq!(retry_delay_ms(retry, 0.0), *base);
        assert_eq!(retry_delay_ms(retry, 1.0), base + base / 5);
        let mid = retry_delay_ms(retry, 0.5);
        assert!(mid > *base && mid < base + base / 5);
    }
    assert_eq!(retry_delay_ms(30, 0.0), BACKOFF_CAP_MS);
    assert_eq!(retry_delay_ms(1, f64::NAN), BACKOFF_BASE_MS);
    assert_eq!(
        retry_delay_ms(1, 7.0),
        BACKOFF_BASE_MS + BACKOFF_BASE_MS / 5
    );
    assert_eq!(MAX_ATTEMPTS, 6);
    for status in [408, 425, 429, 500, 502, 503, 599] {
        assert!(is_retryable_status(status), "{status}");
    }
    for status in [400, 401, 403, 404, 410, 422] {
        assert!(!is_retryable_status(status), "{status}");
    }
}

#[tokio::test]
async fn bus_is_silent_until_active_and_counts_drops() {
    let (bus, mut rx) = OutboundEventBus::channel(1);
    let event = || OutboundEvent::new(OutboundEventKind::RunCompleted, &["a"], T0, json!({}));
    assert!(!bus.publish(event()));
    assert!(rx.try_recv().is_err());
    bus.set_active(true);
    assert!(bus.publish(event()));
    assert!(!bus.publish(event()));
    assert_eq!(bus.dropped_count(), 1);
    assert_eq!(
        rx.recv().await.unwrap().kind,
        OutboundEventKind::RunCompleted
    );
}

// ---- dispatcher end to end ------------------------------------------------------------------

struct Harness {
    _dir: tempfile::TempDir,
    dispatcher: Arc<OutboundWebhookDispatcher>,
    rx: Option<tokio::sync::mpsc::Receiver<OutboundEvent>>,
    clock: Arc<AtomicU64>,
    db: std::path::PathBuf,
    secrets_dir: std::path::PathBuf,
}

fn open_store(db: &std::path::Path, secrets_dir: &std::path::Path) -> Arc<OutboundWebhookStore> {
    let secrets = FileSecretStore::open(secrets_dir.to_path_buf()).unwrap();
    Arc::new(OutboundWebhookStore::open(db, Arc::new(secrets)).unwrap())
}

fn fake_clock(clock: &Arc<AtomicU64>) -> Clock {
    let clock = Arc::clone(clock);
    Arc::new(move || clock.load(Ordering::SeqCst))
}

fn harness_with(guard: NetGuard) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("outbound_webhooks.sqlite");
    let secrets_dir = dir.path().join("secrets");
    let clock = Arc::new(AtomicU64::new(T0));
    let (dispatcher, rx) = OutboundWebhookDispatcher::new(
        open_store(&db, &secrets_dir),
        guard,
        fake_clock(&clock),
        DispatcherConfig::default(),
    )
    .unwrap();
    Harness {
        _dir: dir,
        dispatcher,
        rx: Some(rx),
        clock,
        db,
        secrets_dir,
    }
}

fn harness() -> Harness {
    harness_with(NetGuard::isolated_test_loopback())
}

impl Harness {
    fn subscribe(&self, url: &str, events: &[&str]) -> String {
        self.dispatcher
            .create_subscription(CreateSubscription {
                name: Some("test".into()),
                url: url.into(),
                events: events.iter().map(|e| (*e).to_owned()).collect(),
                secret: Some(SECRET.into()),
                enabled: true,
                payload: Default::default(),
            })
            .unwrap()
            .subscription
            .id
    }

    fn advance_to(&self, at: u64) {
        self.clock.store(at, Ordering::SeqCst);
    }

    fn only_delivery(&self, sub: &str) -> DeliveryRecord {
        let list = self.dispatcher.store().deliveries_for(sub, 10).unwrap();
        assert_eq!(list.len(), 1, "{list:?}");
        list.into_iter().next().unwrap()
    }
}

fn completed_event(run: &str) -> OutboundEvent {
    let lines = vec![line(1, finished(run, "completed", None))];
    events_for_log_lines(
        &ThreadId::new("thr_1"),
        &card("user"),
        &lines,
        T0,
        &no_redact,
    )
    .into_iter()
    .find(|e| e.kind == OutboundEventKind::RunCompleted)
    .unwrap()
}

#[tokio::test]
async fn delivers_signed_payload_and_logs_the_attempt() {
    let receiver = Receiver::start().await.unwrap();
    let h = harness();
    let sub = h.subscribe(&receiver.url("/hooks/goat?token=abc"), &["run.completed"]);
    let event = completed_event("run_1");
    assert_eq!(h.dispatcher.ingest(&event).unwrap(), 1);
    assert_eq!(h.dispatcher.run_due().await, 1);

    let requests = receiver.requests();
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/hooks/goat?token=abc");
    assert_eq!(req.body, event.body());
    assert_eq!(req.header("content-type"), Some("application/json"));
    assert_eq!(req.header("user-agent"), Some(USER_AGENT));
    assert_eq!(req.header(EVENT_HEADER), Some("run.completed"));
    assert_eq!(req.header(EVENT_ID_HEADER), Some(event.id.as_str()));
    assert_eq!(req.header(ATTEMPT_HEADER), Some("1"));
    let ts: u64 = req.header(TIMESTAMP_HEADER).unwrap().parse().unwrap();
    assert_eq!(ts, T0 / 1000);
    let secret = WebhookSecret::new(SECRET).unwrap();
    assert!(verify_signature(
        &secret,
        ts,
        &req.body,
        req.header(SIGNATURE_HEADER).unwrap(),
        ts,
        300
    ));

    let delivery = h.only_delivery(&sub);
    assert_eq!(req.header(DELIVERY_HEADER), Some(delivery.id.as_str()));
    assert_eq!(delivery.status, DeliveryStatus::Succeeded);
    assert_eq!(delivery.attempts, 1);
    assert_eq!(delivery.last_status_code, Some(200));
    assert_eq!(delivery.last_error, None);
    assert!(delivery.last_latency_ms.is_some());
    let attempts = h.dispatcher.store().attempts_for(&delivery.id).unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].outcome, AttemptOutcome::Succeeded);
    assert_eq!(attempts[0].status_code, Some(200));

    // The same event again fans out to nothing new.
    assert_eq!(h.dispatcher.ingest(&event).unwrap(), 0);
    assert_eq!(h.dispatcher.run_due().await, 0);
}

#[tokio::test]
async fn retries_five_times_with_exponential_backoff_then_fails() {
    let receiver = Receiver::start().await.unwrap();
    receiver.set_fallback(503, &[]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/flaky"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();

    let mut now = T0;
    for attempt in 1..=MAX_ATTEMPTS {
        assert_eq!(h.dispatcher.run_due().await, 1, "attempt {attempt}");
        let delivery = h.only_delivery(&sub);
        assert_eq!(delivery.attempts, attempt);
        assert_eq!(delivery.last_status_code, Some(503));
        assert_eq!(delivery.last_error.as_deref(), Some("http_503"));
        if attempt < MAX_ATTEMPTS {
            assert_eq!(delivery.status, DeliveryStatus::Pending);
            let base = retry_delay_ms(attempt, 0.0);
            let delay = delivery.next_attempt_at_ms - now;
            assert!(
                delay >= base && delay <= base + base / 5,
                "attempt {attempt}: delay {delay} outside [{base}, {}]",
                base + base / 5
            );
            // Not due a millisecond early.
            h.advance_to(delivery.next_attempt_at_ms - 1);
            assert_eq!(h.dispatcher.run_due().await, 0);
            now = delivery.next_attempt_at_ms;
            h.advance_to(now);
        } else {
            assert_eq!(delivery.status, DeliveryStatus::Failed);
        }
    }
    h.advance_to(now + BACKOFF_CAP_MS * 10);
    assert_eq!(h.dispatcher.run_due().await, 0);
    assert_eq!(receiver.requests().len(), 6);
    let attempts: Vec<_> = receiver
        .requests()
        .iter()
        .map(|r| r.header(ATTEMPT_HEADER).unwrap().to_owned())
        .collect();
    assert_eq!(attempts, ["1", "2", "3", "4", "5", "6"]);
    let delivery = h.only_delivery(&sub);
    let log = h.dispatcher.store().attempts_for(&delivery.id).unwrap();
    let outcomes: Vec<_> = log.iter().map(|a| a.outcome).collect();
    assert_eq!(
        outcomes,
        [
            AttemptOutcome::Retrying,
            AttemptOutcome::Retrying,
            AttemptOutcome::Retrying,
            AttemptOutcome::Retrying,
            AttemptOutcome::Retrying,
            AttemptOutcome::Failed
        ]
    );
    // Every attempt carries the same delivery id (receiver dedupe key).
    let ids: std::collections::BTreeSet<_> = receiver
        .requests()
        .iter()
        .map(|r| r.header(DELIVERY_HEADER).unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 1);
}

#[tokio::test]
async fn recovers_after_transient_failures() {
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(500, &[]);
    receiver.push_response(429, &[]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/x"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    for _ in 0..3 {
        assert_eq!(h.dispatcher.run_due().await, 1);
        let d = h.only_delivery(&sub);
        h.advance_to(d.next_attempt_at_ms);
    }
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Succeeded);
    assert_eq!(d.attempts, 3);
    assert_eq!(d.last_status_code, Some(200));
}

#[tokio::test]
async fn client_errors_fail_without_retry() {
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(410, &[]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/gone"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    assert_eq!(h.dispatcher.run_due().await, 1);
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Failed);
    assert_eq!(d.attempts, 1);
    assert_eq!(d.last_error.as_deref(), Some("http_410"));
}

#[tokio::test]
async fn retry_after_hint_is_honoured_within_its_cap() {
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(429, &[("retry-after", "86400")]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/slow"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    h.dispatcher.run_due().await;
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Pending);
    assert_eq!(d.next_attempt_at_ms, T0 + RETRY_AFTER_CAP_MS);
}

#[tokio::test]
async fn unreachable_target_is_a_retryable_value_free_error() {
    // Bind and drop a listener: the port refuses connections.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let h = harness();
    let sub = h.subscribe(
        &format!("http://127.0.0.1:{port}/secret-path"),
        &["run.completed"],
    );
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    h.dispatcher.run_due().await;
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Pending);
    let error = d.last_error.unwrap();
    assert!(
        ["connect_failed", "request_failed", "timeout"].contains(&error.as_str()),
        "{error}"
    );
    assert_eq!(d.last_status_code, None);
}

#[tokio::test]
async fn strict_guard_refuses_private_targets_at_create_and_at_delivery() {
    let receiver = Receiver::start().await.unwrap();
    // Production policy refuses loopback, private and metadata targets when they are registered.
    let strict = harness_with(NetGuard::strict());
    for url in [
        receiver.url("/x"),
        format!("https://{}/x", receiver.addr()),
        "https://169.254.169.254/latest/meta-data".to_owned(),
        "https://10.0.0.5/hook".to_owned(),
        "https://localhost/hook".to_owned(),
        "https://user:pw@example.com/hook".to_owned(),
    ] {
        let error = strict
            .dispatcher
            .create_subscription(CreateSubscription {
                name: None,
                url: url.clone(),
                events: vec!["run.completed".into()],
                secret: Some(SECRET.into()),
                enabled: true,
                payload: Default::default(),
            })
            .unwrap_err();
        assert!(
            matches!(error, OutboundWebhookError::InvalidUrl(_)),
            "{url}: {error:?}"
        );
        assert!(!error.to_string().contains("169.254"), "{error}");
        assert!(!error.to_string().contains("pw"), "{error}");
    }

    // A subscription stored under the test policy is still re-checked on every attempt: the
    // production policy refuses it before any connection is made, and for good.
    let h = harness();
    let sub = h.subscribe(&receiver.url("/x"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    let (strict_dispatcher, _rx) = OutboundWebhookDispatcher::new(
        Arc::clone(h.dispatcher.store()),
        NetGuard::strict(),
        fake_clock(&h.clock),
        DispatcherConfig::default(),
    )
    .unwrap();
    assert_eq!(strict_dispatcher.run_due().await, 1);
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Failed);
    assert_eq!(d.attempts, 1);
    assert_eq!(d.last_error.as_deref(), Some("scheme_not_allowed"));
    assert!(receiver.requests().is_empty());
}

#[tokio::test]
async fn redirects_are_rechecked_and_bounded() {
    // To the metadata service: refused, never followed.
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(
        307,
        &[("location", "http://169.254.169.254/latest/meta-data")],
    );
    let h = harness();
    let sub = h.subscribe(&receiver.url("/a"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    h.dispatcher.run_due().await;
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Failed);
    assert_eq!(d.last_error.as_deref(), Some("ssrf_blocked"));
    assert_eq!(receiver.requests().len(), 1);

    // A method-preserving redirect to an allowed target is followed with the same signed body.
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(308, &[("location", "/moved")]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/old"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    h.dispatcher.run_due().await;
    let requests = receiver.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].path, "/moved");
    assert_eq!(requests[1].method, "POST");
    assert_eq!(requests[1].body, requests[0].body);
    assert_eq!(h.only_delivery(&sub).status, DeliveryStatus::Succeeded);

    // A redirect loop stops after max_redirects hops.
    let receiver = Receiver::start().await.unwrap();
    receiver.set_fallback(307, &[("location", "/loop")]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/loop"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    h.dispatcher.run_due().await;
    assert_eq!(
        receiver.requests().len(),
        DispatcherConfig::default().max_redirects + 1
    );
    let d = h.only_delivery(&sub);
    assert_eq!(d.last_error.as_deref(), Some("too_many_redirects"));
    assert_eq!(d.status, DeliveryStatus::Failed);

    // Other redirects are not followed (a POST would turn into a GET).
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(302, &[("location", "/elsewhere")]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/p"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    h.dispatcher.run_due().await;
    assert_eq!(receiver.requests().len(), 1);
    assert_eq!(
        h.only_delivery(&sub).last_error.as_deref(),
        Some("redirect_not_followed")
    );
}

#[tokio::test]
async fn delivery_log_survives_restart_and_in_flight_work_resumes() {
    let receiver = Receiver::start().await.unwrap();
    let h = harness();
    let sub = h.subscribe(&receiver.url("/x"), &["run.completed", "run.failed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    // A crash right after the claim leaves the delivery in flight.
    let claimed = h.dispatcher.store().claim_due(T0, 10).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].status, DeliveryStatus::InFlight);
    let (db, secrets_dir, clock) = (h.db.clone(), h.secrets_dir.clone(), Arc::clone(&h.clock));
    let Harness {
        dispatcher, _dir, ..
    } = h;
    drop(dispatcher);

    let store = open_store(&db, &secrets_dir);
    let subs = store.list_subscriptions().unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(
        subs[0].events,
        [
            OutboundEventKind::RunCompleted,
            OutboundEventKind::RunFailed
        ]
    );
    let (dispatcher, _rx) = OutboundWebhookDispatcher::new(
        store,
        NetGuard::isolated_test_loopback(),
        fake_clock(&clock),
        DispatcherConfig::default(),
    )
    .unwrap();
    assert!(dispatcher.bus().is_active());
    assert_eq!(dispatcher.run_due().await, 1);
    assert_eq!(receiver.requests().len(), 1);
    let deliveries = dispatcher.deliveries(&sub, 10).unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].status, "succeeded");
    assert_eq!(deliveries[0].attempt_log.len(), 1);
    assert_eq!(deliveries[0].attempt_log[0].status_code, Some(200));
    drop(_dir);
}

#[tokio::test]
async fn bus_events_reach_subscribers_through_the_worker() {
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (dispatcher, rx) = OutboundWebhookDispatcher::new(
        open_store(&dir.path().join("o.sqlite"), &dir.path().join("secrets")),
        NetGuard::isolated_test_loopback(),
        dispatcher::system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    assert!(!dispatcher.bus().is_active());
    dispatcher
        .create_subscription(CreateSubscription {
            name: None,
            url: receiver.url("/bus"),
            events: vec!["board.alert".into()],
            secret: Some(SECRET.into()),
            enabled: true,
            payload: Default::default(),
        })
        .unwrap();
    assert!(dispatcher.bus().is_active());
    dispatcher.spawn(rx);
    let alert = board_alert_event(
        &board_event(BoardEventKind::Blocked, false, "stuck"),
        T0,
        &no_redact,
    )
    .unwrap();
    // Not subscribed: the bus turns it away, so it is never queued or delivered.
    assert!(!dispatcher.bus().publish(completed_event("run_x")));
    assert!(dispatcher.bus().publish(alert.clone()));
    let seen = receiver.wait_for(1, Duration::from_secs(10)).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].header(EVENT_HEADER), Some("board.alert"));
    assert_eq!(seen[0].body, alert.body());
    dispatcher.shutdown().await;
    // After shutdown the bus turns publishers away and nothing more is sent.
    assert!(!dispatcher.bus().is_active());
    assert!(!dispatcher.bus().publish(alert));
}

#[tokio::test]
async fn subscription_api_never_returns_secrets_or_url_paths() {
    let receiver = Receiver::start().await.unwrap();
    let h = harness();
    let created = h
        .dispatcher
        .create_subscription(CreateSubscription {
            name: Some("ci".into()),
            url: receiver.url("/T000/B000/XXXXsecretpath?sig=querysecret"),
            events: vec![
                "run.failed".into(),
                "run.failed".into(),
                "approval.requested".into(),
            ],
            secret: None,
            enabled: true,
            payload: Default::default(),
        })
        .unwrap();
    let generated = created.secret.clone().unwrap();
    assert!(generated.starts_with("whsec_") && generated.len() > 40);
    assert_eq!(
        created.subscription.events,
        [
            OutboundEventKind::RunFailed,
            OutboundEventKind::ApprovalRequested
        ]
    );
    assert_eq!(
        created.subscription.url,
        format!("http://{}", receiver.addr())
    );
    assert!(!format!("{created:?}").contains(&generated));

    let listed = serde_json::to_string(&h.dispatcher.list_subscriptions().unwrap()).unwrap();
    for needle in [generated.as_str(), "secretpath", "querysecret", SECRET] {
        assert!(!listed.contains(needle), "{needle} leaked: {listed}");
    }
    let secrets = h
        .dispatcher
        .store()
        .subscription_secrets(&created.subscription.id)
        .unwrap()
        .unwrap();
    assert!(!format!("{secrets:?}").contains(&generated));
    let input = CreateSubscription {
        name: None,
        url: "https://example.com/path-secret".into(),
        events: vec![],
        secret: Some("input-secret-value-123".into()),
        enabled: true,
        payload: Default::default(),
    };
    let debug = format!("{input:?}");
    assert!(
        !debug.contains("input-secret") && !debug.contains("path-secret"),
        "{debug}"
    );

    // The generated secret signs deliveries.
    let failed = events_for_log_lines(
        &ThreadId::new("thr_1"),
        &card("user"),
        &[line(1, finished("run_2", "failed", Some("x")))],
        T0,
        &no_redact,
    )
    .into_iter()
    .find(|e| e.kind == OutboundEventKind::RunFailed)
    .unwrap();
    h.dispatcher.ingest(&failed).unwrap();
    h.dispatcher.run_due().await;
    let req = &receiver.requests()[0];
    let ts: u64 = req.header(TIMESTAMP_HEADER).unwrap().parse().unwrap();
    let secret = WebhookSecret::new(generated.into_bytes()).unwrap();
    assert!(verify_signature(
        &secret,
        ts,
        &req.body,
        req.header(SIGNATURE_HEADER).unwrap(),
        ts,
        0
    ));
    let deliveries = serde_json::to_string(
        &h.dispatcher
            .deliveries(&created.subscription.id, 10)
            .unwrap(),
    )
    .unwrap();
    assert!(!deliveries.contains("secretpath") && !deliveries.contains("querysecret"));
}

#[tokio::test]
async fn subscription_validation_and_lifecycle() {
    let receiver = Receiver::start().await.unwrap();
    let h = harness();
    let make = |events: Vec<&str>, secret: Option<&str>, name: Option<String>| CreateSubscription {
        name,
        url: receiver.url("/v"),
        events: events.into_iter().map(str::to_owned).collect(),
        secret: secret.map(str::to_owned),
        enabled: true,
        payload: Default::default(),
    };
    let err = |input| h.dispatcher.create_subscription(input).unwrap_err().code();
    assert_eq!(err(make(vec![], Some(SECRET), None)), "no_events");
    assert_eq!(
        err(make(vec!["run.started"], Some(SECRET), None)),
        "unknown_event"
    );
    assert_eq!(
        err(make(vec!["run.completed"], Some("short"), None)),
        "invalid_secret"
    );
    assert_eq!(
        err(make(
            vec!["run.completed"],
            Some(&"s".repeat(MAX_SECRET_BYTES + 1)),
            None
        )),
        "invalid_secret"
    );
    assert_eq!(
        err(make(
            vec!["run.completed"],
            Some(SECRET),
            Some("n".repeat(200))
        )),
        "invalid_name"
    );
    assert!(!h.dispatcher.bus().is_active());

    let sub = h.subscribe(&receiver.url("/v"), &["run.completed"]);
    assert!(h.dispatcher.bus().is_active());
    let view = h.dispatcher.set_enabled(&sub, false).unwrap();
    assert!(!view.enabled);
    assert!(!h.dispatcher.bus().is_active());
    // A disabled subscription gets nothing.
    assert_eq!(h.dispatcher.ingest(&completed_event("run_1")).unwrap(), 0);
    h.dispatcher.set_enabled(&sub, true).unwrap();
    assert_eq!(h.dispatcher.ingest(&completed_event("run_2")).unwrap(), 1);
    h.dispatcher.delete_subscription(&sub).unwrap();
    assert!(!h.dispatcher.bus().is_active());
    assert_eq!(
        h.dispatcher.delete_subscription(&sub).unwrap_err(),
        OutboundWebhookError::NotFound
    );
    assert_eq!(
        h.dispatcher.deliveries(&sub, 10).unwrap_err(),
        OutboundWebhookError::NotFound
    );
    assert_eq!(
        h.dispatcher.set_enabled("owh_missing", true).unwrap_err(),
        OutboundWebhookError::NotFound
    );
    // Deleted with its queue: nothing left to send.
    assert_eq!(h.dispatcher.run_due().await, 0);
    assert!(receiver.requests().is_empty());
    let _ = &h.rx;
}

#[tokio::test]
async fn disabling_pauses_queued_retries_and_resuming_sends_them() {
    let receiver = Receiver::start().await.unwrap();
    receiver.push_response(503, &[]);
    let h = harness();
    let sub = h.subscribe(&receiver.url("/pause"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    assert_eq!(h.dispatcher.run_due().await, 1);
    let retry_at = h.only_delivery(&sub).next_attempt_at_ms;
    h.dispatcher.set_enabled(&sub, false).unwrap();
    h.advance_to(retry_at + BACKOFF_CAP_MS);
    // Paused: the due retry is neither claimed nor sent.
    assert_eq!(h.dispatcher.run_due().await, 0);
    assert_eq!(receiver.requests().len(), 1);
    let paused = h.only_delivery(&sub);
    assert_eq!(paused.status, DeliveryStatus::Pending);
    assert_eq!(paused.attempts, 1);
    // Resumed: it goes out.
    h.dispatcher.set_enabled(&sub, true).unwrap();
    assert_eq!(h.dispatcher.run_due().await, 1);
    assert_eq!(receiver.requests().len(), 2);
    assert_eq!(h.only_delivery(&sub).status, DeliveryStatus::Succeeded);
}

#[tokio::test]
async fn a_delivery_claimed_before_a_disable_is_handed_back_unsent() {
    let receiver = Receiver::start().await.unwrap();
    let h = harness();
    let sub = h.subscribe(&receiver.url("/race"), &["run.completed"]);
    h.dispatcher.ingest(&completed_event("run_1")).unwrap();
    let claimed = h.dispatcher.store().claim_due(T0, 1).unwrap();
    assert_eq!(claimed.len(), 1);
    h.dispatcher.set_enabled(&sub, false).unwrap();
    h.dispatcher
        .attempt(claimed.into_iter().next().unwrap())
        .await;
    assert!(receiver.requests().is_empty());
    let d = h.only_delivery(&sub);
    assert_eq!(d.status, DeliveryStatus::Pending);
    assert_eq!(d.attempts, 0);
    assert!(h.dispatcher.store().attempts_for(&d.id).unwrap().is_empty());
}

#[tokio::test]
async fn shutdown_persists_accepted_events_and_stops_the_worker() {
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (dispatcher, rx) = OutboundWebhookDispatcher::new(
        open_store(&dir.path().join("o.sqlite"), &dir.path().join("secrets")),
        NetGuard::isolated_test_loopback(),
        dispatcher::system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    let sub = dispatcher
        .create_subscription(CreateSubscription {
            name: None,
            url: receiver.url("/stop"),
            events: vec!["run.completed".into()],
            secret: Some(SECRET.into()),
            enabled: true,
            payload: Default::default(),
        })
        .unwrap()
        .subscription
        .id;
    dispatcher.spawn(rx);
    for run in ["run_a", "run_b", "run_c"] {
        assert!(dispatcher.bus().publish(completed_event(run)));
    }
    dispatcher.shutdown().await;
    // Every accepted event was persisted before the worker stopped, sent or not.
    assert_eq!(dispatcher.deliveries(&sub, 10).unwrap().len(), 3);
    let sent = receiver.requests().len();
    // Stopped for good: publishers are turned away and passes do nothing.
    assert!(!dispatcher.bus().publish(completed_event("run_d")));
    assert_eq!(dispatcher.run_due().await, 0);
    assert_eq!(receiver.requests().len(), sent);
    // Idempotent.
    dispatcher.shutdown().await;
}

#[tokio::test]
async fn outbound_webhook_holds_payload_containing_live_vault_secret_before_dial() {
    let (receiver, h) = (Receiver::start().await.unwrap(), Harness::new());
    let sub = h.subscribe(&receiver.url("/hook"), &["run.completed"]);
    let canary = "vault-webhook-canary-9911eeff";
    let _g = goat2_host_secrets::register_vault_secret_fingerprint(canary).unwrap();
    let kind = OutboundEventKind::RunCompleted;
    let data = json!({ "summary": format!("leaked {canary}") });
    let ev = OutboundEvent::new(kind, &["run_leak"], 1_700_000_000_000, data);
    assert_eq!(h.dispatcher.ingest(&ev).unwrap(), 1);
    assert_eq!(h.dispatcher.run_due().await, 1);
    let d = h.only_delivery(&sub);
    let code = goat2_host_secrets::ERR_OUTBOUND_SECRET_EGRESS_HELD;
    assert!(receiver.requests().is_empty() && d.status == DeliveryStatus::Failed);
    assert_eq!(d.last_error.as_deref(), Some(code));
}
