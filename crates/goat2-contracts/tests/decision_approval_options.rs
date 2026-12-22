//! The inbox approval record carries the choices the request offers (`DecisionPendingApproval.options`),
//! so an approval card in the inbox shows "Allow session" only when the request offers it.

use goat2_contracts::limits::*;
use goat2_contracts::{ApprovalDecision, ApprovalOption, DecisionItem};
use serde_json::{Value, json};

const WITH_OPTIONS: &str = include_str!("fixtures/decision_item/pending_approval_options.json");
const WITHOUT_OPTIONS: &str = include_str!("fixtures/decision_item/pending_request.json");

fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn item(v: Value) -> DecisionItem {
    serde_json::from_value(v).unwrap()
}

fn with_options(options: Value) -> Value {
    let mut v = value(WITH_OPTIONS);
    v["pending"]["approval"]["options"] = options;
    v
}

fn options(item: &DecisionItem) -> &[ApprovalOption] {
    let approval = item.pending.as_ref().unwrap().approval.as_ref().unwrap();
    approval.options.as_deref().unwrap()
}

#[test]
fn the_offered_choices_round_trip_and_match_the_schema() {
    let v = value(WITH_OPTIONS);
    let mut parsed = item(v.clone());
    assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
    assert!(!parsed.clamp_for_wire(), "ordinary choices fit the bounds");
    assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
    assert_eq!(
        options(&parsed)
            .iter()
            .map(|o| o.decision.clone())
            .collect::<Vec<_>>(),
        [ApprovalDecision::Accept, ApprovalDecision::Decline],
        "a request that offers no session choice carries none"
    );

    let schema = goat2_contracts::codegen::schema_value::<DecisionItem>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&v));
    for bad in [
        json!("accept"),
        json!([{"label": "no decision"}]),
        json!([{"decision": "accept"}]),
    ] {
        let v = with_options(bad);
        assert!(!validator.is_valid(&v), "{v}");
        assert!(serde_json::from_value::<DecisionItem>(v).is_err());
    }
}

#[test]
fn an_item_from_a_host_without_the_field_still_reads_and_stays_absent() {
    let v = value(WITHOUT_OPTIONS);
    let parsed = item(v.clone());
    let approval = parsed.pending.as_ref().unwrap().approval.as_ref().unwrap();
    assert_eq!(approval.options, None);
    assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
}

#[test]
fn a_choice_this_version_does_not_know_is_kept() {
    let v = with_options(json!([{"decision": "acceptForProject", "label": "Allow in project"}]));
    assert_eq!(serde_json::to_value(item(v.clone())).unwrap(), v);
}

#[test]
fn choices_are_bounded_and_a_decision_is_never_cut() {
    let long = "d".repeat(DECISION_VALUE_MAX_CHARS + 1);
    let mut choices = vec![json!({"decision": long, "label": "too long to answer with"})];
    choices.extend((0..20).map(|i| {
        json!({
            "decision": format!("choice-{i}"),
            "label": "\u{1}".repeat(DECISION_LABEL_MAX_CHARS + 1),
            "warning": "\u{1}".repeat(DECISION_DETAIL_MAX_CHARS + 1),
        })
    }));
    let mut it = item(with_options(json!(choices)));
    assert!(it.clamp_for_wire());
    assert!(it.truncated);
    let kept = options(&it);
    assert_eq!(kept.len(), DECISION_QUESTION_OPTIONS_MAX);
    for (i, option) in kept.iter().enumerate() {
        assert_eq!(json!(option.decision), json!(format!("choice-{i}")));
        assert_eq!(option.label.chars().count(), DECISION_LABEL_MAX_CHARS);
        assert_eq!(
            option.warning.as_ref().unwrap().chars().count(),
            DECISION_DETAIL_MAX_CHARS
        );
    }
    let once = it.clone();
    assert!(!it.clamp_for_wire());
    assert_eq!(it, once);
}

/// Every text and list of the item at its bound, each character six bytes of JSON.
#[test]
fn a_full_item_with_full_choices_stays_under_the_byte_bound() {
    let ctl = |n: usize| "\u{1}".repeat(n);
    let id = |i: usize| format!("{i:03}{}", ctl(DECISION_ID_MAX_CHARS - 3));
    let host_id = ctl(DECISION_ID_MAX_CHARS);
    let n = 5_000;
    let choices = |key: &str, detail: &str| -> Vec<Value> {
        (0..40)
            .map(|i| json!({key: id(i), "label": ctl(n), detail: ctl(n)}))
            .collect()
    };
    let questions: Vec<Value> = (0..10)
        .map(|i| {
            let options: Vec<Value> = (0..40)
                .map(|j| json!({"label": ctl(n), "description": ctl(n), "value": id(j), "preview": ctl(n)}))
                .collect();
            json!({"id": id(i), "header": ctl(n), "question": ctl(n), "initialAnswer": ctl(n), "options": options})
        })
        .collect();
    let mut v = value(WITH_OPTIONS);
    for key in ["id", "botId", "createdAt", "updatedAt", "expiresAt"] {
        v[key] = json!(host_id);
    }
    for key in [
        "title",
        "context",
        "answer",
        "answeredBy",
        "answeredByLabel",
        "externalSendWarning",
    ] {
        v[key] = json!(ctl(n));
    }
    v["from"] = json!({"threadId": host_id, "threadTitle": ctl(n), "parentThreadId": host_id, "parentThreadTitle": ctl(n)});
    v["dock"] = json!({"threadId": host_id, "requestId": host_id});
    v["options"] = json!(choices("id", "consequence"));
    v["recommended"] = json!(id(0));
    v["escalation"] = json!({"by": ctl(n), "at": host_id, "reason": ctl(n)});
    v["approvalOrigin"] = json!({"threadId": host_id, "parentThreadId": host_id, "botName": ctl(n), "role": ctl(n), "depth": 3});
    v["pending"] = json!({
        "threadId": host_id,
        "requestId": host_id,
        "questions": questions,
        "approval": {"kind": "command", "prompt": ctl(n), "options": choices("decision", "warning")},
    });
    let mut it = item(v);
    assert!(it.clamp_for_wire());
    assert_eq!(options(&it).len(), DECISION_QUESTION_OPTIONS_MAX);
    let bytes = serde_json::to_string(&it).unwrap().len();
    assert!(bytes <= DECISION_ITEM_MAX_BYTES, "{bytes} bytes");
}
