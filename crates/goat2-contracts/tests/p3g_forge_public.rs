use goat2_contracts::{ForgeAuthStatus, ForgeDiscoveryStatus, PullRequestCheckStatus};

#[test]
fn future_statuses_survive_json_roundtrip() {
    fn check<T: serde::de::DeserializeOwned + serde::Serialize>(raw: &str) {
        let value = serde_json::Value::String(raw.into());
        let parsed: T = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    }
    check::<PullRequestCheckStatus>("future-check");
    check::<ForgeAuthStatus>("future-auth");
    check::<ForgeDiscoveryStatus>("future-discovery");
}

#[test]
fn optional_fields_reject_null_and_required_nullable_fields_cannot_be_omitted() {
    use goat2_contracts::{PullRequestCheck, codegen};
    let mut value =
        serde_json::json!({"name":"CI", "status":"success", "description":null, "url":null});
    let validator =
        jsonschema::validator_for(&codegen::schema_value::<PullRequestCheck>()).unwrap();
    assert!(validator.is_valid(&value));
    assert!(serde_json::from_value::<PullRequestCheck>(value.clone()).is_ok());
    value["required"] = serde_json::Value::Null;
    assert!(!validator.is_valid(&value));
    assert!(serde_json::from_value::<PullRequestCheck>(value.clone()).is_err());
    value.as_object_mut().unwrap().remove("required");
    value.as_object_mut().unwrap().remove("description");
    assert!(!validator.is_valid(&value));
    assert!(serde_json::from_value::<PullRequestCheck>(value).is_err());
}
