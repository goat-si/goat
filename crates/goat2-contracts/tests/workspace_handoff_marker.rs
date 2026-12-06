use goat2_contracts::ThreadChanged;
use serde_json::{Value, json};

#[test]
fn handoff_marker_is_optional_and_bound_on_wire() {
    let schema = goat2_contracts::codegen::schema_value::<ThreadChanged>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let old = json!({});
    let old_event: ThreadChanged = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(old_event).unwrap(), old);
    let marker = "a1".repeat(32);
    let valid = json!({"workspace":null,"workspaceHandoffId":marker});
    assert!(validator.is_valid(&valid));
    let event: ThreadChanged = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(serde_json::to_value(event).unwrap(), valid);
    let invalid_out = ThreadChanged {
        workspace_handoff_id: Some("not-a-digest".to_owned()),
        ..Default::default()
    };
    assert!(serde_json::to_value(invalid_out).is_err());
    for invalid in [
        Value::Null,
        json!("a".repeat(63)),
        json!("a".repeat(65)),
        json!("A".repeat(64)),
        json!("g".repeat(64)),
        json!(17),
    ] {
        let event = json!({"workspaceHandoffId":invalid});
        assert!(!validator.is_valid(&event), "{event}");
        assert!(serde_json::from_value::<ThreadChanged>(event).is_err());
    }
}
