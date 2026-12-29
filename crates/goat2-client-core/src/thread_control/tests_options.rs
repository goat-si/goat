//! Wave 21-R R1: options accept labels, missing descriptor types and reasoning flags
//! (`ModelSwitchOptionsSanitizer.kt`, `ComposerProviderOptions.swift`).

use super::*;
use serde_json::{Value, json};

fn options(prior: &str, requested: Value, descriptors: Value) -> Value {
    let plan = model_switch_plan(
        "model-x",
        Some("target"),
        Some(prior),
        Some(&requested.to_string()),
        Some(&descriptors.to_string()),
    )
    .expect("plan");
    let selection: Value = serde_json::from_str(&plan.model_selection_json).expect("json");
    selection.get("options").cloned().unwrap_or(json!([]))
}

#[test]
fn options_accept_missing_descriptor_types_and_loose_choices() {
    let descriptors = json!([
        {"id":"thought_level","options":["low",{"value":"high"},{"label":"Deep"}]},
        {"id":"style","values":["plain","rich"]},
        {"id":"fastMode","currentValue":false},
        {"id":"persistenceMode"},
        {"id":"freeform"}
    ]);
    assert_eq!(
        options(
            "codex",
            json!([
                {"id":"reasoningEffort","value":"High"},
                {"id":"style","value":"Rich"},
                {"id":"fastMode","value":"true"},
                {"id":"persistenceMode","value":true},
                {"id":"freeform","value":"Anything"}
            ]),
            descriptors
        ),
        json!([
            {"id":"thought_level","value":"high"},
            {"id":"style","value":"rich"},
            {"id":"fastMode","value":true},
            {"id":"persistenceMode","value":true},
            {"id":"freeform","value":"Anything"}
        ])
    );
}

#[test]
fn options_read_descriptors_from_a_raw_catalog_model() {
    let descriptors = json!([{"id":"effort","options":["low","high"]}]);
    for model in [
        json!({"capabilities":{"optionDescriptors":descriptors,"supportsReasoning":false}}),
        json!({"optionDescriptors":descriptors}),
        json!({"options":descriptors}),
    ] {
        assert_eq!(
            options(
                "other",
                json!([{"id":"reasoningEffort","value":"High"}]),
                model
            ),
            json!([{"id":"effort","value":"high"}])
        );
    }
}
