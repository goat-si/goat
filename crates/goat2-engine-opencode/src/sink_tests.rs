//! [EventSink] against the helper driver's translator rules.

use super::*;
use crate::common::items::{ItemBase, assistant_message, error_item, error_item_with_reset_at};

fn base<'a>(id: &'a str, turn: &'a str) -> ItemBase<'a> {
    ItemBase {
        id,
        turn_id: turn,
        driver: "opencode",
        native_id: None,
        strength: None,
        parent_item_id: None,
        status: None,
        title: None,
        started_at: None,
        completed_at: None,
        now: "2026-12-11T00:00:00.000Z",
    }
}

fn sink() -> (Arc<EventSink>, mpsc::UnboundedReceiver<EngineEvent>) {
    let redaction = EngineRedaction::from_server_password(Some("server-password-123"), None);
    EventSink::with_clock(ThreadId::new("t1"), redaction, || {
        "2026-12-11T00:00:00.000Z".to_owned()
    })
}

fn drain(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        out.push(event);
    }
    out
}

#[test]
fn items_get_thread_ordinal_and_engine_ref_and_invalid_ones_are_dropped() {
    let (sink, mut rx) = sink();
    sink.set_engine_ref("ses_1");
    sink.item_completed(
        "turn",
        assistant_message(&base("a", "turn"), "hi", None),
        None,
    );
    sink.item_completed(
        "turn",
        assistant_message(&base("b", "turn"), "there", None),
        Some(("turn".into(), "b".into())),
    );
    sink.item_completed("turn", serde_json::json!({"type": "nonsense"}), None);
    let events = drain(&mut rx);
    assert_eq!(events.len(), 2);
    let EngineEvent::ItemCompleted { item, locator, .. } = &events[1] else {
        panic!("{events:?}");
    };
    assert_eq!(item.ordinal, 1);
    assert_eq!(item.thread_id.as_str(), "t1");
    assert_eq!(item.provider_thread_id.as_deref(), Some("ses_1"));
    assert_eq!(locator.as_ref().map(|l| l.item_id.as_str()), Some("b"));
    assert!(
        sink.recent_logs()
            .iter()
            .any(|line| line.contains("dropped event"))
    );
}

#[test]
fn a_usage_limit_error_item_also_reports_usage_limited() {
    let (sink, mut rx) = sink();
    sink.item_completed(
        "turn",
        error_item(&base("e", "turn"), "Usage limit reached", "usage_limit"),
        None,
    );
    let events = drain(&mut rx);
    assert!(
        matches!(events[0], EngineEvent::ItemCompleted { .. }),
        "{events:?}"
    );
    assert!(
        matches!(&events[1], EngineEvent::UsageLimited { turn_id: Some(t), message, reset_at: None } if t == "turn" && message == "Usage limit reached"),
        "{events:?}"
    );
}

#[test]
fn usage_limit_error_and_retry_surface_only_explicit_timezone_reset_at() {
    let (sink, mut rx) = sink();
    sink.item_completed(
        "turn",
        error_item_with_reset_at(
            &base("e1", "turn"),
            "OpenCode usage limit reached.",
            "usage_limit",
            Some("2026-12-21T17:30:00+02:00"),
        ),
        None,
    );
    sink.item_completed(
        "turn",
        error_item_with_reset_at(
            &base("e2", "turn"),
            "OpenCode usage limit reached.",
            "usage_limit",
            Some("2026-12-21T17:30:00"),
        ),
        None,
    );
    sink.usage_limited(
        Some("turn"),
        "OpenCode usage limit reached.",
        Some("2026-12-21T18:00:00Z"),
    );
    let events = drain(&mut rx);
    assert!(
        matches!(
            &events[1],
            EngineEvent::UsageLimited {
                turn_id: Some(t),
                reset_at: Some(ts),
                ..
            } if t == "turn" && ts == "2026-12-21T15:30:00.000Z"
        ),
        "{events:?}"
    );
    assert!(
        matches!(
            &events[3],
            EngineEvent::UsageLimited {
                turn_id: Some(t),
                reset_at: None,
                ..
            } if t == "turn"
        ),
        "{events:?}"
    );
    assert!(
        matches!(
            &events[4],
            EngineEvent::UsageLimited {
                turn_id: Some(t),
                reset_at: Some(ts),
                ..
            } if t == "turn" && ts == "2026-12-21T18:00:00.000Z"
        ),
        "{events:?}"
    );
}

#[test]
fn secrets_and_runtime_credentials_are_scrubbed_from_events_and_logs() {
    let (sink, mut rx) = sink();
    sink.add_secrets(&["runtime-secret-abcdef".to_owned()]);
    sink.turn_finished(
        "turn",
        TurnOutcome::Failed {
            reason: "bad server-password-123 and runtime-secret-abcdef".into(),
        },
    );
    sink.log(LogLevel::Warn, "saw runtime-secret-abcdef");
    let printed = format!("{:?} {:?}", drain(&mut rx), sink.recent_logs());
    assert!(!printed.contains("server-password-123"), "{printed}");
    assert!(!printed.contains("runtime-secret-abcdef"), "{printed}");
}

#[test]
fn unread_steers_are_cancelled_before_exited_and_nothing_follows_it() {
    let (sink, mut rx) = sink();
    sink.track_unread_steers();
    sink.record_steer("turn", vec![InputId::from("i1"), InputId::from("i2")]);
    let refused = sink.record_steer("turn", vec![InputId::from("i3")]);
    sink.forget_steer("turn", refused.unwrap_or_default());
    sink.steer_updated("turn", vec![InputId::from("i1")], SteerStatus::Completed);
    sink.exited("server exited");
    sink.text_delta("turn", "x", "late");
    let events = drain(&mut rx);
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(
        matches!(&events[1], EngineEvent::SteerUpdated { input_ids, status: SteerStatus::Cancelled { .. }, .. } if input_ids == &vec![InputId::from("i2")]),
        "{events:?}"
    );
    assert!(matches!(&events[2], EngineEvent::Exited { reason } if reason == "server exited"));
    assert!(sink.has_exited());
}

#[test]
fn a_finished_turn_settles_its_steers_and_engines_without_an_inbox_report_none() {
    let (sink, mut rx) = sink();
    sink.track_unread_steers();
    sink.record_steer("turn", vec![InputId::from("i1")]);
    sink.turn_finished("turn", TurnOutcome::Done);
    sink.exited("bye");
    assert_eq!(drain(&mut rx).len(), 2);

    let (plain, mut rx) = self::sink();
    assert_eq!(plain.record_steer("turn", vec![InputId::from("i1")]), None);
    plain.exited("bye");
    assert_eq!(drain(&mut rx).len(), 1);
}

#[test]
fn requests_continuations_usage_and_subagents_map_one_to_one() {
    let (sink, mut rx) = sink();
    sink.request_opened(
        "turn",
        "k1",
        Some("k1"),
        RequestKind::Approval,
        "Run ls",
        None,
    );
    sink.session_request_opened("k2", None, RequestKind::Question, "OpenCode question", None);
    sink.request_closed("k1");
    sink.continuation_requested("bg", "OpenCode background work");
    sink.continuation_withdrawn("bg");
    sink.auth_required(
        Some("turn"),
        None,
        "OpenCode provider sign-in required",
        None,
    );
    sink.subagent_update(
        Some("turn"),
        "child",
        TurnItemStatus::Running,
        Some("t"),
        None,
    );
    sink.content_delta("turn", "r", ContentStreamKind::ReasoningText, "think");
    let kinds: Vec<&str> = drain(&mut rx)
        .iter()
        .map(|event| match event {
            EngineEvent::RequestOpened { .. } => "request_opened",
            EngineEvent::SessionRequestOpened { .. } => "session_request_opened",
            EngineEvent::RequestClosed { .. } => "request_closed",
            EngineEvent::ContinuationRequested { .. } => "continuation_requested",
            EngineEvent::ContinuationWithdrawn { .. } => "continuation_withdrawn",
            EngineEvent::AuthRequired { .. } => "auth_required",
            EngineEvent::SubagentUpdate { .. } => "subagent_update",
            EngineEvent::ContentDelta { .. } => "content_delta",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "request_opened",
            "session_request_opened",
            "request_closed",
            "continuation_requested",
            "continuation_withdrawn",
            "auth_required",
            "subagent_update",
            "content_delta"
        ]
    );
    assert_eq!(sink.now(), "2026-12-11T00:00:00.000Z");
}

#[test]
fn iso_now_has_millisecond_precision() {
    let now = iso_now();
    assert!(now.ends_with('Z') && now.len() == 24, "{now}");
}

fn command(id: &str, turn: &str, now: &str, running: bool) -> Value {
    let mut fields = serde_json::Map::new();
    fields.insert("input".into(), json!("curl -u me:server-password-123"));
    let base = ItemBase {
        now,
        status: running.then_some("running"),
        ..base(id, turn)
    };
    let mut value = crate::common::items::item(&base, "command_execution", fields);
    if running {
        value["completedAt"] = Value::Null;
    }
    value
}

#[test]
fn a_started_item_is_live_scrubbed_and_keeps_its_ordinal_until_it_completes() {
    let (sink, mut rx) = sink();
    sink.set_engine_ref("ses_1");
    let (first, later) = ("2026-12-11T00:00:00.000Z", "2026-12-11T00:00:09.000Z");
    sink.item_started("turn", command("a", "turn", first, true));
    sink.item_started("turn", command("b", "turn", first, true));
    // The same row again, only newer: nothing changed for a reader.
    sink.item_started("turn", command("a", "turn", later, true));
    let mut titled = command("b", "turn", later, true);
    titled["title"] = json!("Fetch");
    sink.item_started("turn", titled);
    sink.item_completed("turn", command("b", "turn", later, false), None);
    sink.item_completed("turn", command("a", "turn", later, false), None);
    sink.item_completed("turn", command("c", "turn", later, false), None);
    let events = drain(&mut rx);
    let seen: Vec<(&str, &str, u32)> = events
        .iter()
        .map(|event| match event {
            EngineEvent::ItemStarted { turn_id, item } => {
                assert_eq!(turn_id, "turn");
                assert_eq!(item.status, TurnItemStatus::Running);
                assert_eq!((&item.completed_at, &item.run_id), (&None, &None));
                assert_eq!(item.thread_id.as_str(), "t1");
                assert_eq!(item.provider_thread_id.as_deref(), Some("ses_1"));
                ("started", item.id.as_str(), item.ordinal)
            }
            EngineEvent::ItemCompleted { item, .. } => {
                ("completed", item.id.as_str(), item.ordinal)
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("started", "a", 0),
            ("started", "b", 1),
            ("started", "b", 1),
            ("completed", "b", 1),
            ("completed", "a", 0),
            ("completed", "c", 2),
        ]
    );
    assert!(!format!("{events:?}").contains("server-password-123"));
}

#[test]
fn a_started_item_that_does_not_validate_is_dropped_with_a_log_line() {
    let (sink, mut rx) = sink();
    sink.item_started("turn", json!({"id": "x", "type": "nonsense"}));
    sink.item_started("turn", json!({"type": "command_execution"}));
    assert!(drain(&mut rx).is_empty());
    assert_eq!(sink.recent_logs().len(), 2, "{:?}", sink.recent_logs());
}

/// A turn that ends forgets its unfinished rows, except a subagent, whose item can still come.
#[test]
fn only_a_subagent_keeps_its_ordinal_past_its_turn() {
    let (sink, mut rx) = sink();
    let now = "2026-12-11T00:00:00.000Z";
    let subagent = |running: bool| {
        let mut value = command("agent", "turn", now, running);
        value["type"] = json!("subagent");
        value["subagentId"] = json!("agent");
        value["origin"] = json!("provider_native");
        value["driver"] = json!("opencode");
        value["providerInstanceId"] = json!("opencode");
        value["childThreadId"] = Value::Null;
        value["prompt"] = json!("look");
        value["result"] = Value::Null;
        value
    };
    sink.item_started("turn", command("cut", "turn", now, true));
    sink.item_started("turn", subagent(true));
    sink.turn_finished("turn", TurnOutcome::Done);
    sink.item_completed("turn", subagent(false), None);
    sink.item_completed("next", command("cut", "next", now, false), None);
    let ordinals: Vec<u32> = drain(&mut rx)
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => Some(item.ordinal),
            _ => None,
        })
        .collect();
    assert_eq!(ordinals, [1, 2]);
}
