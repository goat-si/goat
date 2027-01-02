//! Wave 21-R R1: options accept labels, missing descriptor types and reasoning flags
//! (`ModelSwitchOptionsSanitizer.kt`, `ComposerProviderOptions.swift`).
// discipline-allow: test-bloat-ratio covers model_descriptors.rs capability projection, which has another file stem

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

#[test]
fn capability_summary_projects_tokens_modalities_lifecycle_and_exact_efforts() {
    assert_eq!(format_context_window_tokens(None), None);
    assert_eq!(format_context_window_tokens(Some(0)), None);
    assert_eq!(format_context_window_tokens(Some(512)), Some("512".into()));
    assert_eq!(
        format_context_window_tokens(Some(65_536)),
        Some("64K".into())
    );
    assert_eq!(
        format_context_window_tokens(Some(200_000)),
        Some("200K".into())
    );
    assert_eq!(
        format_context_window_tokens(Some(524_288)),
        Some("512K".into())
    );
    assert_eq!(
        format_context_window_tokens(Some(1_048_576)),
        Some("1M".into())
    );
    assert_eq!(
        format_context_window_tokens(Some(1_500_000)),
        Some("1.5M".into())
    );

    let full_model = json!({
        "slug": "model-v1",
        "name": "Model v1",
        "capabilities": {
            "contextWindowTokens": 1_048_576,
            "maxOutputTokens": 65_536,
            "inputModalities": { "image": true, "pdf": true, "audio": false, "video": false },
            "videoInput": { "maxBytes": 1024 },
            "audioInput": { "maxBytes": 1024 },
            "supportsWebSearch": true,
            "supportsMultiAgent": true,
            "retirementAt": "2027-06-01T00:00:00Z",
            "upgradeTargetSlug": "model-v2",
            "optionDescriptors": [
                {
                    "id": "reasoningEffort",
                    "type": "select",
                    "role": "reasoning",
                    "options": [
                        { "id": "low", "label": "Low" },
                        { "id": "medium", "label": "Medium", "isDefault": true },
                        { "id": "high", "label": "High" },
                        { "id": "ultrathink", "label": "Ultrathink" },
                        { "id": "persistent", "label": "Persistent" }
                    ],
                    "promptInjectedValues": ["ultrathink"]
                },
                {
                    "id": "serviceTier",
                    "type": "select",
                    "options": [
                        { "id": "default", "label": "Standard", "isDefault": true },
                        { "id": "fast", "label": "Fast" }
                    ]
                }
            ]
        }
    });
    let summary = summarize_model_capabilities_json(&full_model.to_string()).expect("summary");
    assert_eq!(summary.context_label.as_deref(), Some("1M"));
    assert_eq!(summary.max_output_label.as_deref(), Some("64K"));
    assert_eq!(summary.modalities, vec!["image", "video", "audio", "pdf"]);
    assert!(summary.has_image && summary.has_video && summary.has_audio && summary.has_pdf);
    assert!(summary.has_reasoning);
    assert!(summary.has_fast);
    assert!(summary.has_web_search);
    assert!(summary.has_multi_agent);
    assert!(summary.is_retiring);
    assert_eq!(summary.upgrade_target_slug.as_deref(), Some("model-v2"));
    assert!(summary.has_explicit_option_descriptors);
    assert_eq!(
        summary
            .effort_options
            .iter()
            .map(|e| (e.id.as_str(), e.label.as_str(), e.is_default))
            .collect::<Vec<_>>(),
        vec![
            ("low", "Low", false),
            ("medium", "Medium", true),
            ("high", "High", false),
        ]
    );
    assert_eq!(summary.default_effort_id.as_deref(), Some("medium"));

    // Explicit empty optionDescriptors produces zero effort options (never blanket allCases).
    let no_efforts = json!({
        "slug": "fast-only",
        "capabilities": {
            "supportsReasoning": false,
            "supportsFastMode": true,
            "optionDescriptors": [],
            "retirementAt": 1_800_000_000
        }
    });
    let fast_summary = summarize_model_capabilities_json(&no_efforts.to_string()).expect("fast");
    assert!(!fast_summary.has_reasoning);
    assert!(fast_summary.has_fast);
    assert!(fast_summary.is_retiring);
    assert!(fast_summary.has_explicit_option_descriptors);
    assert!(fast_summary.effort_options.is_empty());
    assert_eq!(fast_summary.default_effort_id, None);
}
