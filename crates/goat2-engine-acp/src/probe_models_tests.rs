use super::*;
use serde_json::json;

fn select(id: &str, category: &str, values: &[&str], current: &str) -> Value {
    json!({
        "id": id, "name": id, "category": category, "type": "select", "currentValue": current,
        "options": values.iter().map(|v| json!({"value": v, "name": v.to_uppercase()})).collect::<Vec<_>>()
    })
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
        m.capabilities
            .as_ref()
            .unwrap()
            .option_descriptors
            .as_ref()
            .unwrap()
            .iter()
            .map(|d| descriptor_id(d).to_owned())
            .collect()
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
    let provider = ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: None,
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Warning,
        auth: crate::probe::support::auth_status(
            goat2_contracts::ServerProviderAuthStatus::Unknown,
        ),
        provider_sources: None,
        models: vec![a, built_in_model("b", "B")],
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "t".into(),
        message: Some("old".into()),
    };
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
    assert_eq!(
        with[0]
            .capabilities
            .as_ref()
            .unwrap()
            .option_descriptors
            .as_ref()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn aside_grouped_models_sources_efforts_and_speeds_parse_cleanly() {
    let options = vec![
        json!({
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "opencodex/gpt-5.4",
            "_meta": {
                "providerSources": [
                    { "id": "opencodex", "label": "Opencodex", "available": true },
                    { "id": "aside", "label": "Aside Free", "remainingPercent": 100, "available": true },
                    { "id": "openai-codex", "label": "ChatGPT", "status": "expired", "available": false }
                ]
            },
            "options": [
                {
                    "group": "opencodex",
                    "name": "Opencodex",
                    "options": [
                        {
                            "value": "opencodex/gpt-5.4",
                            "name": "GPT-5.4",
                            "_meta": {
                                "subProvider": "opencodex",
                                "shortName": "GPT-5.4",
                                "contextWindowTokens": 400000,
                                "reasoningEfforts": ["low", "medium", "high", "xhigh", "ultrabrowse"],
                                "speeds": ["standard", "fast", "ultrafast"]
                            }
                        }
                    ]
                },
                {
                    "group": "aside",
                    "name": "Aside Free",
                    "options": [
                        {
                            "value": "aside/instant",
                            "name": "Aside Instant",
                            "_meta": {
                                "subProvider": "aside",
                                "shortName": "Instant",
                                "reasoningEfforts": ["low", "medium", "ultrabrowse"],
                                "speeds": ["standard", "fast"]
                            }
                        }
                    ]
                }
            ]
        }),
        select(
            "thought_level",
            "thought_level",
            &["off", "low", "medium", "high", "xhigh", "ultrabrowse"],
            "medium",
        ),
        select(
            "serviceTier",
            "other",
            &["standard", "fast", "ultrafast"],
            "standard",
        ),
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
    assert_eq!(
        models[0]
            .capabilities
            .as_ref()
            .unwrap()
            .context_window_tokens,
        Some(400_000)
    );
    assert_eq!(models[1].slug, "aside/instant");
    assert_eq!(models[1].sub_provider.as_deref(), Some("aside"));
    let instant_opts = models[1]
        .capabilities
        .as_ref()
        .unwrap()
        .option_descriptors
        .as_ref()
        .unwrap();
    let effort = instant_opts
        .iter()
        .find(|d| descriptor_id(d) == "thought_level")
        .expect("thought_level descriptor");
    match effort {
        ProviderOptionDescriptor::Select { options, role, .. } => {
            assert_eq!(*role, Some(ProviderOptionRole::Reasoning));
            let ids: Vec<&str> = options.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(ids, ["low", "medium", "ultrabrowse"]);
        }
        other => panic!("expected select, got {other:?}"),
    }
    let speed = instant_opts
        .iter()
        .find(|d| descriptor_id(d) == "serviceTier")
        .expect("serviceTier descriptor");
    match speed {
        ProviderOptionDescriptor::Select { options, .. } => {
            let ids: Vec<&str> = options.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(ids, ["standard", "fast"]);
        }
        other => panic!("expected select, got {other:?}"),
    }
}
