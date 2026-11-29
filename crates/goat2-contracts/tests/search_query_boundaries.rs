use goat2_contracts::{
    OrchestratorMcpThreadSearchInput, ProjectSearchContentsInput, ProjectSearchEntriesInput,
};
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

#[test]
fn project_search_query_schema_and_serde_boundary_differences() {
    let entries_schema =
        serde_json::to_value(schemars::schema_for!(ProjectSearchEntriesInput)).unwrap();
    let entries_validator = jsonschema::validator_for(&entries_schema).unwrap();
    let query = "a".repeat(256);
    let padded = json!({"cwd":"/repo", "query":format!(" {query} "), "limit":1});
    let parsed: ProjectSearchEntriesInput = serde_json::from_value(padded.clone()).unwrap();
    assert_eq!(parsed.query, query);
    assert!(!entries_validator.is_valid(&padded));
    let at_limit = json!({"cwd":"/repo", "query":query, "limit":1});
    assert!(serde_json::from_value::<ProjectSearchEntriesInput>(at_limit.clone()).is_ok());
    assert!(entries_validator.is_valid(&at_limit));

    let contents_schema =
        serde_json::to_value(schemars::schema_for!(ProjectSearchContentsInput)).unwrap();
    let contents_validator = jsonschema::validator_for(&contents_schema).unwrap();
    for (query, serde_ok) in [("😀".repeat(128), true), ("😀".repeat(129), false)] {
        let value = json!({"cwd":"/repo", "query":query, "limit":1, "caseSensitive":false, "wholeWord":false, "useRegex":false});
        assert_eq!(
            serde_json::from_value::<ProjectSearchContentsInput>(value.clone()).is_ok(),
            serde_ok
        );
        assert!(contents_validator.is_valid(&value));
    }
}
