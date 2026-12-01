use goat2_contracts::{ClientFrame, CustomModelEntry, CustomModelList};
use serde_json::json;

#[test]
fn duplicate_slugs_with_distinct_entries_are_serde_only() {
    let value = json!({"type":"set_provider_instance", "reqId":"r", "clientRequestId":"c", "instanceId":"codex", "driver":"codex", "enabled":true, "customModels":[{"slug":"same"},{"slug":"same","name":"different"}]});
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&value));
    let error = serde_json::from_value::<ClientFrame>(value)
        .unwrap_err()
        .to_string();
    assert_eq!(error, "duplicate custom model slug");
    let entry = |name| CustomModelEntry {
        slug: "same".into(),
        name,
        capabilities: None,
    };
    let values = CustomModelList(vec![entry(None), entry(Some("different".into()))]);
    assert_eq!(
        serde_json::to_string(&values).unwrap_err().to_string(),
        "duplicate custom model slug"
    );
}

#[test]
fn slug_limit_is_checked_after_trimming_by_serde() {
    let value = json!({"type":"set_provider_instance", "reqId":"r", "clientRequestId":"c", "instanceId":"codex", "driver":"codex", "enabled":true, "customModels":[{"slug":format!(" {} ", "a".repeat(256))}]});
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    assert!(!jsonschema::validator_for(&schema).unwrap().is_valid(&value));
    let frame: ClientFrame = serde_json::from_value(value).unwrap();
    assert_eq!(
        serde_json::to_value(frame).unwrap()["customModels"][0]["slug"],
        "a".repeat(256)
    );
}

#[test]
fn utf16_and_byte_limits_are_serde_residuals() {
    use goat2_contracts::ModelPreferences;
    let schema = goat2_contracts::codegen::schema_value::<ModelPreferences>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let frame = |model: String| json!({"favorites":[{"provider":"codex","model":model}], "providerModelPreferences":{}});
    assert!(serde_json::from_value::<ModelPreferences>(frame("😀".repeat(128))).is_ok());
    let too_long = frame("😀".repeat(129));
    assert!(validator.is_valid(&too_long));
    assert!(serde_json::from_value::<ModelPreferences>(too_long).is_err());
    let mut providers = serde_json::Map::new();
    for n in 0..9 {
        providers.insert(
            format!("p{n}"),
            json!({"hiddenModels":vec!["😀".repeat(128); 250],"modelOrder":[]}),
        );
    }
    let too_large = json!({"favorites":[],"providerModelPreferences":providers});
    assert!(validator.is_valid(&too_large));
    assert!(serde_json::from_value::<ModelPreferences>(too_large).is_err());
}
