use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn retry_is_closed_and_has_no_input_payload() {
    let input = json!({"type":"retry_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"});
    let frame: ClientFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), input);
    let mut bad = input;
    bad["text"] = json!("SECRET_SENTINEL");
    let error = serde_json::from_value::<ClientFrame>(bad.clone())
        .unwrap_err()
        .to_string();
    assert!(error.contains("invalid client frame") && !error.contains("SECRET_SENTINEL"));
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(!schema.is_valid(&bad));
}
