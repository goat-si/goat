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
    let unnamed = serde_json::to_value(project_models(&catalog[..1], &Default::default())).unwrap();
    assert_eq!(unnamed[0]["subProvider"], "provider");
}
