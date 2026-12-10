use goat2_contracts::*;
use serde_json::{Value, json};

#[test]
fn provider_login_state_and_model_capabilities_roundtrip_and_stay_frozen_compatible() {
    let mut entry: Value =
        serde_json::from_str(include_str!("fixtures/server_provider_entry/codex.json")).unwrap();
    entry["probe"]["auth"]["loginState"] = json!("api_key");
    entry["probe"]["auth"]["source"] = json!("byok_api_key");
    entry["probe"]["auth"]["planTier"] = json!("Pro");
    entry["probe"]["auth"]["planRequired"] = json!(false);
    entry["probe"]["auth"]["expired"] = json!(false);
    entry["probe"]["catalogFreshness"] = json!("cached");
    entry["probe"]["catalogFetchedAt"] = json!("2026-12-11T00:00:00Z");
    entry["probe"]["models"] = json!([
        {
            "slug": "gpt-6.2-astra",
            "name": "GPT-6.2 Astra",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "contextWindowTokens": 1050000,
                "maxOutputTokens": 128000,
                "inputModalities": { "image": true, "audio": true, "pdf": false, "video": false },
                "outputModalities": { "text": true, "imageGen": true },
                "supportsReasoning": true,
                "supportsAdaptiveThinking": true,
                "supportsFastMode": true,
                "supportsWebSearch": true,
                "supportsMultiAgent": true,
                "retirementAt": "2027-06-01T00:00:00Z",
                "upgradeTargetSlug": "gpt-6.3-astra"
            }
        }
    ]);
    entry["capabilityManifest"] = json!({
        "loginState": "api_key",
        "authSource": "byok_api_key",
        "planTier": "Pro",
        "planRequired": false,
        "catalogFreshness": "cached",
        "supportsPlanMode": true,
        "supportsNativeCodeMode": true,
        "supportsMcpTools": true,
        "supportsSubagents": true,
        "supportsModelSwitchInSession": true,
        "supportsRuntimeModeSwitchInSession": true,
        "supportsNativeResume": true,
        "supportsActiveSteering": true,
        "supportsFork": false,
        "supportsImageInput": true,
        "supportsAudioInput": true,
        "supportsVideoInput": false,
        "supportsPdfInput": false,
        "supportsImageGeneration": true,
        "supportsVideoGeneration": false,
        "supportsWebSearch": true,
        "maxContextWindowTokens": 1050000,
        "supportedRuntimeModes": ["approval-required", "auto-accept-edits", "auto", "full-access"]
    });

    let parsed: ServerProviderEntry = serde_json::from_value(entry.clone()).unwrap();
    let encoded = serde_json::to_value(&parsed).unwrap();
    assert_eq!(encoded["probe"]["auth"]["loginState"], "api_key");
    assert_eq!(encoded["probe"]["catalogFreshness"], "cached");
    assert_eq!(
        encoded["probe"]["models"][0]["capabilities"]["contextWindowTokens"],
        1_050_000
    );
    assert_eq!(
        encoded["capabilityManifest"]["supportsPlanMode"],
        json!(true)
    );

    // Must remain accepted by the frozen baseline schemas.
    for (schema, value) in [
        (
            include_str!("fixtures/baseline_provider_schemas/ProviderProbeResult.schema.json"),
            &encoded["probe"],
        ),
        (
            include_str!("fixtures/baseline_provider_schemas/ServerProviderEntry.schema.json"),
            &encoded,
        ),
    ] {
        let schema: Value = serde_json::from_str(schema).unwrap();
        assert!(
            jsonschema::validator_for(&schema).unwrap().is_valid(value),
            "frozen schema rejected additive payload: {value}"
        );
    }
}

#[test]
fn safe_u64_rejects_unsafe_context_window_tokens() {
    let bad = json!({
        "contextWindowTokens": 9_007_199_254_740_992_u64
    });
    assert!(serde_json::from_value::<ModelCapabilities>(bad).is_err());
}
