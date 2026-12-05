//! Lane goat2_decision_free_text: a durable decision takes a typed answer (`text`) besides its
//! options, and `decision.answer` names the asking thread's machine (`host`, v1
//! `DecisionAnswerInput.host` in packages/contracts/src/decisions.ts @ 916b5ccc1b2).

use goat2_contracts::limits::DECISION_ANSWER_MAX_CHARS;
use goat2_contracts::{DecisionAnswerInput, HostFrame, codegen};
use serde_json::json;

#[test]
fn a_typed_answer_is_trimmed_and_carried_without_an_option() {
    let input: DecisionAnswerInput = serde_json::from_value(json!({
        "id": "decision:thr_1:dec_1",
        "host": "cc-13",
        "text": "  Ship it Friday, after QA  ",
        "reason": "the person wrote it",
    }))
    .unwrap();
    assert_eq!(input.text.as_deref(), Some("Ship it Friday, after QA"));
    assert_eq!(input.option_id, None);
    assert_eq!(input.host.as_deref(), Some("cc-13"));
    let back = serde_json::to_value(&input).unwrap();
    assert_eq!(back["text"], "Ship it Friday, after QA");
    assert!(back.get("optionId").is_none());
}

#[test]
fn a_blank_or_too_long_typed_answer_is_refused() {
    for text in [
        json!("   "),
        json!(""),
        json!("x".repeat(DECISION_ANSWER_MAX_CHARS + 1)),
    ] {
        let parsed = serde_json::from_value::<DecisionAnswerInput>(json!({
            "id": "decision:thr_1:dec_1",
            "text": text,
            "reason": "r",
        }));
        assert!(parsed.is_err(), "accepted {text}");
    }
    let at_bound: DecisionAnswerInput = serde_json::from_value(json!({
        "id": "decision:thr_1:dec_1",
        "text": "x".repeat(DECISION_ANSWER_MAX_CHARS),
        "reason": "r",
    }))
    .unwrap();
    assert_eq!(
        at_bound.text.map(|t| t.chars().count()),
        Some(DECISION_ANSWER_MAX_CHARS)
    );
}

#[test]
fn the_schema_bounds_the_typed_answer_like_serde() {
    let schema = codegen::schema_value::<DecisionAnswerInput>();
    let text = &schema["properties"]["text"];
    assert_eq!(text["maxLength"], json!(DECISION_ANSWER_MAX_CHARS));
    assert_eq!(text["minLength"], json!(1));
    assert!(schema["properties"].get("host").is_some());
}

#[test]
fn host_status_says_when_the_host_takes_a_typed_decision_answer() {
    let frame: HostFrame = serde_json::from_value(json!({
        "type": "host_status",
        "subId": "s",
        "pressure": {"level": "ok", "since": "2026-12-05T00:00:00Z", "reasons": [], "loadPerCore": null, "eventLoopDelayMs": null},
        "disk": {"level": "ok", "since": "2026-12-05T00:00:00Z", "availableBytes": 1, "totalBytes": 2},
        "admission": {"running": 0, "waiting": 0, "waitingThreadIds": [], "maxRuns": null},
        "decisionFreeText": true,
    }))
    .unwrap();
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(value["decisionFreeText"], true);
    let HostFrame::HostStatus {
        decision_free_text, ..
    } = frame
    else {
        panic!("not host_status");
    };
    assert!(decision_free_text);
}
