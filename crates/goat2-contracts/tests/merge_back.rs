use goat2_contracts::{ClientFrame, LogLine};
use serde_json::{Value, json};

#[test]
fn merge_back_is_closed_bounded_and_explicit() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let base = json!({"type":"merge_back","reqId":"r","clientRequestId":"c","threadId":"fork","targetThreadId":"origin"});
    for run in [None, Some(json!("run"))] {
        let mut value = base.clone();
        if let Some(run) = run {
            value["runId"] = run;
        }
        assert!(validator.is_valid(&value));
        let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(frame.client_request_id(), Some("c"));
        assert_eq!(serde_json::to_value(frame).unwrap(), value);
    }
    let mut invalid = Vec::new();
    for (field, value) in [
        ("runId", Value::Null),
        ("unknown", json!("secret")),
        ("threadId", json!("")),
        ("targetThreadId", json!("x".repeat(257))),
        ("runId", json!("")),
        ("reqId", json!("")),
        ("clientRequestId", json!("a".repeat(257))),
    ] {
        let mut frame = base.clone();
        frame[field] = value;
        invalid.push(frame);
    }
    let mut missing = base.clone();
    missing.as_object_mut().unwrap().remove("targetThreadId");
    invalid.push(missing);
    for value in invalid {
        assert!(!validator.is_valid(&value), "{value}");
        let error = serde_json::from_value::<ClientFrame>(value)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("secret"));
    }
    let mut utf16 = base;
    utf16["reqId"] = json!("😀".repeat(129));
    assert!(serde_json::from_value::<ClientFrame>(utf16).is_err());
}

#[test]
fn input_metadata_roundtrips_and_rejects_null_and_invalid_hash() {
    let base: Value =
        serde_json::from_str(include_str!("fixtures/log_line/input_accepted.json")).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(LogLine)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut enriched = base.clone();
    enriched["kind"] = json!("merge_back");
    enriched["source"] = json!({"threadId":"fork","epoch":"epoch","seq":3,"runId":"run"});
    enriched["requestHash"] = json!("a".repeat(64));
    for value in [base.clone(), enriched.clone(), {
        let mut v = enriched.clone();
        v["kind"] = json!("future_kind");
        v
    }] {
        assert!(validator.is_valid(&value));
        assert_eq!(
            serde_json::to_value(serde_json::from_value::<LogLine>(value.clone()).unwrap())
                .unwrap(),
            value
        );
    }
    let mut missing_epoch = enriched.clone();
    missing_epoch["source"]
        .as_object_mut()
        .unwrap()
        .remove("epoch");
    assert!(!validator.is_valid(&missing_epoch));
    assert!(serde_json::from_value::<LogLine>(missing_epoch).is_err());
    for field in ["kind", "source", "requestHash"] {
        let mut value = enriched.clone();
        value[field] = Value::Null;
        assert!(!validator.is_valid(&value), "{field}");
        assert!(serde_json::from_value::<LogLine>(value).is_err(), "{field}");
    }
    for hash in [
        "a".repeat(63),
        "A".repeat(64),
        "g".repeat(64),
        "a".repeat(65),
    ] {
        let mut value = enriched.clone();
        value["requestHash"] = json!(hash);
        assert!(!validator.is_valid(&value));
        assert!(serde_json::from_value::<LogLine>(value).is_err());
    }
}

#[test]
fn legacy_fork_pointer_accepts_missing_epoch() {
    let value = json!({"threadId":"fork", "seq":3, "runId":null});
    let schema = serde_json::to_value(schemars::schema_for!(goat2_contracts::ForkedFrom)).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&value));
    let fork: goat2_contracts::ForkedFrom = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(fork).unwrap(), value);
}

#[test]
fn old_input_line_keeps_its_exact_wire_bytes() {
    let old = r#"{"v":1,"seq":1,"at":"2026-11-28T10:00:00Z","type":"input.accepted","inputId":"example","from":{"kind":"user"},"mode":"steer","text":"example","clientRequestId":"example"}"#;
    let line: LogLine = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&line).unwrap(), old);
}

#[test]
fn old_checkpoint_with_queued_input_keeps_its_exact_wire_bytes() {
    let old = include_str!("fixtures/old_checkpoint_wire.txt").trim_end();
    let line: LogLine = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&line).unwrap(), old);
}
