use goat2_contracts::EngineConfig;
use serde_json::json;

#[test]
fn persisted_interaction_mode_is_optional_open_and_non_null() {
    let base = json!({"providerInstanceId":"p", "modelSelection":{"instanceId":"p","model":"m"}, "runtimeMode":"auto", "cwd":"/"});
    let old: EngineConfig = serde_json::from_value(base.clone()).unwrap();
    assert!(
        serde_json::to_value(old)
            .unwrap()
            .get("interactionMode")
            .is_none()
    );
    let mut future = base.clone();
    future["interactionMode"] = json!("future-mode");
    let decoded: EngineConfig = serde_json::from_value(future.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), future);
    let mut null = base;
    null["interactionMode"] = json!(null);
    assert!(serde_json::from_value::<EngineConfig>(null).is_err());
}

#[test]
fn client_mode_is_optional_and_closed() {
    let schema = schemars::schema_for!(goat2_contracts::ClientFrame);
    let schema_json = serde_json::to_value(schema).unwrap();
    let validator = jsonschema::validator_for(&schema_json).unwrap();
    for mut value in [
        json!({"type":"start_thread","reqId":"r","clientRequestId":"c","kind":"user"}),
        json!({"type":"change_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
    ] {
        assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(value.clone()).is_ok());
        for mode in [json!("default"), json!("plan")] {
            value["interactionMode"] = mode;
            assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(value.clone()).is_ok());
        }
        for mode in [json!(null), json!("future-mode")] {
            value["interactionMode"] = mode;
            assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(value.clone()).is_err());
            assert!(!validator.is_valid(&value));
        }
    }
}
