use goat2_contracts::{ClientFrame, codegen};
use serde_json::{Value, json};

#[test]
fn send_input_owner_is_optional_closed_and_preserves_decimal_counters() {
    let validator = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    let mut wire = json!({
        "type":"send_input", "reqId":"r1", "clientRequestId":"c1",
        "threadId":"t1", "mode":"followup", "text":"hello",
        "machine":{"nodeId":"hub","name":"Hub"}
    });
    let round_trip = |value: &Value| {
        assert!(validator.is_valid(value));
        let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), *value);
    };
    round_trip(&wire);
    wire["expectedPoolOwner"] = json!({
        "clusterId":"0531f674-e63c-46ca-97ec-c80bbde81c3a",
        "generation":"18446744073709551615","rosterRevision":"9007199254740993","nodeId":"hub"
    });
    round_trip(&wire);
    for (key, value) in [
        ("generation", json!(1)),
        ("nodeId", json!("bad id")),
        ("rosterRevision", json!("01")),
        ("clusterId", json!("")),
        ("extra", json!(true)),
    ] {
        let mut invalid = wire.clone();
        invalid["expectedPoolOwner"][key] = value;
        assert!(
            serde_json::from_value::<ClientFrame>(invalid.clone()).is_err(),
            "{key}"
        );
        assert!(!validator.is_valid(&invalid), "{key}");
    }
    wire["expectedPoolOwner"] = Value::Null;
    assert!(serde_json::from_value::<ClientFrame>(wire.clone()).is_err());
    assert!(!validator.is_valid(&wire));
}
