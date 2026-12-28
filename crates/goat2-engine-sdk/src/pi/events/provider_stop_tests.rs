//! Turns a provider's content policy stopped, and loops of empty thinking, through Pi.

use super::*;
use goat2_contracts::ProviderFailure;
use goat2_engine_api::{
    EMPTY_THINKING_LIMIT, TurnOutcome, empty_thinking_failure, policy_refusal_failure,
    policy_refusal_message,
};
use serde_json::json;

fn translator() -> Translator {
    Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into())
}

fn failures(events: &[EngineEvent]) -> Vec<ProviderFailure> {
    let bodies = events.iter().filter_map(|event| match event {
        EngineEvent::ItemCompleted { item, .. } => Some(&item.body),
        _ => None,
    });
    bodies
        .filter_map(|body| match body {
            TurnItemBody::Error { failure, .. } => Some(failure.clone()),
            _ => None,
        })
        .collect()
}

fn outcome(events: &[EngineEvent]) -> TurnOutcome {
    let last = events.iter().rev().find_map(|event| match event {
        EngineEvent::TurnFinished { outcome, .. } => Some(outcome.clone()),
        _ => None,
    });
    last.expect("the turn ends")
}

fn ended(message: Value) -> Vec<EngineEvent> {
    let mut t = translator();
    let mut events = t.translate(&json!({"type":"message_end","message":message}), "turn");
    events.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));
    events
}

#[test]
fn every_providers_policy_stop_is_the_same_failure() {
    let expected = policy_refusal_failure(policy_refusal_message("Pi"));
    for (raw, text) in [
        (
            Some("refusal"),
            "Explained in the provider's own words: 401 SECRET",
        ),
        (
            Some("content_filter"),
            "Provider finish_reason: content_filter",
        ),
        (Some("SAFETY"), "Provider stopped with: SAFETY"),
        (None, "The model refused to complete the request"),
        (
            None,
            "Provider finish_reason: content_filter (native_finish_reason: SAFETY)",
        ),
        (None, "Provider stopped with: sensitive"),
        (None, "Provider stopped with: guardrail_intervened"),
    ] {
        let events = ended(
            json!({"role":"assistant","stopReason":"error","rawStopReason":raw,"errorMessage":text}),
        );
        assert_eq!(
            failures(&events),
            std::slice::from_ref(&expected),
            "{raw:?} {text}"
        );
        let reason = expected.message.clone();
        assert_eq!(outcome(&events), TurnOutcome::Failed { reason }, "{text}");
    }
    // The Responses API ends a filtered answer as an incomplete one.
    let events = ended(
        json!({"role":"assistant","stopReason":"length","rawStopReason":"incomplete.content_filter"}),
    );
    assert_eq!(failures(&events), [expected]);
}

#[test]
fn an_answer_after_a_refused_one_is_an_answer() {
    let mut t = translator();
    let role = |more: Value| {
        let mut message = json!({"role":"assistant"});
        message
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        message
    };
    let refused = role(json!({"stopReason":"length","rawStopReason":"incomplete.content_filter"}));
    t.translate(&json!({"type":"message_end","message":refused}), "turn");
    t.translate(
        &json!({"type":"message_start","message":role(json!({}))}),
        "turn",
    );
    let answer = role(json!({"stopReason":"stop","rawStopReason":"completed"}));
    t.translate(&json!({"type":"message_end","message":answer}), "turn");
    let events = t.translate(&json!({"type":"agent_settled"}), "turn");
    assert_eq!(outcome(&events), TurnOutcome::Done);
}

#[test]
fn other_stops_are_not_policy_refusals() {
    for text in [
        "Provider finish_reason: network_error",
        "Provider stopped with: RECITATION",
        "tool said: Provider finish_reason: content_filter",
        "safety",
    ] {
        let events = ended(json!({"role":"assistant","stopReason":"error","errorMessage":text}));
        assert_eq!(failures(&events)[0].code, None, "{text}");
    }
    let events = ended(json!({"role":"assistant","stopReason":"stop","rawStopReason":"end_turn"}));
    assert_eq!(outcome(&events), TurnOutcome::Done);
    let events =
        ended(json!({"role":"assistant","stopReason":"aborted","rawStopReason":"refusal"}));
    assert_eq!(outcome(&events), TurnOutcome::Interrupted);
}

fn update(kind: &str, delta: &str) -> Value {
    json!({"type":"message_update","assistantMessageEvent":{"type":kind,"contentIndex":0,"delta":delta}})
}

/// Plays `count` empty thinking blocks; whether the last one asked for the turn to stop.
fn empty_blocks(t: &mut Translator, count: u32) -> bool {
    let mut stop = false;
    for _ in 0..count {
        assert!(!stop, "only the last block stops the turn");
        for kind in ["thinking_start", "thinking_delta", "thinking_end"] {
            t.translate(&update(kind, ""), "turn");
        }
        stop = t.take_thinking_stop();
        t.translate(
            &json!({"type":"message_start","message":{"role":"assistant"}}),
            "turn",
        );
    }
    stop
}

#[test]
fn a_loop_of_empty_thinking_fails_the_turn_however_it_ends() {
    for ending in [
        json!({"role":"assistant","stopReason":"aborted"}),
        json!({"role":"assistant","stopReason":"error","errorMessage":"Request was aborted"}),
        json!({"role":"assistant","stopReason":"stop"}),
    ] {
        let mut t = translator();
        t.start_turn();
        assert!(empty_blocks(&mut t, EMPTY_THINKING_LIMIT));
        assert!(!t.take_thinking_stop(), "asked once");
        t.translate(&json!({"type":"message_end","message":ending}), "turn");
        let events = t.translate(&json!({"type":"agent_settled","aborted":true}), "turn");
        let expected = empty_thinking_failure("Pi");
        let reason = expected.message.clone();
        assert_eq!(failures(&events), [expected]);
        assert_eq!(outcome(&events), TurnOutcome::Failed { reason });
        // The next turn starts clean.
        t.start_turn();
        let events = t.translate(&json!({"type":"agent_settled"}), "next");
        assert_eq!(outcome(&events), TurnOutcome::Done);
    }
}

#[test]
fn a_stop_by_the_person_wins_over_the_loop() {
    let mut t = translator();
    t.start_turn();
    assert!(empty_blocks(&mut t, EMPTY_THINKING_LIMIT));
    t.interrupt();
    let events = t.translate(&json!({"type":"agent_settled","aborted":true}), "turn");
    assert_eq!(outcome(&events), TurnOutcome::Interrupted);
}

#[test]
fn text_and_tools_start_a_new_count() {
    let steps = [
        vec![update("thinking_delta", "hm"), update("thinking_end", "")],
        vec![update("text_delta", "so")],
        vec![update("toolcall_start", "")],
        vec![json!({"type":"tool_execution_start","toolCallId":"c","toolName":"bash","args":{}})],
    ];
    for step in steps {
        let mut t = translator();
        assert!(!empty_blocks(&mut t, EMPTY_THINKING_LIMIT - 1));
        for record in &step {
            t.translate(record, "turn");
        }
        assert!(!t.take_thinking_stop());
        t.translate(
            &json!({"type":"message_start","message":{"role":"assistant"}}),
            "turn",
        );
        assert!(!empty_blocks(&mut t, EMPTY_THINKING_LIMIT - 1), "{step:?}");
        assert!(empty_blocks(&mut t, 1), "{step:?}");
    }
}
