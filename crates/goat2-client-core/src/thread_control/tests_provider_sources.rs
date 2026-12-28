use super::provider_sources::{
    ProviderModelSourceRecord, ProviderSourceModelRef, filter_models_for_provider_source,
    model_matches_provider_source, normalize_provider_sources, provider_source_brand_driver,
    resolve_active_provider_source, source_for_model,
};

fn sample_sources() -> Vec<ProviderModelSourceRecord> {
    vec![
        ProviderModelSourceRecord {
            id: "opencodex".to_owned(),
            label: "OpenCodex".to_owned(),
            status: None,
            remaining_percent: Some(82),
            available: true,
        },
        ProviderModelSourceRecord {
            id: "aside-free".to_owned(),
            label: "Aside Free".to_owned(),
            status: None,
            remaining_percent: Some(100),
            available: true,
        },
        ProviderModelSourceRecord {
            id: "claude".to_owned(),
            label: "Claude".to_owned(),
            status: Some("expired".to_owned()),
            remaining_percent: None,
            available: false,
        },
    ]
}

fn sample_models() -> Vec<ProviderSourceModelRef> {
    vec![
        ProviderSourceModelRef {
            id: "opencodex/gpt-5.4".to_owned(),
            sub_provider: Some("OpenCodex".to_owned()),
        },
        ProviderSourceModelRef {
            id: "aside/normal".to_owned(),
            sub_provider: Some("Aside Free".to_owned()),
        },
        ProviderSourceModelRef {
            id: "aside/deep".to_owned(),
            sub_provider: Some("Aside Free".to_owned()),
        },
        ProviderSourceModelRef {
            id: "claude/sonnet-4-6".to_owned(),
            sub_provider: Some("Claude".to_owned()),
        },
    ]
}

#[test]
fn normalize_sources_drops_blank_dedupes_case_insensitively_and_clamps_percent() {
    let raw = vec![
        ProviderModelSourceRecord {
            id: "  ".to_owned(),
            label: "Blank".to_owned(),
            status: None,
            remaining_percent: None,
            available: true,
        },
        ProviderModelSourceRecord {
            id: "opencodex".to_owned(),
            label: " OpenCodex ".to_owned(),
            status: Some("  ".to_owned()),
            remaining_percent: Some(120),
            available: true,
        },
        ProviderModelSourceRecord {
            id: "OPENCODEX".to_owned(),
            label: "Duplicate".to_owned(),
            status: None,
            remaining_percent: Some(50),
            available: true,
        },
    ];
    let normalized = normalize_provider_sources(&raw);
    assert_eq!(normalized.len(), 1);
    assert_eq!(normalized[0].id, "opencodex");
    assert_eq!(normalized[0].label, "OpenCodex");
    assert_eq!(normalized[0].status, None);
    assert_eq!(normalized[0].remaining_percent, Some(100));
}

#[test]
fn model_matches_by_sub_provider_or_slug_prefix() {
    let sources = sample_sources();
    let models = sample_models();
    assert!(model_matches_provider_source(&models[0], &sources[0]));
    assert!(!model_matches_provider_source(&models[0], &sources[1]));
    assert!(model_matches_provider_source(&models[1], &sources[1]));

    let prefix_only = ProviderSourceModelRef {
        id: "opencodex/custom-model".to_owned(),
        sub_provider: None,
    };
    assert!(model_matches_provider_source(&prefix_only, &sources[0]));
    assert_eq!(
        source_for_model(&sources, &prefix_only).map(|s| s.id),
        Some("opencodex".to_owned())
    );
}

#[test]
fn resolve_active_source_respects_explicit_then_selected_model_then_first_available() {
    let sources = sample_sources();
    let models = sample_models();

    // Explicit available pick wins over selected model
    let active = resolve_active_provider_source(
        &sources,
        &models,
        Some("opencodex/gpt-5.4"),
        Some("aside-free"),
    );
    assert_eq!(active.map(|s| s.id), Some("aside-free".to_owned()));

    // Unavailable explicit pick is ignored when another source is available
    let active =
        resolve_active_provider_source(&sources, &models, Some("aside/normal"), Some("claude"));
    assert_eq!(active.map(|s| s.id), Some("aside-free".to_owned()));

    // Prefix fallback when model isn't in the list yet
    let active = resolve_active_provider_source(&sources, &[], Some("opencodex/future"), None);
    assert_eq!(active.map(|s| s.id), Some("opencodex".to_owned()));

    // All unavailable falls back to explicit or first source
    let all_down = vec![
        ProviderModelSourceRecord {
            id: "a".to_owned(),
            label: "A".to_owned(),
            status: Some("expired".to_owned()),
            remaining_percent: None,
            available: false,
        },
        ProviderModelSourceRecord {
            id: "b".to_owned(),
            label: "B".to_owned(),
            status: Some("offline".to_owned()),
            remaining_percent: None,
            available: false,
        },
    ];
    assert_eq!(
        resolve_active_provider_source(&all_down, &[], None, Some("b")).map(|s| s.id),
        Some("b".to_owned())
    );
    assert_eq!(
        resolve_active_provider_source(&all_down, &[], None, None).map(|s| s.id),
        Some("a".to_owned())
    );
}

#[test]
fn filter_models_filters_by_active_source_and_preserves_untagged_fallback() {
    let sources = sample_sources();
    let models = sample_models();

    let sel = filter_models_for_provider_source(
        &sources,
        &models,
        Some("opencodex/gpt-5.4"),
        Some("aside-free"),
    );
    assert_eq!(
        sel.active_source.as_ref().map(|s| s.id.as_str()),
        Some("aside-free")
    );
    assert_eq!(sel.visible_model_ids, vec!["aside/normal", "aside/deep"]);

    // When no model carries source metadata and active source is available, show all models.
    let untagged = vec![ProviderSourceModelRef {
        id: "default".to_owned(),
        sub_provider: None,
    }];
    let sel_untagged = filter_models_for_provider_source(&sources, &untagged, None, None);
    assert_eq!(sel_untagged.visible_model_ids, vec!["default"]);
}

#[test]
fn brand_driver_maps_known_upstream_sources() {
    assert_eq!(
        provider_source_brand_driver("aside-free", "Aside Free"),
        Some("aside")
    );
    assert_eq!(
        provider_source_brand_driver("opencodex", "OpenCodex"),
        Some("codex")
    );
    assert_eq!(
        provider_source_brand_driver("anthropic", "Claude"),
        Some("claudeAgent")
    );
    assert_eq!(
        provider_source_brand_driver("google", "Gemini"),
        Some("antigravity")
    );
    assert_eq!(provider_source_brand_driver("xai", "Grok"), Some("grok"));
    assert_eq!(
        provider_source_brand_driver("custom-local", "Custom Local"),
        None
    );
}
