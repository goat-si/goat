use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn frames() -> Vec<Value> {
    vec![
        json!({"type":"subscribe_projects","subId":"s"}),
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
