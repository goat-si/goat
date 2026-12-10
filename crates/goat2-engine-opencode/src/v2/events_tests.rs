//! Ported from `apps/engine-helper/test/opencode2-events.test.ts`.

use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::v2::test_support::RecordingSink;

fn event(id: &str, kind: &str, data: Value) -> Value {
    json!({"id": id, "created": 1, "type": kind, "data": data})
}

fn projection() -> (Arc<RecordingSink>, Projection) {
    let sink = RecordingSink::new();
    let projection = Projection::new(sink.clone(), "turn");
    (sink, projection)
}

#[test]
fn projects_separate_text_and_reasoning_ordinals_usage_and_compaction() {
    let (sink, mut projection) = projection();
    let mut seq = 0;
    let mut send = |kind: &str, data: Value, id: Option<&str>| {
        seq += 1;
        let id = id.map(str::to_owned).unwrap_or(format!("event-{seq}"));
        let mut data = data;
        data["sessionID"] = json!("session");
        projection.handle(&event(&id, kind, data)).unwrap();
    };
    send(
        "session.text.started",
        json!({"assistantMessageID": "message", "ordinal": 0}),
        None,
    );
    send(
        "session.text.delta",
        json!({"assistantMessageID": "message", "ordinal": 0, "delta": "Hello"}),
        Some("delta"),
    );
    send(
        "session.text.delta",
        json!({"assistantMessageID": "message", "ordinal": 0, "delta": "Hello"}),
        Some("delta"),
    );
    send(
        "session.reasoning.ended",
        json!({"assistantMessageID": "message", "ordinal": 0, "text": "Think"}),
        None,
    );
    send(
        "session.text.ended",
        json!({"assistantMessageID": "message", "ordinal": 0, "text": "Hello world"}),
        None,
    );
    send(
        "session.text.ended",
        json!({"assistantMessageID": "message", "ordinal": 1, "text": "Second"}),
        None,
    );
    send("session.compaction.started", json!({}), None);
    send("session.compaction.ended", json!({"text": "Summary"}), None);
    send(
        "session.step.ended",
        json!({"tokens": {"input": 7, "output": 8, "reasoning": 2, "cache": {"read": 3, "write": 4}}}),
        None,
    );
    projection
        .finish(Some(1000.0), FinishOutcome::Done)
        .unwrap();
    assert_eq!(sink.texts(), ["Hello", " world", "Second"]);
    assert_eq!(
        sink.of("content_delta"),
        [
            json!({"type": "content_delta", "turnId": "turn", "itemId": "message:reasoning:0", "streamKind": "reasoning_text", "text": "Think"})
        ]
    );
    let kinds: Vec<Value> = sink
        .of("item_completed")
        .iter()
        .map(|event| event["item"]["type"].clone())
        .collect();
    assert_eq!(
        kinds,
        [
            json!("reasoning"),
            json!("assistant_message"),
            json!("assistant_message"),
            json!("compaction")
        ]
    );
    let last = sink.events().last().cloned().unwrap();
    assert_eq!(last["type"], "token_usage");
    assert_eq!(last["turnId"], "turn");
    let usage = &last["usage"];
    assert_eq!(
        (
            usage["usedTokens"].clone(),
            usage["inputTokens"].clone(),
            usage["cachedInputTokens"].clone(),
            usage["outputTokens"].clone(),
            usage["reasoningOutputTokens"].clone(),
            usage["maxTokens"].clone()
        ),
        (
            json!(22),
            json!(14),
            json!(3),
            json!(8),
            json!(2),
            json!(1000)
        )
    );
}

#[test]
fn rejects_a_completed_text_snapshot_that_rewrites_streamed_text() {
    let (_, mut projection) = projection();
    projection
        .handle(&event(
            "a",
            "session.text.delta",
            json!({"assistantMessageID": "m", "ordinal": 0, "delta": "A"}),
        ))
        .unwrap();
    let error = projection
        .handle(&event(
            "b",
            "session.text.ended",
            json!({"assistantMessageID": "m", "ordinal": 0, "text": "B"}),
        ))
        .unwrap_err();
    assert!(error.0.contains("changed after streaming"), "{error:?}");
}

#[test]
fn an_unfinished_compaction_receives_a_terminal_failure_item() {
    let (sink, mut projection) = projection();
    projection
        .handle(&event(
            "a",
            "session.compaction.started",
            json!({"sessionID": "session"}),
        ))
        .unwrap();
    projection.finish(None, FinishOutcome::Failed).unwrap();
    let completed = sink.of("item_completed");
    assert_eq!(completed[0]["item"]["type"], "compaction");
    assert_eq!(completed[0]["item"]["status"], "failed");
}

#[test]
fn empty_native_text_does_not_invent_a_completed_message() {
    let (sink, mut projection) = projection();
    projection
        .handle(&event(
            "a",
            "session.text.started",
            json!({"sessionID": "session", "assistantMessageID": "m", "ordinal": 0}),
        ))
        .unwrap();
    projection.finish(None, FinishOutcome::Done).unwrap();
    assert!(sink.events().is_empty());
}

#[test]
fn recovery_rejects_a_snapshot_that_conflicts_with_an_already_completed_message() {
    let (_, mut projection) = projection();
    projection.handle(&event("a", "session.text.ended", json!({"sessionID": "session", "assistantMessageID": "m", "ordinal": 0, "text": "before"}))).unwrap();
    let error = projection
        .recover_text("m", TextKind::Text, 0, "different", true)
        .unwrap_err();
    assert!(error.0.contains("conflicts"), "{error:?}");
}

#[test]
fn replayed_compaction_events_match_recovered_history_without_duplicating_the_item() {
    let (sink, mut projection) = projection();
    projection.recover_compaction("msg_123", 0, CompactionStatus::Completed, Some("Summary"));
    projection
        .handle(&event(
            "evt_123",
            "session.compaction.started",
            json!({"sessionID": "session", "reason": "auto", "recent": ""}),
        ))
        .unwrap();
    projection
        .handle(&event(
            "evt_124",
            "session.compaction.ended",
            json!({"sessionID": "session", "reason": "auto", "text": "Summary", "recent": ""}),
        ))
        .unwrap();
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "compaction"),
        1
    );
}

#[test]
fn a_later_terminal_text_event_cannot_contradict_recovered_history() {
    let (_, mut projection) = projection();
    projection
        .recover_text("m", TextKind::Text, 0, "snapshot", true)
        .unwrap();
    let error = projection.handle(&event("evt_end", "session.text.ended", json!({"sessionID": "session", "assistantMessageID": "m", "ordinal": 0, "text": "different"}))).unwrap_err();
    assert!(error.0.contains("conflicts"), "{error:?}");
}

#[test]
fn replayed_compaction_with_conflicting_content_fails_visibly() {
    let (_, mut projection) = projection();
    projection.recover_compaction("msg_123", 0, CompactionStatus::Completed, Some("Summary"));
    projection
        .handle(&event(
            "evt_123",
            "session.compaction.started",
            json!({"sessionID": "session", "reason": "auto", "recent": ""}),
        ))
        .unwrap();
    let error = projection
        .handle(&event(
            "evt_124",
            "session.compaction.ended",
            json!({"sessionID": "session", "reason": "auto", "text": "Different", "recent": ""}),
        ))
        .unwrap_err();
    assert!(error.0.contains("conflicts"), "{error:?}");
}

#[test]
fn a_replayed_manual_compaction_uses_its_native_input_id_for_history_matching() {
    let (sink, mut projection) = projection();
    projection.recover_compaction(
        "msg_manual",
        0,
        CompactionStatus::Completed,
        Some("Summary"),
    );
    projection.handle(&event("evt_other", "session.compaction.started", json!({"sessionID": "session", "inputID": "msg_manual", "reason": "manual", "recent": ""}))).unwrap();
    projection
        .handle(&event(
            "evt_end",
            "session.compaction.ended",
            json!({"sessionID": "session", "reason": "manual", "text": "Summary", "recent": ""}),
        ))
        .unwrap();
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "compaction"),
        1
    );
}

#[test]
fn an_end_after_a_pre_gap_compaction_start_cannot_contradict_recovered_history() {
    let (_, mut projection) = projection();
    projection
        .handle(&event(
            "evt_123",
            "session.compaction.started",
            json!({"sessionID": "session", "reason": "auto", "recent": ""}),
        ))
        .unwrap();
    projection.recover_compaction("msg_123", 0, CompactionStatus::Completed, Some("snapshot"));
    let error = projection
        .handle(&event(
            "evt_124",
            "session.compaction.ended",
            json!({"sessionID": "session", "reason": "auto", "text": "different", "recent": ""}),
        ))
        .unwrap_err();
    assert!(error.0.contains("conflicts"), "{error:?}");
}

// "reasoning content redacts a token split across native deltas": redaction moved to the core's
// Sink (`Sink::add_secrets`, the TS `safeHost` wrapper); the projection only streams suffixes, which
// this checks so the sink sees the whole token across deltas.
#[test]
fn reasoning_streams_suffixes_the_sink_can_scrub_across_deltas() {
    let (sink, mut projection) = projection();
    projection
        .handle(&event(
            "a",
            "session.reasoning.delta",
            json!({"assistantMessageID": "m", "ordinal": 0, "delta": "synthetic-secret-"}),
        ))
        .unwrap();
    projection
        .handle(&event(
            "b",
            "session.reasoning.ended",
            json!({"assistantMessageID": "m", "ordinal": 0, "text": "synthetic-secret-token"}),
        ))
        .unwrap();
    let streamed: Vec<Value> = sink
        .of("content_delta")
        .iter()
        .map(|event| event["text"].clone())
        .collect();
    assert_eq!(streamed, [json!("synthetic-secret-"), json!("token")]);
    assert_eq!(
        sink.of("item_completed")[0]["item"]["text"],
        "synthetic-secret-token"
    );
}

#[test]
fn javascript_text_of_ids_and_ordinals() {
    assert_eq!(js_text(Some(&json!(0))), "0");
    assert_eq!(js_text(Some(&json!(1.5))), "1.5");
    assert_eq!(js_text(Some(&json!("m"))), "m");
    assert_eq!(js_text(None), "undefined");
}
