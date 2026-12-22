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
fn options_match_human_labels() {
    let descriptors = json!([
        {"type":"select","id":"reasoningEffort","role":"reasoning","options":[
            {"id":"lvl-1","label":"Light"},{"id":"xhigh","label":"Extra High"}]},
        {"type":"select","id":"serviceTier","options":[
            {"id":"default","label":"Standard"},{"id":"priority","label":"Fast"}]},
        {"type":"select","id":"verbosity","options":[{"id":"v2","label":"Very chatty"}]}
    ]);
    assert_eq!(
        options(
            "target",
            json!([
                {"id":"reasoningEffort","value":"light"},
                {"id":"serviceTier","value":"Fast"},
                {"id":"verbosity","value":"very chatty"}
            ]),
            descriptors.clone()
        ),
        json!([
            {"id":"reasoningEffort","value":"lvl-1"},
            {"id":"serviceTier","value":"priority"},
            {"id":"verbosity","value":"v2"}
        ])
    );
    // An id match wins over another choice's label.
    assert_eq!(
        options(
            "target",
            json!([{"id":"x","value":"high"}]),
            json!([{"type":"select","id":"x","options":[
                {"id":"other","label":"High"},{"id":"high","label":"Top"}]}])
        ),
        json!([{"id":"x","value":"high"}])
    );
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
fn options_read_speed_labels_for_a_boolean_fast_mode() {
    let descriptors = json!([{"type":"boolean","id":"fastMode"}]);
    for (value, expected) in [("Fast", true), ("Ultrafast", true), ("Standard", false)] {
        assert_eq!(
            options(
                "target",
                json!([{"id":"fastMode","value":value}]),
                descriptors.clone()
            ),
            json!([{"id":"fastMode","value":expected}])
        );
    }
    assert_eq!(
        options(
            "target",
            json!([{"id":"fastMode","value":"nope"}]),
            descriptors
        ),
        json!([])
    );
}

#[test]
fn options_follow_reasoning_flags_when_no_descriptors_are_declared() {
    let requested = json!([
        {"id":"effort","value":"Extra High"},
        {"id":"fastMode","value":true}
    ]);
    for model in [
        json!({"capabilities":{"supportsReasoning":true}}),
        json!({"supportsReasoningEffort":true}),
        json!({"supportsReasoningEffort":true,"optionDescriptors":[]}),
    ] {
        assert_eq!(
            options("other", requested.clone(), model.clone()),
            json!([{"id":"reasoningEffort","value":"xhigh"}]),
            "cross-provider {model}"
        );
        assert_eq!(
            options("target", requested.clone(), model.clone()),
            json!([
                {"id":"reasoningEffort","value":"xhigh"},
                {"id":"fastMode","value":true}
            ]),
            "same provider {model}"
        );
    }
    let without = json!({"capabilities":{"supportsReasoning":false}});
    assert_eq!(
        options("other", requested.clone(), without.clone()),
        json!([])
    );
    assert_eq!(
        options("target", requested, without),
        json!([{"id":"fastMode","value":true}])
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

#[test]
fn options_map_persistent_effort_by_what_the_model_offers() {
    let requested = json!([{"id":"effort","value":"Persistent"}]);
    assert_eq!(
        options(
            "target",
            requested.clone(),
            json!([
                {"id":"effort","options":["low","high"]},
                {"type":"boolean","id":"persistenceMode"}
            ])
        ),
        json!([{"id":"persistenceMode","value":true}])
    );
    assert_eq!(
        options(
            "target",
            requested.clone(),
            json!([{"id":"reasoningEffort","options":["low","persistent"]}])
        ),
        json!([{"id":"reasoningEffort","value":"persistent"}])
    );
    assert_eq!(
        options("target", requested, json!({"supportsReasoningEffort":true})),
        json!([{"id":"persistenceMode","value":true}])
    );
}

#[test]
fn options_fall_back_from_low_to_minimal_only_when_low_is_missing() {
    for (choices, expected) in [
        (json!(["minimal", "high"]), "minimal"),
        (json!(["minimal", "low", "high"]), "low"),
    ] {
        assert_eq!(
            options(
                "target",
                json!([{"id":"effort","value":"Low"}]),
                json!([{"id":"effort","options":choices}])
            ),
            json!([{"id":"effort","value":expected}])
        );
    }
}
