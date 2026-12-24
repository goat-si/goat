use super::*;

fn check(value: &Value, path: &str, problems: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            if object.contains_key("$ref") {
                for key in object.keys() {
                    if key != "$ref" && key != "description" {
                        problems.push(format!("{path}: `{key}` beside $ref"));
                    }
                }
            }
            if object.get("format").is_some_and(Value::is_string)
                && !(object.get("type") == Some(&json!("integer"))
                    && object.contains_key("minimum")
                    && object.contains_key("maximum"))
            {
                problems.push(format!("{path}: format without an integer type and bounds"));
            }
            for (key, item) in object {
                check(item, &format!("{path}/{key}"), problems);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                check(item, &format!("{path}/{i}"), problems);
            }
        }
        _ => {}
    }
}

#[test]
fn generated_request_schemas_fit_the_shape_listed_contract_schema_keeps_exact() {
    for (name, schema) in [
        (
            "ScreenRunRequest",
            goat2_contracts::codegen::schema_value::<goat2_contracts::ScreenRunRequest>(),
        ),
        (
            "CodeRunRequest",
            goat2_contracts::codegen::schema_value::<goat2_contracts::CodeRunRequest>(),
        ),
    ] {
        let mut problems = Vec::new();
        check(&schema, name, &mut problems);
        assert!(problems.is_empty(), "{problems:#?}");
    }
    let mut problems = Vec::new();
    check(
        &json!({"properties": {"a": {"$ref": "#/$defs/A", "maximum": 10}, "n": {"type": "integer", "format": "uint32"}}}),
        "probe",
        &mut problems,
    );
    assert_eq!(problems.len(), 2, "{problems:#?}");
}

#[test]
fn screen_run_guide_matches_a_host_that_refuses_every_invocation_token() {
    let guide = entry("screen.run").expect("screen.run")["guide"]
        .as_str()
        .expect("guide");
    assert!(!guide.contains("runtime-supplied"), "{guide}");
    assert!(guide.contains("Omit invocationToken"), "{guide}");
    assert!(
        guide.contains("screen_invocation_token_unvalidated"),
        "{guide}"
    );
}
