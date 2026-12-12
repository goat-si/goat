//! #5518: `run.accepted` without an engine turn. Imported GOAT 1 history has no engine turn, so the
//! line carries `"engineTurnRef": null` or no key at all; both decode, and a line that has one
//! keeps the exact wire shape it had before.

use goat2_contracts::LogLine;
use serde_json::{Value, json};

fn decode(value: Value) -> Result<LogLine, String> {
    serde_json::from_value::<LogLine>(value).map_err(|e| e.to_string())
}

fn accepted(extra: Value) -> Value {
    let mut line = json!({"v": 1, "seq": 5, "at": "2026-12-12T00:00:00Z", "type": "run.accepted", "runId": "r1"});
    for (key, value) in extra.as_object().unwrap() {
        line[key] = value.clone();
    }
    line
}

#[test]
fn a_null_engine_turn_ref_decodes_and_writes_back_without_the_key() {
    let line = decode(accepted(json!({"engineTurnRef": null}))).expect("null decodes");
    let written = serde_json::to_value(&line).unwrap();
    assert_eq!(
        written,
        accepted(json!({})),
        "none is written as an absent key"
    );
}

#[test]
fn an_absent_engine_turn_ref_decodes() {
    let line = decode(accepted(json!({}))).expect("absent decodes");
    assert_eq!(serde_json::to_value(&line).unwrap(), accepted(json!({})));
}

#[test]
fn a_present_engine_turn_ref_keeps_its_wire_shape() {
    let original = accepted(json!({"engineTurnRef": {"driver": "codex", "id": "turn-1"}}));
    let line = decode(original.clone()).expect("present decodes");
    assert_eq!(serde_json::to_value(&line).unwrap(), original);
}

#[test]
fn a_malformed_engine_turn_ref_is_still_refused() {
    let err = decode(accepted(json!({"engineTurnRef": "turn-1"}))).unwrap_err();
    assert!(err.contains("invalid type"), "{err}");
}
