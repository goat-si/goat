//! Turns a provider's content policy stopped, and loops of empty thinking, through Pi.

use super::*;
use goat2_contracts::ProviderFailure;
use goat2_engine_api::{
    ECHO_LOOP_BROKEN, EMPTY_THINKING_LIMIT, TurnOutcome, echo_loop_failure, empty_thinking_failure,
    policy_refusal_failure, policy_refusal_message,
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

fn body_text(events: &[EngineEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                TurnItemBody::Compaction { summary, .. } => summary.clone(),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn streaming_echo_loop_terminates_only_the_response_strips_echoes_and_keeps_session_usable() {
    use goat2_engine_api::PolicyRefusalRecoveryConfig;
    let mut t = translator().with_policy_refusal_recovery(PolicyRefusalRecoveryConfig::opt_in());
    let tx = |t: &mut Translator, s: &str, id: &str| t.translate(&update("text_delta", s), id);
    t.start_turn();
    t.record_user_prompt("t1", "in-1", "status");
    for n in 1..=2 {
        tx(&mut t, &format!("<goat_memory>{n}</goat_memory>\n"), "t1");
        assert!(!t.take_echo_loop_stop());
    }
    let trig = tx(&mut t, "Opening.\n<goat_memory>3</goat_memory>\nrun", "t1");
    let has_prefix = trig
        .iter()
        .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "Opening.\n"));
    assert!(has_prefix && t.take_echo_loop_stop() && !t.take_echo_loop_stop());
    assert!(t.had_echo_loop_in_session() && tx(&mut t, "more echo\n", "t1").is_empty());

    let aborted =
        json!({"type":"message_end","message":{"role":"assistant","stopReason":"aborted"}});
    let mut ev = t.translate(&aborted, "t1");
    ev.extend(t.translate(&json!({"type":"agent_settled","aborted":true}), "t1"));
    assert_eq!(body_text(&ev), vec!["Opening.\n"]);
    let exp = echo_loop_failure("Pi");
    assert_eq!(exp.code.as_deref(), Some(ECHO_LOOP_BROKEN));
    assert_eq!(failures(&ev), std::slice::from_ref(&exp));
    let reason = exp.message;
    assert_eq!(outcome(&ev), TurnOutcome::Failed { reason });

    let c = json!({"type":"compaction_end","result":{"summary":"Kept.\n<goat_memory>x</goat_memory>\n```xml\n<goat_memory>f</goat_memory>\n```\n","tokensBefore":5000,"estimatedTokensAfter":1200}});
    let summary = &body_text(&t.translate(&c, "t1"))[0];
    assert!(summary.contains("Kept.") && !summary.contains("<goat_memory>x</goat_memory>"));
    assert!(summary.contains("```xml\n<goat_memory>f</goat_memory>\n```"));

    t.start_turn();
    t.record_user_prompt("t2", "in-2", "write and summarize");
    let ts = json!({"type":"tool_execution_start","toolCallId":"cw","toolName":"write","args":{}});
    let te = json!({"type":"tool_execution_end","toolCallId":"cw","toolName":"write","result":{"content":"ok"}});
    let rf = json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","rawStopReason":"refusal"}});
    for rec in [&ts, &te, &rf] {
        t.translate(rec, "t2");
    }
    t.stage_policy_refusal_recovery("t2").expect("stage");
    let done = t.commit_policy_refusal_recovery().expect("commit");
    assert!(done.non_rerun_call_ids.contains("cw") && !t.may_execute_tool_call("cw"));
    assert!(t.translate(&ts, "t3").is_empty());

    t.start_turn();
    assert!(!tx(&mut t, "Recovered next turn.", "t3").is_empty());
    let settled = t.translate(&json!({"type":"agent_settled"}), "t3");
    assert_eq!(outcome(&settled), TurnOutcome::Done);
}

#[test]
fn fenced_code_blocks_never_trigger_and_unterminated_fourth_line_triggers_at_message_end() {
    let mut t = translator();
    t.start_turn();
    let long = "    assert_eq!(status, Ok(StreamStatus::HealthyAndUninterrupted));\n";
    let body = format!(
        "Ex:\n```xml\n<goat_memory>1</goat_memory>\n<goat_memory>2</goat_memory>\n<goat_memory>3</goat_memory>\n{long}{long}{long}{long}```\nDone.\n"
    );
    for chunk in body.split_inclusive('\n') {
        assert!(!t.translate(&update("text_delta", chunk), "tf").is_empty());
        assert!(!t.take_echo_loop_stop());
    }
    let stop = json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop"}});
    t.translate(&stop, "tf");
    let done = t.translate(&json!({"type":"agent_settled"}), "tf");
    assert_eq!(outcome(&done), TurnOutcome::Done);

    t.start_turn();
    let rep = "Repeated non-fenced line exceeding the minimum character length threshold.";
    for n in 0..4 {
        let s = if n < 3 {
            format!("{rep}\n")
        } else {
            rep.to_owned()
        };
        t.translate(&update("text_delta", &s), "tm");
    }
    let ev = t.translate(&stop, "tm");
    assert!(t.take_echo_loop_stop() && body_text(&ev)[0].matches(rep).count() == 1);
}
