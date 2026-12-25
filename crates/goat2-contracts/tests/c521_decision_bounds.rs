//! C5-21 DecisionItem wire bounds (lane E): `truncated` is absent-only (written only as true), and
//! `clamp_for_wire` keeps one item under DECISION_ITEM_MAX_BYTES even when every field is huge.

use goat2_contracts::limits::*;
use goat2_contracts::{DECISION_REASON_MAX_UTF16, DecisionItem};
use serde_json::{Value, json};

fn base() -> Value {
    serde_json::from_str(include_str!("fixtures/decision_item/pending_request.json")).unwrap()
}

fn item(v: Value) -> DecisionItem {
    serde_json::from_value(v).unwrap()
}

/// A string of `n` control characters: each one is 6 bytes of JSON (\u0001), the worst case.
fn ctl(n: usize) -> String {
    "\u{1}".repeat(n)
}

fn huge(n: usize) -> Value {
    // Ids, answer values and host-made ids at their bound, every character escaped.
    let id = |i: usize| format!("{i:03}{}", ctl(DECISION_ID_MAX_CHARS - 3));
    let host_id = ctl(DECISION_ID_MAX_CHARS);
    let question = |i: usize| {
        json!({
            "id": id(i), "header": ctl(n), "question": ctl(n), "initialAnswer": ctl(n),
            "options": (0..n.min(40)).map(|j| json!({
                "label": ctl(n), "description": ctl(n), "value": id(j), "preview": ctl(n)
            })).collect::<Vec<_>>()
        })
    };
    let mut v = base();
    v["id"] = json!(host_id);
    v["title"] = json!(ctl(n));
    v["context"] = json!(ctl(n));
    v["from"] = json!({"threadId": host_id, "threadTitle": ctl(n), "parentThreadId": host_id, "parentThreadTitle": ctl(n)});
    v["dock"] = json!({"threadId": host_id, "requestId": host_id});
    v["botId"] = json!(host_id);
    v["createdAt"] = json!(host_id);
    v["updatedAt"] = json!(host_id);
    v["expiresAt"] = json!(host_id);
    v["options"] = json!(
        (0..n.min(40))
            .map(|i| json!({"id": id(i), "label": ctl(n), "consequence": ctl(n)}))
            .collect::<Vec<_>>()
    );
    v["recommended"] = json!(id(0));
    v["answer"] = json!(ctl(n));
    v["answeredBy"] = json!(ctl(n));
    v["answeredByLabel"] = json!(ctl(n));
    v["escalation"] = json!({"by": ctl(n), "at": host_id, "reason": ctl(n)});
    v["pending"]["questions"] = json!((0..10).map(question).collect::<Vec<_>>());
    v["pending"]["threadId"] = json!(host_id);
    v["pending"]["requestId"] = json!(host_id);
    v["pending"]["toolCallId"] = json!(host_id);
    v["pending"]["parentToolCallId"] = json!(host_id);
    v["pending"]["approval"] = json!({"kind": "command", "prompt": ctl(n)});
    v["approvalOrigin"] = json!({
        "threadId": host_id,
        "parentThreadId": host_id,
        "botName": ctl(n),
        "role": ctl(n),
        "depth": 3
    });
    v["externalSendWarning"] = json!(ctl(n));
    v
}

#[test]
fn todays_items_are_unchanged_and_truncated_is_absent_only() {
    for text in [
        include_str!("fixtures/decision_item/pending_request.json"),
        include_str!("fixtures/decision_item/open_decision.json"),
    ] {
        let v: Value = serde_json::from_str(text).unwrap();
        let mut parsed: DecisionItem = serde_json::from_value(v.clone()).unwrap();
        assert!(!parsed.truncated);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
        assert!(
            !parsed.clamp_for_wire(),
            "an ordinary item is already within the bounds"
        );
        assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
    }
    let schema = goat2_contracts::codegen::schema_value::<DecisionItem>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut v = base();
    v["truncated"] = json!(true);
    assert!(validator.is_valid(&v));
    assert_eq!(serde_json::to_value(item(v.clone())).unwrap(), v);
    for bad in [json!(false), Value::Null, json!("yes")] {
        v["truncated"] = bad;
        assert!(!validator.is_valid(&v), "{v}");
        assert!(
            serde_json::from_value::<DecisionItem>(v.clone()).is_err(),
            "{v}"
        );
    }
}

#[test]
fn a_huge_item_is_clamped_under_the_byte_bound() {
    let mut it = item(huge(20_000));
    assert!(it.clamp_for_wire());
    assert!(it.truncated);
    let wire = serde_json::to_string(&it).unwrap();
    assert!(
        wire.len() <= DECISION_ITEM_MAX_BYTES,
        "{} bytes",
        wire.len()
    );
    assert!(
        wire.len() * 2 <= INBOX_PART_MAX_BYTES,
        "well under one inbox part"
    );
    assert_eq!(it.title.chars().count(), DECISION_TITLE_MAX_CHARS);
    assert_eq!(it.context.chars().count(), REQUEST_CONTEXT_MAX_CHARS);
    assert_eq!(it.options.len(), DECISION_OPTIONS_MAX);
    assert!(
        it.options
            .iter()
            .all(|o| o.label.chars().count() == DECISION_LABEL_MAX_CHARS
                && o.consequence.chars().count() == DECISION_DETAIL_MAX_CHARS)
    );
    let pending = it.pending.as_ref().unwrap();
    assert_eq!(pending.questions.len(), DECISION_QUESTIONS_MAX);
    for q in &pending.questions {
        assert_eq!(q.options.len(), DECISION_QUESTION_OPTIONS_MAX);
        assert_eq!(q.question.chars().count(), DECISION_QUESTION_MAX_CHARS);
    }
    assert_eq!(
        pending
            .approval
            .as_ref()
            .unwrap()
            .prompt
            .as_ref()
            .unwrap()
            .chars()
            .count(),
        DECISION_PROMPT_MAX_CHARS
    );
    assert_eq!(
        it.escalation.as_ref().unwrap().reason.chars().count(),
        DECISION_REASON_MAX_UTF16
    );
    // Clamping again changes nothing.
    let once = it.clone();
    assert!(!it.clamp_for_wire());
    assert_eq!(it, once);
}

#[test]
fn ids_and_values_are_never_cut_their_option_or_question_is_left_out() {
    let mut v = base();
    v["options"] = json!([
        {"id": "x".repeat(DECISION_ID_MAX_CHARS + 1), "label": "too long an id", "consequence": "c"},
        {"id": "ok", "label": "fine", "consequence": "c"}
    ]);
    v["recommended"] = json!("x".repeat(DECISION_ID_MAX_CHARS + 1));
    v["pending"]["questions"] = json!([
        {"id": "q".repeat(DECISION_ID_MAX_CHARS + 1), "header": "h", "question": "q", "options": []},
        {"id": "q1", "header": "h", "question": "q", "options": [
            {"label": "long value", "description": "d", "value": "v".repeat(DECISION_VALUE_MAX_CHARS + 1)},
            {"label": "short value", "description": "d", "value": "v"}
        ]}
    ]);
    let mut it = item(v);
    assert!(it.clamp_for_wire());
    assert!(it.truncated);
    assert_eq!(
        it.options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["ok"]
    );
    assert_eq!(it.recommended, None, "the recommended option was left out");
    let questions = &it.pending.as_ref().unwrap().questions;
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].id, "q1");
    assert_eq!(questions[0].options.len(), 1);
    assert_eq!(questions[0].options[0].value.as_deref(), Some("v"));
}

#[test]
fn a_kept_recommendation_survives_when_other_options_are_left_out() {
    let mut v = base();
    v["options"] = json!(
        (0..25)
            .map(|i| json!({"id": format!("o{i}"), "label": "l", "consequence": "c"}))
            .collect::<Vec<_>>()
    );
    v["recommended"] = json!("o3");
    let mut it = item(v);
    assert!(it.clamp_for_wire());
    assert_eq!(it.options.len(), DECISION_OPTIONS_MAX);
    assert_eq!(it.recommended.as_deref(), Some("o3"));
}

#[test]
fn a_label_that_is_the_answer_is_never_cut_and_a_stale_recommendation_is_dropped() {
    let mut v = base();
    let long_label = "l".repeat(DECISION_LABEL_MAX_CHARS + 10);
    v["pending"]["questions"] = json!([{"id": "q1", "header": "h", "question": "q", "options": [
        {"label": long_label, "description": "answered by its label"},
        {"label": "x".repeat(DECISION_VALUE_MAX_CHARS + 1), "description": "label too long to send"},
        {"label": "y".repeat(DECISION_LABEL_MAX_CHARS + 10), "description": "d", "value": "v"}
    ]}]);
    v["recommended"] = json!("not-an-option");
    let mut it = item(v);
    assert!(it.clamp_for_wire());
    let options = &it.pending.as_ref().unwrap().questions[0].options;
    assert_eq!(
        options.len(),
        2,
        "the option whose label-answer is too long is left out"
    );
    assert_eq!(
        options[0].label, long_label,
        "a label used as the answer is not cut"
    );
    assert_eq!(
        options[1].label.chars().count(),
        DECISION_LABEL_MAX_CHARS,
        "a label with a value is cut"
    );
    assert_eq!(it.recommended, None);
}

#[test]
fn a_tool_call_id_over_the_bound_is_left_out_and_never_cut() {
    let mut v = base();
    v["pending"]["toolCallId"] = json!("c".repeat(DECISION_ID_MAX_CHARS + 1));
    v["pending"]["parentToolCallId"] = json!("parent");
    let mut parsed = item(v);
    assert!(parsed.clamp_for_wire());
    let pending = parsed.pending.unwrap();
    assert_eq!(pending.tool_call_id, None);
    assert_eq!(pending.parent_tool_call_id.as_deref(), Some("parent"));
}
