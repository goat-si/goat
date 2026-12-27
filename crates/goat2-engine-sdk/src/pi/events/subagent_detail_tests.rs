use super::super::Translator;
use super::*;
use goat2_contracts::{ThreadId, limits::SUBAGENT_ACTIVITY_MAX_STEPS};
use goat2_engine_api::EngineEvent;
use serde_json::json;

fn translator() -> Translator {
    Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into())
}

fn read(details: &SubagentDetails, id: &str) -> SubagentDetail {
    details.read(id).expect("a detail")
}

#[test]
fn steps_stay_within_the_contract_and_keep_the_newest() {
    let redaction = EngineRedaction::default();
    let mut details = SubagentDetails::default();
    let long = "é".repeat(SUBAGENT_STEP_TEXT_MAX_UTF16 + 1);
    let messages: Vec<Value> = (0..MAX_STEPS + 9)
        .map(|n| json!({"role":"assistant","content":format!("{n} {long}")}))
        .collect();
    for count in [1, 40, messages.len()] {
        let entry = json!({"messages":messages[..count]});
        details.result("a", &entry, false, "", &redaction);
    }
    let activity = read(&details, "a").activity;
    assert!(activity.truncated);
    assert!(!activity.steps.is_empty() && activity.steps.len() <= SUBAGENT_ACTIVITY_MAX_STEPS);
    let last = activity.steps.last().and_then(|step| step.text.clone());
    let last = last.expect("text");
    assert!(last.starts_with(&format!("{} ", messages.len() - 1)));
    assert!(last.ends_with(TOOL_OUTPUT_TRUNCATED_MARKER));
    // The type refuses to serialize anything over its limits.
    serde_json::to_vec(&activity).unwrap();
}

#[test]
fn a_secret_is_redacted_before_a_text_is_cut() {
    let secret = "exact-session-secret";
    let redaction = EngineRedaction::default().with_extra_secrets([secret]);
    let mut details = SubagentDetails::default();
    let marker = TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let before = "x".repeat(SUBAGENT_STEP_TEXT_MAX_UTF16 - marker - 6);
    let entry = json!({"messages":[{"role":"user","content":format!("{before}{secret}{before}")}]});
    details.result("a", &entry, false, "", &redaction);
    let shown = format!("{:?}", read(&details, "a"));
    assert!(!shown.contains("exact-"), "{shown}");
}

#[test]
fn a_new_attempt_starts_over_and_a_last_update_without_messages_does_not() {
    let redaction = EngineRedaction::default();
    let mut details = SubagentDetails::default();
    let say = |text: &str| json!({"role":"assistant","content":text});
    let first = json!({"messages":[say("one"), say("two")]});
    details.result("a", &first, false, "", &redaction);
    let again = json!({"messages":[say("three")]});
    details.result("a", &again, false, "", &redaction);
    details.result("a", &json!({}), true, "three", &redaction);
    let detail = read(&details, "a");
    let texts: Vec<_> = detail.activity.steps.iter().map(|s| &s.text).collect();
    assert_eq!(texts, [&Some("three".to_owned())]);
    assert_eq!(detail.result.as_deref(), Some("three"));
}

#[test]
fn the_oldest_finished_subagent_makes_room() {
    let redaction = EngineRedaction::default();
    let mut details = SubagentDetails::default();
    let entry = json!({"messages":[{"role":"user","content":"go"}]});
    for n in 0..MAX_AGENTS {
        details.result(&n.to_string(), &entry, n == 3, "", &redaction);
    }
    details.result("new", &entry, false, "", &redaction);
    assert_eq!(details.agents.len(), MAX_AGENTS);
    assert!(details.read("3").is_none());
    assert!(details.read("0").is_some() && details.read("new").is_some());
}

#[test]
fn a_run_a_whole_snapshot_no_longer_lists_is_over() {
    let widget = |snapshot: Option<Value>| {
        let lines: Vec<String> = snapshot
            .map(|snapshot| format!("PI_SUBAGENT_ASYNC_JSON:{snapshot}"))
            .into_iter()
            .collect();
        json!({"type":"extension_ui_request","method":"setWidget","widgetKey":"subagent-async","widgetLines":lines})
    };
    let running = json!({"runs":[{"id":"run","state":"running","children":[{"id":"c","kind":"step","agent":"worker","state":"running"}]}]});
    let ended = json!({"type":"tool_execution_end","toolCallId":"sub","toolName":"subagent","result":{"details":{"results":[],"asyncId":"run"}}});
    let interrupted = |events: &[EngineEvent]| {
        events.iter().any(|event| {
            matches!(event, EngineEvent::ItemCompleted { item, .. }
                if item.status == goat2_contracts::TurnItemStatus::Interrupted)
        })
    };
    let cut_short = json!({"runs":[],"omitted":{"runs":1}});
    for (last, still_running) in [
        (widget(None), false),
        (widget(Some(json!({"runs":[]}))), false),
        (widget(Some(cut_short)), true),
    ] {
        let mut t = translator();
        // What was listed before the run started says nothing about it.
        t.translate(&widget(None), "turn");
        t.translate(&ended, "turn");
        assert!(t.has_async_runs());
        t.translate(&widget(Some(running.clone())), "turn");
        let events = t.translate(&last, "turn");
        assert_eq!(t.has_async_runs(), still_running, "{last}");
        assert_eq!(interrupted(&events), !still_running, "{events:?}");
    }

    // A run that ended before it was ever listed, and one that came and went during its own call.
    let mut t = translator();
    t.translate(&ended, "turn");
    t.translate(&widget(None), "turn");
    assert!(!t.has_async_runs());
    let mut t = translator();
    t.translate(&widget(Some(running)), "turn");
    t.translate(&widget(None), "turn");
    t.translate(&ended, "turn");
    assert!(!t.has_async_runs());
}
