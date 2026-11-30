use goat2_contracts::{ClientFrame, LogLine};
use serde_json::{Value, json};

#[test]
fn creation_logs_preserve_legacy_and_fork_metadata() {
    let old: Value =
        serde_json::from_str(include_str!("fixtures/log_line/thread_created.json")).unwrap();
    let legacy: LogLine = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(legacy).unwrap(), old);

    let mut fork = old;
    fork["forkedFrom"] =
        json!({"threadId":"source", "epoch":"source-epoch", "seq":3, "runId":"run"});
    fork["engineRef"] = json!({"driver":"codex", "id":"native"});
    fork["workspace"] = json!({"mode":"local", "root":"/repo", "worktreePath":null, "branch":null, "baseRef":null, "managed":false, "preparation":null});
    fork["clientRequestId"] = json!("request");
    fork["requestHash"] = json!("a".repeat(64));
    let parsed: LogLine = serde_json::from_value(fork.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), fork);
    let schema = serde_json::to_value(schemars::schema_for!(LogLine)).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&fork));
}

#[test]
fn fork_thread_wire_defaults_and_schema() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (worktree, expected) in [
        (json!({}), true),
        (json!({"includeUncommitted":false}), false),
    ] {
        let input = json!({"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"source", "worktree":worktree});
        assert!(validator.is_valid(&input));
        let frame: ClientFrame = serde_json::from_value(input).unwrap();
        assert_eq!(frame.client_request_id(), Some("c"));
        let output = serde_json::to_value(frame).unwrap();
        assert_eq!(output["worktree"]["includeUncommitted"], expected);
        assert!(validator.is_valid(&output));
    }
    let minimal =
        json!({"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"source"});
    assert!(validator.is_valid(&minimal));
    let frame: ClientFrame = serde_json::from_value(minimal.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), minimal);
    let mut child = minimal.clone();
    child["parent"] = json!("parent-thread");
    assert!(validator.is_valid(&child));
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<ClientFrame>(child.clone()).unwrap())
            .unwrap(),
        child
    );
    let invalid = json!({"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"source", "worktree":{"includeUncommitted":"yes"}});
    assert!(!validator.is_valid(&invalid));
    assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
}

#[test]
fn fork_frame_rejects_invalid_input_without_echoing_unknown_fields() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let base =
        json!({"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"source"});
    let mut invalid = Vec::new();
    for field in ["runId", "title", "worktree", "parent"] {
        let mut value = base.clone();
        value[field] = Value::Null;
        invalid.push(value);
    }
    for field in ["reqId", "clientRequestId", "parent"] {
        for id in [String::new(), "a".repeat(257)] {
            let mut value = base.clone();
            value[field] = json!(id);
            invalid.push(value);
        }
        let mut value = base.clone();
        value[field] = json!("😀".repeat(129));
        assert!(serde_json::from_value::<ClientFrame>(value).is_err());
    }
    for (field, value) in [
        ("title", json!("a".repeat(201))),
        ("worktree", json!({"includeUncommitted":null})),
        ("worktree", json!({"unknown":"SECRET_SENTINEL"})),
        ("unknown", json!("SECRET_SENTINEL")),
    ] {
        let mut frame = base.clone();
        frame[field] = value;
        invalid.push(frame);
    }
    for value in invalid {
        assert!(!validator.is_valid(&value), "{value}");
        let error = serde_json::from_value::<ClientFrame>(value)
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid client frame"), "{error}");
        assert!(!error.contains("SECRET_SENTINEL"));
    }
    for (title, expected) in [("  \t", None), ("  name  ", Some("  name  "))] {
        let mut frame = base.clone();
        frame["title"] = json!(title);
        let output =
            serde_json::to_value(serde_json::from_value::<ClientFrame>(frame).unwrap()).unwrap();
        assert_eq!(output.get("title").and_then(Value::as_str), expected);
    }
    let mut frame = base;
    frame["title"] = json!("😀".repeat(200));
    assert!(validator.is_valid(&frame));
    assert!(serde_json::from_value::<ClientFrame>(frame).is_ok());
}

#[test]
fn fork_creation_rejects_nulls_bad_ids_and_hashes() {
    let base: Value =
        serde_json::from_str(include_str!("fixtures/log_line/thread_created.json")).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(LogLine)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for field in [
        "forkedFrom",
        "engineRef",
        "workspace",
        "clientRequestId",
        "requestHash",
    ] {
        let mut value = base.clone();
        value[field] = Value::Null;
        assert!(!validator.is_valid(&value), "{field}");
        assert!(serde_json::from_value::<LogLine>(value).is_err(), "{field}");
    }
    let mut bad_epoch = base.clone();
    bad_epoch["forkedFrom"] = json!({"threadId":"source", "epoch":null, "seq":3, "runId":null});
    assert!(!validator.is_valid(&bad_epoch));
    assert!(serde_json::from_value::<LogLine>(bad_epoch).is_err());
    for id in [String::new(), "a".repeat(257), "😀".repeat(129)] {
        let mut value = base.clone();
        value["clientRequestId"] = json!(id);
        assert!(serde_json::from_value::<LogLine>(value).is_err());
    }
    for hash in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
    ] {
        let mut value = base.clone();
        value["requestHash"] = json!(hash);
        assert!(!validator.is_valid(&value));
        assert!(serde_json::from_value::<LogLine>(value).is_err());
    }
    let mut legacy_origin = base;
    legacy_origin["forkedFrom"] = json!({"threadId":"source", "seq":3, "runId":null});
    assert!(validator.is_valid(&legacy_origin));
    assert!(serde_json::from_value::<LogLine>(legacy_origin).is_ok());
}
