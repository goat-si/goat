//! General thread events and the `safe_generic` payload (B-07 v3): mapping from live log lines,
//! the generic filter, kinds staying off until subscribed, and per-subscription payloads end to
//! end against a loopback receiver (isolated test policy, injected clock, no sleeps).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    BoardEpoch, BoardEvent, BoardEventId, BoardEventKind, BoardId, BoardPrincipal, BoardProvenance,
    LogLine, ThreadCard, ThreadId,
};
use serde_json::{Value, json};

use super::super::dispatcher::{Clock, SubscriptionView};
use super::super::test_support::Receiver;
use super::super::*;
use crate::gateway::webhooks::WebhookSecret;
use crate::secrets::store::FileSecretStore;

const T0: u64 = 1_800_000_000_000;
const SECRET: &str = "thread-events-signing-secret";
/// Private text that a safe_generic payload must never carry.
const PRIVATE: [&str; 6] = [
    "Ship the payroll export",
    "delete the prod database?",
    "OOM while migrating customer table",
    "PR #42 merged by alice: rotate keys",
    "deploy blocked on vault",
    "Nightly payroll",
];

fn no_redact(text: &str) -> String {
    text.to_owned()
}

fn card() -> ThreadCard {
    serde_json::from_value(json!({
        "appliedSeq": 1, "botId": null, "cardSeq": 1,
        "children": { "running": 0, "total": 0 },
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "example" },
            "runtimeMode": "auto", "cwd": "example"
        },
        "engineRef": null, "epoch": "example", "followUpMode": "steer", "id": "thr_1",
        "kind": "user", "needsYou": null, "parent": null, "projectId": null, "status": "idle",
        "title": PRIVATE[0], "updatedAt": "2026-12-12T10:00:00Z", "latestAnswerExcerpt": "",
        "archivedAt": null
    }))
    .unwrap()
}

fn line(seq: u64, event: Value) -> LogLine {
    let mut line = json!({ "at": "2026-12-12T10:00:00Z", "seq": seq, "v": 1 });
    line.as_object_mut()
        .unwrap()
        .extend(event.as_object().unwrap().clone());
    serde_json::from_value(line).unwrap()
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

fn accepted(input: &str, from: Value, client_request_id: &str, text: &str) -> Value {
    json!({ "type": "input.accepted", "inputId": input, "from": from, "mode": "followup",
            "text": text, "clientRequestId": client_request_id })
}

fn all_lines() -> Vec<LogLine> {
    vec![
        line(1, finished("run_ok", "completed", None)),
        line(2, finished("run_bad", "failed", Some(PRIVATE[2]))),
        line(3, finished("run_stop", "interrupted", None)),
        line(4, opened("req_a", "approval", PRIVATE[1])),
        line(5, opened("req_q", "question", PRIVATE[1])),
        line(6, opened("req_u", "usage_limit", "limit reached")),
        line(
            7,
            accepted(
                "in_pr",
                json!({"kind": "system"}),
                "pr-watch:terminal:wake_1",
                PRIVATE[3],
            ),
        ),
        line(
            8,
            accepted(
                "in_user",
                json!({"kind": "user"}),
                "pr-watch:terminal:wake_2",
                "hi",
            ),
        ),
        line(
            9,
            accepted(
                "in_sys",
                json!({"kind": "system"}),
                "background-wait:w1",
                "done",
            ),
        ),
    ]
}

fn thread_events() -> Vec<OutboundEvent> {
    let id = ThreadId::new("thr_1");
    all_lines()
        .iter()
        .flat_map(|l| thread_events_for_line(&id, &card(), l, T0, &no_redact))
        .collect()
}

#[test]
fn a_question_goes_out_without_mark_syntax_and_a_command_as_it_is() {
    let summary = |kind: &str| {
        let line = line(1, opened("req", kind, "echo :mark[now]{rank=1}"));
        let events =
            thread_events_for_line(&ThreadId::new("thr_1"), &card(), &line, T0, &no_redact);
        events[0].data["summary"].clone()
    };
    assert_eq!(summary("question"), "echo now");
    assert_eq!(summary("approval"), "echo :mark[now]{rank=1}");
}

#[test]
fn general_thread_events_come_from_live_lines() {
    let events = thread_events();
    let kinds: Vec<_> = events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "thread.completed",
            "thread.failed",
            "thread.needs_input",
            "thread.needs_input",
            "pr.updated"
        ]
    );
    assert_eq!(events[0].data["threadId"], "thr_1");
    assert_eq!(events[0].data["runId"], "run_ok");
    assert_eq!(events[0].data["outcome"], "completed");
    assert_eq!(events[1].data["reason"], PRIVATE[2]);
    assert_eq!(events[2].data["requestKind"], "approval");
    assert_eq!(events[3].data["requestKind"], "question");
    assert_eq!(events[3].data["summary"], PRIVATE[1]);
    assert_eq!(events[4].data["inputId"], "in_pr");
    assert_eq!(events[4].data["phase"], "terminal");
    assert_eq!(events[4].data["summary"], PRIVATE[3]);
    // Thread events have their own ids, distinct from the run events of the same lines.
    let all = events_for_log_lines(
        &ThreadId::new("thr_1"),
        &card(),
        &all_lines(),
        T0,
        &no_redact,
    );
    let ids: std::collections::BTreeSet<_> = all.iter().map(|e| e.id.clone()).collect();
    assert_eq!(ids.len(), all.len());
    assert_eq!(all.len(), 3 + 5);
}

#[test]
fn safe_generic_payloads_carry_ids_and_states_only() {
    let mut events = events_for_log_lines(
        &ThreadId::new("thr_1"),
        &card(),
        &all_lines(),
        T0,
        &no_redact,
    );
    events.push(routine_fired_event(
        RoutineFiring {
            task_id: "task_1",
            task_name: PRIVATE[5],
            firing_id: "fire_1",
            thread_id: "thr_9",
            run_id: Some("run_9"),
            dispatch_status: "accepted",
            trigger: "schedule",
        },
        T0,
        &no_redact,
    ));
    events.push(
        board_alert_event(
            &BoardEvent {
                channel: None,
                outcome_id: None,
                board_id: BoardId::new("brd_1"),
                epoch: BoardEpoch::new("epoch"),
                seq: 7,
                event_id: BoardEventId::new("bev_1"),
                author: BoardPrincipal::Person,
                kind: BoardEventKind::Blocked,
                text: PRIVATE[4].into(),
                to: vec![],
                broadcast: false,
                reply_to: None,
                root_event_id: BoardEventId::new("bev_1"),
                hop: 0,
                membership_generation: 1,
                urgent: false,
                attachment_ids: vec![],
                provenance: BoardProvenance::Trusted,
                created_at: "2026-12-12T10:00:00Z".into(),
                client_request_id: None,
                system: None,
            },
            T0,
            &no_redact,
        )
        .unwrap(),
    );
    for event in &events {
        let full = String::from_utf8(event.body()).unwrap();
        let generic = String::from_utf8(event.generic_body()).unwrap();
        for private in PRIVATE {
            assert!(
                !generic.contains(private),
                "{}: {generic}",
                event.kind.as_str()
            );
        }
        let body: Value = serde_json::from_str(&generic).unwrap();
        assert_eq!(body["payload"], "safe_generic");
        assert_eq!(body["id"], event.id.as_str());
        assert_eq!(body["type"], event.kind.as_str());
        let full_body: Value = serde_json::from_str(&full).unwrap();
        assert_eq!(full_body["payload"], "full");
        for key in [
            "threadId",
            "runId",
            "requestId",
            "boardId",
            "eventId",
            "routineId",
            "inputId",
        ] {
            assert_eq!(body["data"][key], full_body["data"][key], "{key}");
        }
        for key in ["title", "summary", "reason", "text", "routineName"] {
            assert!(body["data"].get(key).is_none(), "{key} in {generic}");
        }
    }
    // The full payload still carries the redacted, clamped text.
    let failed = events
        .iter()
        .find(|e| e.kind == OutboundEventKind::RunFailed)
        .unwrap();
    assert!(
        String::from_utf8(failed.body())
            .unwrap()
            .contains(PRIVATE[2])
    );
}

#[test]
fn kinds_stay_off_until_a_subscription_lists_them() {
    let (bus, mut rx) = OutboundEventBus::channel(8);
    let event = |kind| OutboundEvent::new(kind, &["x"], T0, json!({}));
    bus.set_subscribed(OutboundEventKind::ThreadNeedsInput.bit());
    assert!(bus.is_active());
    assert!(!bus.wants(OutboundEventKind::ThreadCompleted));
    assert!(!bus.publish(event(OutboundEventKind::RunCompleted)));
    assert!(!bus.publish(event(OutboundEventKind::PrUpdated)));
    assert!(bus.publish(event(OutboundEventKind::ThreadNeedsInput)));
    assert_eq!(
        rx.try_recv().unwrap().kind,
        OutboundEventKind::ThreadNeedsInput
    );
    assert!(rx.try_recv().is_err());
    // Every kind has its own bit.
    let bits: std::collections::BTreeSet<_> =
        OutboundEventKind::ALL.iter().map(|k| k.bit()).collect();
    assert_eq!(bits.len(), OutboundEventKind::ALL.len());
}

fn open_store(dir: &std::path::Path) -> Arc<OutboundWebhookStore> {
    let secrets = FileSecretStore::open(dir.join("secrets")).unwrap();
    Arc::new(OutboundWebhookStore::open(dir.join("o.sqlite"), Arc::new(secrets)).unwrap())
}

fn dispatcher(dir: &std::path::Path) -> Arc<OutboundWebhookDispatcher> {
    let clock = Arc::new(AtomicU64::new(T0));
    let clock: Clock = Arc::new(move || clock.load(Ordering::SeqCst));
    OutboundWebhookDispatcher::new(
        open_store(dir),
        NetGuard::isolated_test_loopback(),
        clock,
        DispatcherConfig::default(),
    )
    .unwrap()
    .0
}

fn subscribe(
    d: &OutboundWebhookDispatcher,
    url: String,
    events: &[&str],
    payload: PayloadMode,
) -> SubscriptionView {
    d.create_subscription(CreateSubscription {
        name: None,
        url,
        events: events.iter().map(|e| (*e).to_owned()).collect(),
        secret: Some(SECRET.into()),
        enabled: true,
        payload,
    })
    .unwrap()
    .subscription
}

#[tokio::test]
async fn safe_generic_subscribers_receive_generic_metadata_only() {
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let d = dispatcher(dir.path());
    let full = subscribe(
        &d,
        receiver.url("/full"),
        &["thread.needs_input"],
        PayloadMode::Full,
    );
    let generic = subscribe(
        &d,
        receiver.url("/generic"),
        &["thread.needs_input"],
        PayloadMode::SafeGeneric,
    );
    assert_eq!(full.payload, PayloadMode::Full);
    assert_eq!(generic.payload, PayloadMode::SafeGeneric);
    assert!(generic.enabled);
    let listed = d.list_subscriptions().unwrap();
    assert!(listed.iter().any(|s| s.payload == PayloadMode::SafeGeneric));

    let needs = thread_events()
        .into_iter()
        .find(|e| e.kind == OutboundEventKind::ThreadNeedsInput)
        .unwrap();
    assert_eq!(d.ingest(&needs).unwrap(), 2);
    assert_eq!(d.run_due().await, 2);
    let requests = receiver.requests();
    assert_eq!(requests.len(), 2);
    let secret = WebhookSecret::new(SECRET).unwrap();
    for req in &requests {
        let ts: u64 = req.header(TIMESTAMP_HEADER).unwrap().parse().unwrap();
        assert!(verify_signature(
            &secret,
            ts,
            &req.body,
            req.header(SIGNATURE_HEADER).unwrap(),
            ts,
            0
        ));
        let text = String::from_utf8(req.body.clone()).unwrap();
        if req.path == "/full" {
            assert!(text.contains(PRIVATE[1]), "{text}");
        } else {
            assert_eq!(req.path, "/generic");
            for private in PRIVATE {
                assert!(!text.contains(private), "{text}");
            }
            let body: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(body["data"]["requestId"], "req_a");
            assert_eq!(body["data"]["requestKind"], "approval");
        }
    }
    // The mode survives a restart.
    drop(d);
    let store = open_store(dir.path());
    assert_eq!(
        store.payload_mode(&generic.id).unwrap(),
        PayloadMode::SafeGeneric
    );
    assert_eq!(store.payload_mode(&full.id).unwrap(), PayloadMode::Full);
}

#[tokio::test]
async fn thread_events_are_off_unless_subscribed() {
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let d = dispatcher(dir.path());
    let sub = subscribe(
        &d,
        receiver.url("/runs"),
        &["run.completed"],
        PayloadMode::Full,
    );
    assert!(d.bus().wants(OutboundEventKind::RunCompleted));
    for kind in [
        OutboundEventKind::ThreadCompleted,
        OutboundEventKind::ThreadNeedsInput,
        OutboundEventKind::ThreadFailed,
        OutboundEventKind::PrUpdated,
    ] {
        assert!(!d.bus().wants(kind), "{}", kind.as_str());
    }
    let mut queued = 0;
    for event in events_for_log_lines(
        &ThreadId::new("thr_1"),
        &card(),
        &all_lines(),
        T0,
        &no_redact,
    ) {
        queued += d.ingest(&event).unwrap();
    }
    assert_eq!(queued, 1);
    let deliveries = d.deliveries(&sub.id, 10).unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].event_type, OutboundEventKind::RunCompleted);
    // Disabling the only subscription turns every kind off.
    d.set_enabled(&sub.id, false).unwrap();
    assert!(!d.bus().is_active());
}

#[test]
fn only_host_relayed_pr_watch_inputs_are_pr_updates() {
    let id = ThreadId::new("thr_1");
    let spoofs = [
        json!({"createdBy": "agent"}),
        json!({"senderThreadId": "thr_other"}),
        json!({"creationSource": "mcp"}),
        json!({"kind": "merge_back"}),
    ];
    for extra in spoofs {
        let mut input = accepted(
            "in_spoof",
            json!({"kind": "system"}),
            "pr-watch:terminal:wake_9",
            PRIVATE[3],
        );
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let events = thread_events_for_line(&id, &card(), &line(1, input), T0, &no_redact);
        assert!(events.is_empty(), "{extra}: {events:?}");
    }
    // An unknown phase is reported generically.
    let input = accepted("in_x", json!({"kind": "system"}), "pr-watch:other:1", "x");
    let events = thread_events_for_line(&id, &card(), &line(1, input), T0, &no_redact);
    assert_eq!(events[0].data["phase"], "update");
}
