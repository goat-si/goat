use super::*;
use serde_json::json;

fn select(id: &str, category: &str, values: &[&str], current: &str) -> Value {
    json!({
        "id": id, "name": id, "category": category, "type": "select", "currentValue": current,
        "options": values.iter().map(|v| json!({"value": v, "name": v.to_uppercase()})).collect::<Vec<_>>()
    })
}

fn caps<'a>(models: &'a [ServerProviderModel], slug: &str) -> &'a ModelCapabilities {
    let model = models.iter().find(|m| m.slug == slug);
    let model = model.unwrap_or_else(|| panic!("missing {slug}"));
    model.capabilities.as_ref().unwrap()
}

fn flags(models: &[ServerProviderModel], slug: &str) -> (Option<u64>, Option<bool>, Option<bool>) {
    let caps = caps(models, slug);
    (
        caps.context_window_tokens,
        caps.supports_reasoning,
        caps.supports_fast_mode,
    )
}

fn choices<'a>(
    caps: &'a ModelCapabilities,
    id: &str,
) -> (Option<ProviderOptionRole>, Vec<&'a str>) {
    let descriptors = caps.option_descriptors.as_deref().unwrap();
    match descriptors.iter().find(|d| descriptor_id(d) == id) {
        Some(ProviderOptionDescriptor::Select { options, role, .. }) => {
            (*role, options.iter().map(|c| c.id.as_str()).collect())
        }
        other => panic!("expected select {id}, got {other:?}"),
    }
}

fn probed(models: Vec<ServerProviderModel>) -> ProviderProbeResult {
    let mut provider: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true, "version": null, "status": "warning", "auth": {"status": "unknown"},
        "models": [], "checkedAt": "t", "message": "old"
    }))
    .unwrap();
    provider.models = models;
    provider
}

#[test]
fn descriptors_skip_model_options_and_mirror_modes_once() {
    let options = vec![
        select("model", "model", &["a", "b"], "a"),
        select("effort", "thought_level", &["low", "high"], "high"),
        json!({"id": "fast", "name": "Fast", "type": "boolean", "currentValue": true}),
        select("empty", "other", &[], ""),
    ];
    let modes = ProbeModes {
        current_mode_id: "ask".into(),
        available: vec![
            ("ask".into(), "Ask".into(), Some("Ask first".into())),
            ("code".into(), "Code".into(), None),
        ],
    };
    let descriptors = acp_provider_option_descriptors(&options, Some(&modes));
    let ids: Vec<&str> = descriptors.iter().map(descriptor_id).collect();
    assert_eq!(ids, ["effort", "fast", ACP_SESSION_MODE_OPTION_ID]);
    assert!(is_reasoning_select(&descriptors[0]));
    match &descriptors[2] {
        ProviderOptionDescriptor::Select {
            options,
            current_value,
            ..
        } => {
            assert_eq!(current_value.as_deref(), Some("ask"));
            assert_eq!(options[0].description.as_deref(), Some("Ask first"));
        }
        other => panic!("{other:?}"),
    }
    // A thought-level option with the same choices as the modes stands for them.
    let mirrored = vec![select("level", "thought_level", &["ask", "code"], "ask")];
    assert_eq!(
        acp_provider_option_descriptors(&mirrored, Some(&modes)).len(),
        1
    );
    // The empty ACP choice gets GOAT's placeholder id.
    let empty = vec![select("x", "other", &["", "y"], "")];
    match &acp_provider_option_descriptors(&empty, None)[0] {
        ProviderOptionDescriptor::Select { current_value, .. } => {
            assert_eq!(current_value.as_deref(), Some(ACP_EMPTY_OPTION_VALUE))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn live_configuration_reads_select_and_session_models() {
    let options = vec![
        select("model", "model", &["a", "b"], "b"),
        select("effort", "thought_level", &["low", "high"], "low"),
    ];
    let live = normalize_live_configuration(&options, None, None, true);
    assert_eq!(live.models.len(), 2);
    assert_eq!(live.current_model_id.as_deref(), Some("b"));
    assert!(live.models_from_model_select);
    assert_eq!(live.model_option_ids, ["effort"]);
    assert_eq!(live_catalog_key(&live), "select:a\0A\u{1f}b\0B");

    let state = json!({"currentModelId": "m2", "availableModels": [
        {"modelId": "m1", "name": "One", "_meta": {"supportsReasoningEffort": false}},
        {"modelId": "m2", "name": "", "description": " Two ", "_meta": {"reasoningEfforts": [{"value": "low", "label": "Low"}, {"value": "max"}], "reasoningEffort": "max"}},
        {"modelId": "m2", "name": "dup"}
    ]});
    let live = normalize_live_configuration(&options[1..], None, Some(&state), true);
    assert!(!live.models_from_model_select);
    assert_eq!(live.models.len(), 2);
    assert_eq!(live.models[1].name, "m2");
    assert_eq!(live.models[1].description.as_deref(), Some("Two"));
    assert_eq!(live.models[0].reasoning_effort, Some(None));
    match live.models[1].reasoning_effort.clone().flatten().unwrap() {
        ProviderOptionDescriptor::Select {
            options,
            current_value,
            ..
        } => {
            assert_eq!(options.len(), 2);
            assert_eq!(current_value.as_deref(), Some("max"));
        }
        other => panic!("{other:?}"),
    }
    assert!(advertises_model_catalog(&[], Some(&state)));
    assert!(!advertises_model_catalog(
        &[select("model", "model", &["a"], "a")],
        None
    ));
    let without = normalize_live_configuration(&options, None, None, false);
    assert!(without.models.is_empty() && !without.models_from_model_select);
}

#[test]
fn discovery_models_carry_shared_and_model_options() {
    let options = vec![
        select("model", "model", &["a", "b"], "a"),
        select("effort", "thought_level", &["low", "high"], "low"),
        select("style", "other", &["x", "y"], "x"),
    ];
    let live = normalize_live_configuration(&options, None, None, true);
    let models = models_from_discovery(Some(&live), &[CustomModel::Slug("c".into())], &[]);
    assert_eq!(models.len(), 3);
    assert_eq!(models[0].is_default, Some(true));
    let ids = |m: &ServerProviderModel| -> Vec<String> {
        let descriptors = caps(&models, &m.slug).option_descriptors.as_ref().unwrap();
        let ids = descriptors.iter().map(|d| descriptor_id(d).to_owned());
        ids.collect()
    };
    // The current model has every option; others only the shared ones.
    assert_eq!(ids(&models[0]), ["effort", "style"]);
    assert_eq!(ids(&models[1]), ["style"]);
    assert!(models[2].is_custom);
    assert_eq!(ids(&models[2]), ["effort", "style"]);
    // Without a catalog: GOAT's Default model.
    let fallback = models_from_discovery(None, &[], &[]);
    assert_eq!(fallback[0].slug, "default");
    assert_eq!(fallback[0].capabilities, Some(empty_capabilities()));
}

#[test]
fn live_configuration_application_keeps_probed_list_for_lone_fallback() {
    let mut a = built_in_model("a", "A");
    a.is_default = Some(true);
    let provider = probed(vec![a, built_in_model("b", "B")]);
    let lone = LiveConfiguration {
        prompt_audio: true,
        models: vec![ProbeModel {
            id: "b".into(),
            name: "B".into(),
            short_name: None,
            sub_provider: None,
            context_window_tokens: None,
            description: None,
            reasoning_effort: None,
            speeds: None,
        }],
        current_model_id: Some("b".into()),
        ..Default::default()
    };
    let next = apply_live_configuration(&provider, &lone, &[], None);
    assert_eq!(next.status, ServerProviderState::Ready);
    assert_eq!(next.message, None);
    assert_eq!(next.models.len(), 2);
    assert_eq!(next.models[1].is_default, Some(true));
    assert_eq!(next.models[0].is_default, None);
    assert_eq!(probe_ttl_ms(&next), PROBE_SUCCESS_TTL_MS);

    let full = LiveConfiguration {
        models_from_model_select: true,
        ..lone.clone()
    };
    let custom = CustomModel::Slug("custom".into());
    let refreshed = apply_live_configuration(&next, &full, &[custom], None);
    assert!(refreshed.models.iter().any(|m| m.is_custom));
    for model in &refreshed.models {
        let caps = model.capabilities.as_ref().unwrap();
        let audio = caps.audio_input.as_ref().unwrap();
        assert_eq!(
            (audio.max_bytes, audio.max_total_bytes),
            (20 * 1024 * 1024, 30 * 1024 * 1024)
        );
        assert!(audio.mime_types.contains(&"audio/aiff".to_owned()));
        assert_eq!(caps.input_modalities.as_ref().unwrap().audio, Some(true));
    }
    let revoked = apply_live_configuration(&refreshed, &LiveConfiguration::default(), &[], None);
    assert!(revoked.models.iter().all(|m| {
        m.capabilities.as_ref().is_some_and(|c| {
            c.audio_input.is_none() && c.input_modalities.as_ref().and_then(|i| i.audio).is_none()
        })
    }));

    let learned = BTreeMap::from([(
        "a".to_owned(),
        vec![ProviderOptionDescriptor::Boolean {
            id: "fast".into(),
            label: "Fast".into(),
            description: None,
            current_value: None,
        }],
    )]);
    let with = with_learned_model_options(&next.models, &learned);
    assert!(
        with.iter()
            .all(|m| m.capabilities.as_ref().unwrap().audio_input.is_some())
    );
    let options = caps(&with, "a").option_descriptors.as_ref().unwrap();
    assert_eq!(options.len(), 1);
}

#[test]
fn aside_grouped_models_sources_efforts_and_speeds_parse_cleanly() {
    let efforts = ["off", "low", "medium", "high", "xhigh", "ultrabrowse"];
    let tiers = ["standard", "fast", "ultrafast"];
    let options = [
        json!({
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": "opencodex/gpt-5.4",
            "_meta": {"providerSources": [
                {"id": "opencodex", "label": "Opencodex", "available": true},
                {"id": "aside", "label": "Aside Free", "remainingPercent": 100, "available": true},
                {"id": "openai-codex", "label": "ChatGPT", "status": "expired", "available": false}
            ]},
            "options": [
                {"group": "opencodex", "name": "Opencodex", "options": [
                    {"value": "opencodex/gpt-5.4", "name": "GPT-5.4", "_meta": {
                        "subProvider": "opencodex", "shortName": "GPT-5.4", "contextWindowTokens": 400000,
                        "reasoningEfforts": efforts[1..], "speeds": tiers
                    }}
                ]},
                {"group": "aside", "name": "Aside Free", "options": [
                    {"value": "aside/instant", "name": "Aside Instant", "_meta": {
                        "subProvider": "aside", "shortName": "Instant",
                        "reasoningEfforts": ["low", "medium", "ultrabrowse"], "speeds": ["standard", "fast"]
                    }}
                ]}
            ]
        }),
        select("thought_level", "thought_level", &efforts, "medium"),
        select("serviceTier", "other", &tiers, "standard"),
    ];
    let live = normalize_live_configuration(&options, None, None, true);
    assert_eq!(live.provider_sources.len(), 3);
    assert_eq!(live.provider_sources[1].remaining_percent, Some(100));
    assert!(!live.provider_sources[2].available);
    assert_eq!(live.provider_sources[2].status.as_deref(), Some("expired"));

    let models = models_from_discovery(Some(&live), &[], &[]);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].slug, "opencodex/gpt-5.4");
    assert_eq!(models[0].sub_provider.as_deref(), Some("opencodex"));
    assert_eq!(models[0].short_name.as_deref(), Some("GPT-5.4"));
    assert_eq!(flags(&models, "opencodex/gpt-5.4").0, Some(400_000));
    assert_eq!(models[1].slug, "aside/instant");
    assert_eq!(models[1].sub_provider.as_deref(), Some("aside"));
    let instant = caps(&models, "aside/instant");
    let efforts = vec!["low", "medium", "ultrabrowse"];
    let reasoning = Some(ProviderOptionRole::Reasoning);
    assert_eq!(choices(instant, "thought_level"), (reasoning, efforts));
    assert_eq!(choices(instant, "serviceTier").1, ["standard", "fast"]);
}

#[test]
fn aside_and_acp_registry_surface_context_reasoning_and_fast_mode() {
    let options = [
        json!({
            "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "fast",
            "options": [{"group": "aside", "name": "Aside", "options": [
                {"value": "fast", "name": "Fast", "_meta": {
                    "contextWindowTokens": 400_000, "reasoningEfforts": ["low", "medium", "high"],
                    "speeds": ["standard", "fast", "ultrafast"]
                }},
                {"value": "standard", "name": "Standard", "_meta": {
                    "totalContextTokens": 1_048_576, "reasoningEfforts": ["low", "high"], "speeds": ["standard"]
                }},
                {"value": "opt-out", "name": "Opt Out", "_meta": {
                    "totalContextTokens": 500_000, "supportsReasoning": false, "supportsFastMode": false,
                    "speeds": ["standard", "fast"]
                }},
                {"value": "explicit", "name": "Explicit", "_meta": {
                    "contextWindowTokens": 0, "totalContextTokens": 872_000,
                    "supportsReasoning": true, "supportsFastMode": true
                }}
            ]}]
        }),
        select("thought_level", "thought_level", &["low", "high"], "low"),
        select("serviceTier", "other", &["standard", "fast"], "standard"),
    ];
    let live = normalize_live_configuration(&options, None, None, true);
    let models = models_from_discovery(Some(&live), &[], &[]);
    let yes = Some(true);
    for (slug, expected) in [
        ("fast", (Some(400_000), yes, yes)),
        ("standard", (Some(1_048_576), yes, None)),
        ("opt-out", (Some(500_000), None, None)),
        ("explicit", (Some(872_000), yes, yes)),
    ] {
        assert_eq!(flags(&models, slug), expected, "{slug}");
    }
    let opt_out = caps(&models, "opt-out").option_descriptors.as_deref();
    assert_eq!(opt_out, Some(&[][..]));
    let applied = apply_live_configuration(&probed(models.clone()), &live, &[], None);
    assert_eq!(flags(&applied.models, "fast"), (Some(400_000), yes, yes));

    let tiers = ["standard", "priority"];
    let options = [
        select("reasoningEffort", "thought_level", &["low", "high"], "high"),
        select("serviceTier", "other", &tiers, "standard"),
    ];
    let state = json!({"currentModelId": "primary", "availableModels": [
        {"modelId": "primary", "name": "Primary", "_meta": {"totalContextTokens": 1_000_000}},
        {"modelId": "secondary", "name": "Secondary",
            "_meta": {"totalContextTokens": 872_000, "supportsReasoningEffort": true}},
        {"modelId": "learned", "name": "Learned"}
    ]});
    let live = normalize_live_configuration(&options, None, Some(&state), true);
    let registry = models_from_discovery(Some(&live), &[], &[]);
    assert_eq!(flags(&registry, "primary"), (Some(1_000_000), yes, yes));
    assert_eq!(flags(&registry, "secondary"), (Some(872_000), yes, yes));
    assert_eq!(flags(&registry, "learned"), (None, None, yes));

    // Options observed live win over a static opt-out.
    let observed = acp_provider_option_descriptors(&options, None);
    let learned = ["learned", "opt-out"].map(|slug| (slug.to_owned(), observed.clone()));
    let learned = BTreeMap::from(learned);
    let enriched = with_learned_model_options(&registry, &learned);
    assert_eq!(flags(&enriched, "learned"), (None, yes, yes));
    let enriched = with_learned_model_options(&models, &learned);
    assert_eq!(flags(&enriched, "opt-out"), (Some(500_000), yes, yes));
}

#[test]
fn context_window_accepts_only_positive_safe_integers() {
    let max = goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
    for key in ["contextWindowTokens", "totalContextTokens"] {
        let context = |tokens: &Value| {
            let meta = json!({key: tokens});
            let state = json!({"availableModels": [{"modelId": "m", "name": "M", "_meta": meta}]});
            let mut option = select("model", "model", &["m"], "m");
            option["options"][0]["_meta"] = meta;
            [
                normalize_live_configuration(&[], None, Some(&state), true),
                normalize_live_configuration(&[option], None, None, true),
            ]
            .map(|live| flags(&models_from_discovery(Some(&live), &[], &[]), "m").0)
        };
        for valid in [1, max] {
            assert_eq!(context(&json!(valid)), [Some(valid); 2], "{key}");
        }
        let invalid = json!([
            0, -1, -128_000, 128_000.5, 128_000.0, max + 1, u64::MAX, "128000", true, null, {"tokens": 1}
        ]);
        for tokens in invalid.as_array().unwrap() {
            assert_eq!(context(tokens), [None; 2], "{key}={tokens}");
        }
    }
}
