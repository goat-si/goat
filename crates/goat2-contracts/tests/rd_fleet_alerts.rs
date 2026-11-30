//! R-D host-raised fleet alerts (lane C 2026-11-30): FleetSnapshot.alerts, additive and absent-only.

use goat2_contracts::{FleetAlert, FleetSnapshot};
use serde_json::{Value, json};

fn alert(key: &str) -> Value {
    json!({"kind":"identity","tone":"destructive","machine":{"nodeId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","name":"Unknown machine"},"key":key,"label":"Unknown machine","detail":"Refused"})
}

fn machine() -> Value {
    json!({"status":{"machine":{"nodeId":"node-1","name":"Mac"},"state":"online"}})
}

/// Today's {machines} is byte-identical, and an older reader's view (machines only) still reads a new snapshot.
#[test]
fn todays_snapshot_is_unchanged_and_alerts_are_absent_when_empty() {
    let text = r#"{"machines":[{"status":{"machine":{"nodeId":"node-1","name":"Mac"},"state":"online"}}]}"#;
    let parsed: FleetSnapshot = serde_json::from_str(text).unwrap();
    assert!(parsed.alerts.is_empty());
    assert_eq!(serde_json::to_string(&parsed).unwrap(), text);
}

/// Sorted by key, keys unique, at most 256: refused on read (serde and schema) and on write.
#[test]
fn alerts_are_sorted_unique_and_bounded_on_read_and_write() {
    let schema = goat2_contracts::codegen::schema_value::<FleetSnapshot>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let unsorted =
        json!({"machines":[machine()],"alerts":[alert("b:identity"), alert("a:identity")]});
    assert!(serde_json::from_value::<FleetSnapshot>(unsorted).is_err());
    let list = |n: usize| {
        (0..n)
            .map(|i| alert(&format!("k{i:04}:identity")))
            .collect::<Vec<_>>()
    };
    let ok = json!({"machines":[machine()],"alerts":list(256)});
    assert!(validator.is_valid(&ok));
    let parsed: FleetSnapshot = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), ok);
    let over = json!({"machines":[machine()],"alerts":list(257)});
    assert!(!validator.is_valid(&over));
    assert!(serde_json::from_value::<FleetSnapshot>(over).is_err());
    // a host cannot write what every reader would refuse
    let one: FleetAlert = serde_json::from_value(alert("a:identity")).unwrap();
    let mut bad = parsed.clone();
    bad.alerts = vec![one.clone(), one];
    assert!(serde_json::to_string(&bad).is_err());
}
