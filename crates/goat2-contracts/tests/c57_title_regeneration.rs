use goat2_contracts::{ClientFrame, ThreadChanged};
use serde_json::json;

#[test]
fn regeneration_event_fields_round_trip_and_reject_null() {
    let value = json!({"titleRegeneration":{"requestId":"r","startedAt":"2026-11-30T00:00:00Z"},"lastTitleRegeneration":{"requestId":"r","outcome":"future","completedAt":"2026-11-30T00:01:00Z"}});
    let parsed: ThreadChanged = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    for field in ["titleRegeneration", "lastTitleRegeneration"] {
        let mut invalid = json!({});
        invalid[field] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<ThreadChanged>(invalid).is_err(),
            "{field}"
        );
    }
}

#[test]
fn regeneration_command_schema_and_serde_reject_extras_and_bound_ids() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let frame =
        json!({"type":"regenerate_thread_title","reqId":"r","clientRequestId":"c","threadId":"t"});
    assert!(validator.is_valid(&frame));
    for field in ["reqId", "clientRequestId"] {
        for (id, valid) in [
            ("".to_owned(), false),
            ("x".repeat(256), true),
            ("x".repeat(257), false),
            ("😀".repeat(128), true),
            ("😀".repeat(129), false),
        ] {
            let mut value = frame.clone();
            value[field] = json!(id);
            let parsed = serde_json::from_value::<ClientFrame>(value.clone());
            assert_eq!(parsed.is_ok(), valid, "{field}");
            if !valid {
                assert_eq!(parsed.unwrap_err().to_string(), "invalid client frame");
            }
            if id.is_ascii() {
                assert_eq!(validator.is_valid(&value), valid, "schema {field}");
            }
        }
    }
    let mut extra = frame;
    extra["SECRET_SENTINEL"] = json!("SECRET_SENTINEL");
    assert!(!validator.is_valid(&extra));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(extra)
            .unwrap_err()
            .to_string(),
        "invalid client frame"
    );
}
