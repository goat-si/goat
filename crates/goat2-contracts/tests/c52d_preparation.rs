use goat2_contracts::TurnItemBody;
use serde_json::json;

#[test]
fn preparation_item_enforces_rendered_bounds_and_required_null() {
    let value = json!({"type":"workspace_preparation", "error":"failed", "canRetry":true, "log":null, "reason":"future_reason"});
    let item: TurnItemBody = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(item).unwrap(), value);
    let schema = schemars::schema_for!(TurnItemBody);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(schema.is_valid(&value));
    for invalid in [
        json!({"type":"workspace_preparation", "error":"failed", "canRetry":true}),
        json!({"type":"workspace_preparation", "error":"x".repeat(2001), "canRetry":true, "log":null}),
        json!({"type":"workspace_preparation", "error":"failed", "canRetry":true, "log":"x".repeat(301)}),
        json!({"type":"workspace_preparation", "error":"failed", "canRetry":true, "log":vec!["x";41].join("\n")}),
        json!({"type":"workspace_preparation", "error":"failed", "canRetry":true, "log":vec!["x".repeat(300);21].join("\n")}),
    ] {
        assert!(serde_json::from_value::<TurnItemBody>(invalid).is_err());
    }
}
