//! A Claude answer that could not satisfy its output schema, and empty thinking deltas, through Pi.

use super::*;
use goat2_contracts::ProviderFailureClass;
use goat2_engine_api::TurnOutcome;
use serde_json::json;

fn translator(secrets: &[&str]) -> Translator {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    t.secrets = secrets.iter().map(|s| (*s).to_owned()).collect();
    t
}

const TEXT: &str = "Output did not match a strict schema (schema_enforcement_failed); SECRET";

fn failures(events: &[EngineEvent]) -> Vec<goat2_contracts::ProviderFailure> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::Error { failure, .. } => Some(failure.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn reason(events: &[EngineEvent]) -> String {
    events
        .iter()
        .find_map(|event| match event {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            } => Some(reason.clone()),
            _ => None,
        })
        .expect("a failed turn")
}

#[test]
fn a_schema_failure_is_typed_and_says_how_to_go_on() {
    for (partial, retried, says) in [
        (false, false, "Send the message again"),
        (true, false, "Ask it to continue"),
        (false, true, "Send the message again"),
    ] {
        let mut t = translator(&[]);
        let mut events = t.translate(
            &json!({"type":"message_start","message":{"role":"assistant"}}),
            "turn",
        );
        if partial {
            events.extend(t.translate(&json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Half"}}), "turn"));
        }
        events.extend(t.translate(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":TEXT}}), "turn"));
        if retried {
            events.extend(t.translate(&json!({"type":"auto_retry_start","attempt":1,"maxAttempts":1,"delayMs":1,"errorMessage":TEXT}), "turn"));
            events.extend(t.translate(
                &json!({"type":"auto_retry_end","success":false,"attempt":1,"finalError":TEXT}),
                "turn",
            ));
        }
        events.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));
        let reason = reason(&events);
        assert!(reason.contains("required output schema"), "{reason}");
        assert!(reason.contains(says), "{reason}");
        let failures = failures(&events);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(failures[0].class, ProviderFailureClass::ValidationError);
        assert_eq!(
            failures[0].code.as_deref(),
            Some("schema_enforcement_failed")
        );
        assert_eq!(failures[0].retryable, Some(true));
        assert!(!format!("{events:?}").contains("SECRET"));
    }
}

#[test]
fn an_empty_thinking_delta_is_a_sign_of_life_with_and_without_secrets() {
    for secrets in [&[][..], &["a-session-secret"][..]] {
        let mut t = translator(secrets);
        let delta = |kind: &str| json!({"type":"message_update","assistantMessageEvent":{"type":kind,"contentIndex":0,"delta":""}});
        let events = t.translate(&delta("thinking_delta"), "turn");
        assert!(
            matches!(&events[..], [EngineEvent::ContentDelta { stream_kind: ContentStreamKind::ReasoningText, text, .. }] if text.is_empty()),
            "{events:?}"
        );
        let mut t = translator(secrets);
        assert!(t.translate(&delta("text_delta"), "turn").is_empty());
    }
}

#[test]
fn a_tool_that_already_ran_asks_to_continue_and_a_new_turn_forgets_it() {
    let mut t = translator(&[]);
    let fail = json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":TEXT}});
    let settled = json!({"type":"agent_settled"});
    t.start_turn();
    for phase in ["tool_execution_start", "tool_execution_end"] {
        t.translate(&json!({"type":phase,"toolCallId":"c","toolName":"bash","args":{"command":"make"},"result":{"content":[]}}), "one");
    }
    t.translate(&fail, "one");
    assert!(reason(&t.translate(&settled, "one")).contains("Ask it to continue"));
    t.start_turn();
    t.translate(&fail, "two");
    assert!(reason(&t.translate(&settled, "two")).contains("Send the message again"));
}
