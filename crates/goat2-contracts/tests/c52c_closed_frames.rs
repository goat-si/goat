use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn frames() -> Vec<Value> {
    vec![
        json!({"type":"subscribe_projects","subId":"s"}),
        json!({"type":"pull_request_list","reqId":"r","clientRequestId":"c","cwd":"/repo","state":"all","involvement":"all","limit":20}),
        json!({"type":"settle_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"unsettle_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"snooze_thread","reqId":"r","clientRequestId":"c","threadId":"t","snoozedUntil":"2024-02-29T00:00:00Z"}),
        json!({"type":"unsnooze_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"set_auto_settle","reqId":"r","clientRequestId":"c","threadId":"t","enabled":true}),
        json!({"type":"handoff_take_over","reqId":"r","clientRequestId":"c","threadId":"t","requestId":"q"}),
    ]
}

#[test]
fn closed_frames_reject_unknown_fields_without_echoing() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut failures = Vec::new();
    for mut frame in frames() {
        assert!(validator.is_valid(&frame));
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
        let name = frame["type"].as_str().unwrap().to_owned();
        frame["private_field_sentinel"] = json!("private_value_sentinel");
        match serde_json::from_value::<ClientFrame>(frame.clone()) {
            Ok(_) => failures.push(format!("{name}: serde accepted unknown field")),
            Err(error) => {
                let error = error.to_string();
                if error != "invalid client frame" {
                    failures.push(format!("{name}: unexpected error: {error}"));
                }
            }
        }
        if validator.is_valid(&frame) {
            failures.push(format!("{name}: schema accepted unknown field"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn legacy_frames_remain_open() {
    let frame = json!({"type":"subscribe_settings","subId":"s","futureField":"value"});
    assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&frame));
}

#[test]
fn pull_request_list_validates_its_closed_inputs() {
    let base = json!({"type":"pull_request_list","reqId":"r","clientRequestId":"c","cwd":"/repo","state":"all","involvement":"all","limit":20});
    assert!(serde_json::from_value::<ClientFrame>(base.clone()).is_ok());
    for (key, value) in [
        ("limit", json!(0)),
        ("limit", json!(51)),
        ("query", json!(null)),
        ("query", json!("x".repeat(201))),
        ("repository", json!("bad")),
        ("state", json!("future")),
        ("author", json!("bad--login")),
        ("author", json!("a".repeat(40))),
        ("draft", json!(null)),
        ("review", json!("unknown")),
        ("checks", json!("unknown")),
        ("labels", json!(["bug\" is:open"])),
        ("labels", json!(["a".repeat(101)])),
        ("labels", json!([])),
        ("labels", json!(vec!["bug"; 11])),
        ("labels", json!(["bug\u{2028}is:open"])),
    ] {
        let mut frame = base.clone();
        frame[key] = value;
        assert!(
            serde_json::from_value::<ClientFrame>(frame).is_err(),
            "accepted {key}"
        );
    }
    let mut invalid = base.clone();
    let mut filtered = base.clone();
    filtered["author"] = json!("alice");
    filtered["draft"] = json!(false);
    filtered["review"] = json!("approved");
    filtered["checks"] = json!("passing");
    filtered["labels"] = json!(["bug", "needs review"]);
    assert!(serde_json::from_value::<ClientFrame>(filtered.clone()).is_ok());
    filtered["checks"] = json!("pending");
    assert!(serde_json::from_value::<ClientFrame>(filtered).is_ok());
    invalid["cursor"] =
        json!({"updatedBefore":"not-a-timestamp","delivered":1,"scopeHash":"not-a-hash"});
    assert!(serde_json::from_value::<ClientFrame>(invalid.clone()).is_err());
    let mut unicode = base.clone();
    unicode["query"] = json!("😀".repeat(100));
    assert!(serde_json::from_value::<ClientFrame>(unicode.clone()).is_ok());
    unicode["query"] = json!("😀".repeat(101));
    assert!(serde_json::from_value::<ClientFrame>(unicode).is_err());
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        !validator.is_valid(&invalid),
        "schema accepted malformed cursor"
    );
    for (key, value) in [
        ("limit", json!(51)),
        ("query", json!("x".repeat(201))),
        ("repository", json!("bad")),
        ("query", json!(null)),
        ("labels", json!(["bug\" is:open"])),
        ("labels", json!([])),
        ("labels", json!(vec!["bug"; 11])),
        ("labels", json!(["bug\u{2028}is:open"])),
    ] {
        let mut frame = base.clone();
        frame[key] = value;
        assert!(!validator.is_valid(&frame), "schema accepted {key}");
    }
}
