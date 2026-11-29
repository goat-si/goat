use goat2_contracts::OrchestratorMcpThreadSearchInput;
use serde_json::json;

#[test]
fn search_bounds_match_utf16_where_json_schema_can_represent_them() {
    let schema =
        serde_json::to_value(schemars::schema_for!(OrchestratorMcpThreadSearchInput)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let cases = [
        ("a".to_owned(), false, true), // Schema must admit a one-code-point emoji.
        ("😀".to_owned(), true, true),
        ("a".repeat(200), true, true),
        ("a".repeat(201), false, false),
        ("😀".repeat(100), true, true),
        ("😀".repeat(100) + "a", false, true), // 201 UTF-16 units, 101 code points.
        ("😀".repeat(101), false, true),
    ];
    for (query, serde_ok, schema_ok) in cases {
        let value = json!({"query": query});
        assert_eq!(
            serde_json::from_value::<OrchestratorMcpThreadSearchInput>(value.clone()).is_ok(),
            serde_ok,
            "{value}"
        );
        assert_eq!(validator.is_valid(&value), schema_ok, "{value}");
    }
}
