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
    for bad in [
        json!(null),
        json!({}),
        json!({"bytesToday": MAX_SAFE_WIRE_INTEGER + 1, "capBytes":0, "deviceWarningBytes":0, "perMachineBytes":{}}),
        json!({"bytesToday":0,"capBytes":0,"deviceWarningBytes":0,"perMachineBytes":{"/bad":0}}),
    ] {
        let value = json!({"machines":[], "relay":bad});
        assert!(!validator.is_valid(&value));
        assert!(serde_json::from_value::<FleetSnapshot>(value).is_err());
    }
    let mut max = snapshot.clone();
    max["relay"]["bytesToday"] = json!(MAX_SAFE_WIRE_INTEGER);
    max["relay"]["perMachineBytes"] = json!(
        (0..1000)
            .map(|i| (format!("d{i}"), MAX_SAFE_WIRE_INTEGER))
            .collect::<std::collections::BTreeMap<_, _>>()
    );
    assert!(validator.is_valid(&max));
    let mut parsed: FleetSnapshot = serde_json::from_value(max.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), max);
    parsed
        .relay
        .as_mut()
        .unwrap()
        .per_machine_bytes
        .insert("extra".into(), 0);
    assert!(serde_json::to_value(parsed).is_err());
    max["relay"]["perMachineBytes"]["extra"] = json!(0);
    assert!(!validator.is_valid(&max));
    assert!(serde_json::from_value::<FleetSnapshot>(max).is_err());
}
