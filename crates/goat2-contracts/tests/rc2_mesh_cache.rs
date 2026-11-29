use goat2_contracts::{MeshCache, codegen};
use serde_json::{Value, json};

#[test]
fn mesh_cache_retains_unknown_fields_and_is_disk_only() {
    let value = json!({"machines":[{"machine":{"nodeId":"n1","name":"Mac"},"lastSeenAt":"2026-11-29T00:00:00Z","futureEntry":42}],"futureRoot":{"value":1}});
    let parsed: MeshCache = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    let schema = codegen::schema_value::<MeshCache>();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&value));
    let frame_schema = codegen::schema_value::<goat2_contracts::HostFrame>();
    assert!(!frame_schema.to_string().contains("MeshCache"));
    let mut invalid: Value = value;
    invalid["machines"][0]["lastSeenAt"] = json!("tomorrow");
    assert!(serde_json::from_value::<MeshCache>(invalid).is_err());
}
