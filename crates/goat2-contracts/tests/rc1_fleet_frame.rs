use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::json;

#[test]
fn subscribe_fleet_is_closed_and_does_not_echo_rejected_values() {
    let good = json!({"type":"subscribe_fleet", "subId":"fleet"});
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&good));
    assert!(serde_json::from_value::<ClientFrame>(good).is_ok());
    let bad = json!({"type":"subscribe_fleet", "subId":"fleet", "sentinel_secret":"private"});
    assert!(!validator.is_valid(&bad));
    let error = serde_json::from_value::<ClientFrame>(bad)
        .unwrap_err()
        .to_string();
    assert_eq!(error, "invalid client frame");
}

#[test]
fn fleet_frame_carries_snapshot_and_requires_payload() {
    let value = json!({"type":"fleet","subId":"f","snapshot":{"machines":[]}});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    assert!(serde_json::from_value::<HostFrame>(json!({"type":"fleet","subId":"f"})).is_err());
}
