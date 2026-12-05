use goat2_contracts::{FleetSnapshot, codegen, limits::MAX_SAFE_WIRE_INTEGER};
use serde_json::json;

#[test]
fn relay_is_absent_only_bounded_and_roundtrips() {
    let old = json!({"machines":[]});
    let parsed: FleetSnapshot = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), old);
    let relay = json!({"bytesToday": 4, "capBytes": 30000000000_u64, "deviceWarningBytes": 5000000000_u64, "perMachineBytes": {"node-1": 4}});
    let snapshot = json!({"machines":[], "relay":relay});
    let parsed: FleetSnapshot = serde_json::from_value(snapshot.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), snapshot);
    let schema = codegen::schema_value::<FleetSnapshot>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for bad in [json!(null), json!({}), json!({"bytesToday": MAX_SAFE_WIRE_INTEGER + 1, "capBytes":0, "deviceWarningBytes":0, "perMachineBytes":{}}), json!({"bytesToday":0,"capBytes":0,"deviceWarningBytes":0,"perMachineBytes":{"/bad":0}})] {
        let value = json!({"machines":[], "relay":bad});
        assert!(!validator.is_valid(&value));
        assert!(serde_json::from_value::<FleetSnapshot>(value).is_err());
    }
}
