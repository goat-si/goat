use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn delete_frame_is_closed_and_does_not_echo_bad_input() {
    let input = json!({"type":"delete_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"});
    let parsed: ClientFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), input);
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&input));
    let mut bad = input;
    bad["extra"] = json!("SECRET_SENTINEL");
    let err = serde_json::from_value::<ClientFrame>(bad.clone())
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid client frame");
    assert!(!validator.is_valid(&bad));
}
