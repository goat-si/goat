use goat2_contracts::TurnItemBody;
use serde_json::json;

#[test]
fn future_item_body_round_trips_and_known_invalid_is_refused() {
    let value = json!({"type":"future_item", "future": {"nested":[1, null, "x"]}});
    let body: TurnItemBody = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(body).unwrap(), value);
    assert!(serde_json::from_value::<TurnItemBody>(json!({"type":"reasoning"})).is_err());
    let schema = schemars::schema_for!(TurnItemBody);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(schema.is_valid(&value));
    assert!(!schema.is_valid(&json!({"type":"reasoning"})));
}
