//! The pure inventory rules of probe.ts (`readModels`, `providerNames`, `fingerprint`,
//! `activating`, `projectModels`).

use serde_json::{Value, json};

use super::{activating, fingerprint, project_models, provider_names, read_models};
use crate::v2::sdk_call::CallError;

fn model(id: &str, changes: Value) -> Value {
    let mut model = json!({
        "id": id, "providerID": "provider", "name": id, "variants": [{"id": "low"}, {"id": "high"}],
        "family": "family", "time": {"released": 1}, "cost": [{"input": 1, "output": 2}], "status": "active",
    });
    for (key, value) in changes.as_object().unwrap() {
        model[key] = value.clone();
    }
    model
}

#[test]
fn any_invalid_entry_invalidates_the_catalog() {
    assert_eq!(
        read_models(&json!({"data": [model("m", json!({}))]}))
            .unwrap()
            .len(),
        1
    );
    for bad in [
        json!({"data": "bad"}),
        json!([]),
        json!({"data": [model("m", json!({"variants": null}))]}),
        json!({"data": [model("m", json!({"variants": [{"id": " "}]}))]}),
        json!({"data": [model("m", json!({"name": " "}))]}),
        json!({"data": [model("m", json!({"time": {}}))]}),
        json!({"data": [model("m", json!({"cost": [{"input": 1}]}))]}),
        json!({"data": [model("m", json!({"status": "retired"}))]}),
        json!({"data": [model("m", json!({"family": null}))]}),
        json!({"data": [model("m", json!({})), 5]}),
    ] {
        assert!(read_models(&bad).is_none(), "{bad}");
    }
    let priced = read_models(&json!({"data": [model("m", json!({"cost": [{"input": 3, "output": 1.5, "tier": "big"}, {"input": 1, "output": 2}], "status": "deprecated"}))]})).unwrap();
    assert_eq!(priced[0].price.as_deref(), Some("1/2"));
    assert!(priced[0].deprecated);
}

#[test]
fn provider_names_need_ids_and_names() {
    let names = provider_names(
        &json!({"data": [{"id": "p", "name": "P", "settings": {"apiKey": "secret"}}]}),
    )
    .unwrap();
    assert_eq!(names.get("p").map(String::as_str), Some("P"));
    assert!(provider_names(&json!({"data": "bad"})).is_none());
    assert!(provider_names(&json!({"data": [{"id": "p"}]})).is_none());
}

#[test]
fn fingerprints_ignore_order_and_need_models() {
    let names = provider_names(&json!({"data": []})).unwrap();
    let a = read_models(&json!({"data": [model("a", json!({})), model("b", json!({"variants": [{"id": "x"}, {"id": "y"}]}))]})).unwrap();
    let b = read_models(&json!({"data": [model("b", json!({"variants": [{"id": "y"}, {"id": "x"}]})), model("a", json!({}))]})).unwrap();
    assert_eq!(fingerprint(&a, &names), fingerprint(&b, &names));
    assert!(fingerprint(&a, &names).is_some());
    assert_eq!(fingerprint(&[], &names), None);
}

#[test]
fn only_a_declared_plugin_service_error_is_activation() {
    assert!(activating(&CallError::Declared(
        json!({"_tag": "ServiceUnavailableError", "service": "plugin"})
    )));
    assert!(activating(&CallError::Declared(
        json!({"name": "ServiceUnavailableError", "service": "plugin"})
    )));
    assert!(!activating(&CallError::Declared(
        json!({"_tag": "ServiceUnavailableError", "service": "db"})
    )));
    assert!(!activating(&CallError::Failed));
}

#[test]
fn projection_sorts_by_name_labels_providers_and_marks_legacy() {
    let catalog = read_models(&json!({"data": [
        model("model-1", json!({})),
        model("model-2", json!({"name": "Alpha", "time": {"released": 2}})),
        model("other", json!({"providerID": "opencode", "name": "beta", "family": "x"})),
        model("old", json!({"name": "Zed", "status": "deprecated", "family": "y"})),
        model("llama-3-8b", json!({"name": "L8", "family": "llama", "cost": [{"input": 9, "output": 9}]})),
        model("llama-3.1-8b", json!({"name": "L8 new", "family": "llama", "time": {"released": 5}, "cost": [{"input": 8, "output": 8}]})),
    ]})).unwrap();
    let names = provider_names(&json!({"data": [{"id": "provider", "name": " Provider Name "}, {"id": "opencode", "name": "OpenCode"}]})).unwrap();
    let projected = serde_json::to_value(project_models(&catalog, &names)).unwrap();
    let rows: Vec<(String, Value, Value)> = projected
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["slug"].as_str().unwrap().to_owned(),
                m["subProvider"].clone(),
                m["isLegacy"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "provider/model-2".into(),
                json!("Provider Name"),
                Value::Null
            ),
            ("opencode/other".into(), Value::Null, Value::Null),
            (
                "provider/llama-3-8b".into(),
                json!("Provider Name"),
                json!(true)
            ),
            (
                "provider/llama-3.1-8b".into(),
                json!("Provider Name"),
                Value::Null
            ),
            (
                "provider/model-1".into(),
                json!("Provider Name"),
                json!(true)
            ),
            ("provider/old".into(), json!("Provider Name"), json!(true)),
        ]
    );
    assert_eq!(
        projected[0]["capabilities"]["optionDescriptors"][0]["currentValue"],
        "goat:default"
    );
    assert_eq!(
        projected[0]["capabilities"]["optionDescriptors"][0]["role"],
        "reasoning"
    );
    let unnamed = serde_json::to_value(project_models(&catalog[..1], &Default::default())).unwrap();
    assert_eq!(unnamed[0]["subProvider"], "provider");
}

#[test]
fn catalog_preserves_live_capabilities_and_ignores_invalid_optional_bounds() {
    use goat2_contracts::{
        ModelInputModalities, ProviderOptionDescriptor, ProviderOptionRole,
        limits::MAX_SAFE_WIRE_INTEGER,
    };

    let catalog = read_models(&json!({"data": [
        model("gpt-6.3-astra", json!({
            "providerID": "openai",
            "name": "GPT-6.3 Astra",
            "variants": [{"id": "low"}, {"id": "medium"}, {"id": "high"}, {"id": "xhigh"}],
            "limit": {"context": 400_000, "output": 128_000},
            "capabilities": {
                "reasoning": true,
                "input": ["text", "image", "pdf"]
            }
        })),
        model("claude-opus-5-6", json!({
            "providerID": "anthropic",
            "name": "Claude Opus 5.6",
            "variants": [{"id": "low"}, {"id": "high"}],
            "limit": {"context": 1_000_000, "output": 128_000},
            "capabilities": {
                "input": {"text": true, "image": true, "audio": false, "video": false, "pdf": true}
            }
        })),
        model("grok-4.7", json!({
            "providerID": "xai",
            "name": "Grok 4.7",
            "variants": [],
            "limit": {"context": 256_000, "output": 64_000},
            "capabilities": {
                "reasoning": true,
                "input": ["text", "image"]
            }
        })),
        model("gemini-4-neon", json!({
            "providerID": "google",
            "name": "Gemini 4 Neon",
            "variants": [{"id": "low"}, {"id": "high"}],
            "limit": {"context": 1_048_576, "output": 65_536},
            "capabilities": {
                "input": ["text", "image", "audio", "video", "pdf"]
            }
        })),
        model("non-reasoning", json!({
            "providerID": "openai",
            "name": "Non Reasoning",
            "variants": [],
            "limit": {"context": 128_000, "output": 16_384},
            "capabilities": {
                "reasoning": false,
                "input": {"text": true, "image": false, "audio": false, "video": false, "pdf": false}
            }
        })),
        model("edge-bad-optional", json!({
            "providerID": "openai",
            "name": "Edge Bad Optional",
            "variants": [],
            "limit": {"context": 0, "output": MAX_SAFE_WIRE_INTEGER + 1},
            "capabilities": {"reasoning": "not-bool", "input": 42}
        })),
        model("edge-boundary", json!({
            "providerID": "openai",
            "name": "Edge Boundary",
            "variants": [],
            "limit": {"context": MAX_SAFE_WIRE_INTEGER, "output": 64_000.0}
        })),
    ]}))
    .expect("optional limit/capabilities edge cases must not invalidate the catalog");

    let projected = project_models(&catalog, &Default::default());
    let by_slug = |slug: &str| {
        projected
            .iter()
            .find(|m| m.slug == slug)
            .unwrap_or_else(|| panic!("missing {slug}"))
    };

    let astra = by_slug("openai/gpt-6.3-astra")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(astra.context_window_tokens, Some(400_000));
    assert_eq!(astra.max_output_tokens, Some(128_000));
    assert_eq!(astra.supports_reasoning, Some(true));
    assert_eq!(
        astra.input_modalities,
        Some(ModelInputModalities {
            image: Some(true),
            audio: None,
            pdf: Some(true),
            video: None,
        })
    );
    assert!(matches!(
        astra.option_descriptors.as_deref(),
        Some([ProviderOptionDescriptor::Select {
            id,
            role: Some(ProviderOptionRole::Reasoning),
            ..
        }]) if id == "variant"
    ));

    let opus = by_slug("anthropic/claude-opus-5-6")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(opus.context_window_tokens, Some(1_000_000));
    assert_eq!(opus.max_output_tokens, Some(128_000));
    assert_eq!(opus.supports_reasoning, Some(true));

    let grok = by_slug("xai/grok-4.7").capabilities.as_ref().unwrap();
    assert_eq!(grok.context_window_tokens, Some(256_000));
    assert_eq!(grok.max_output_tokens, Some(64_000));
    assert_eq!(grok.supports_reasoning, Some(true));
    assert!(grok.option_descriptors.is_none());

    let gemini = by_slug("google/gemini-4-neon")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(
        gemini.input_modalities,
        Some(ModelInputModalities {
            image: Some(true),
            audio: Some(true),
            pdf: Some(true),
            video: Some(true),
        })
    );

    let non_reasoning = by_slug("openai/non-reasoning")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(non_reasoning.supports_reasoning, Some(false));
    assert_eq!(non_reasoning.input_modalities, None);

    assert_eq!(by_slug("openai/edge-bad-optional").capabilities, None);

    let boundary = by_slug("openai/edge-boundary")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(boundary.context_window_tokens, Some(MAX_SAFE_WIRE_INTEGER));
    assert_eq!(boundary.max_output_tokens, Some(64_000));

    // Must serialize cleanly through contract safe_u64_opt bounds.
    let encoded = serde_json::to_value(&projected).unwrap();
    let decoded: Vec<goat2_contracts::ServerProviderModel> =
        serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.len(), projected.len());
}
