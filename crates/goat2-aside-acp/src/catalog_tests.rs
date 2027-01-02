use super::*;

#[test]
fn builds_remote_catalog_with_groups_sources_efforts_and_speeds() {
    let remote = vec![
        json!({
            "id": "gpt-6.1-terra",
            "name": "gpt-6.1-terra (native)",
            "provider": "opencodex",
            "reasoning": true,
            "contextWindow": 400000,
            "availableThinkingLevels": ["low", "medium", "high", "xhigh"],
            "supportsFastMode": true,
            "supportsUltrafastMode": true
        }),
        json!({
            "id": "normal",
            "name": "Normal",
            "provider": "aside",
            "reasoning": true,
            "contextWindow": 200000,
            "availableThinkingLevels": ["low", "medium", "high", "max"],
            "supportsFastMode": false
        }),
    ];
    let usage = Some(AsideUsageSummary {
        plan_slug: Some("free".to_owned()),
        plan_name: Some("Free".to_owned()),
        remaining_percent: Some(100),
        ..AsideUsageSummary::default()
    });
    let catalog = AsideCatalog::from_remote_models(&remote, usage);
    assert_eq!(catalog.sources.len(), 2);
    assert_eq!(catalog.sources[0].label, "Opencodex");
    assert_eq!(catalog.sources[1].label, "Aside Free");
    assert_eq!(catalog.sources[1].remaining_percent, Some(100));

    let sel = catalog.default_selection();
    assert_eq!(sel.model, "opencodex/gpt-6.1-terra");
    let opts = catalog.build_config_options(&sel, catalog.transport_mode);
    let model_opt = opts.iter().find(|o| o["id"] == "model").expect("model opt");
    assert_eq!(
        model_opt["_meta"]["providerSources"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    let speed_opt = opts
        .iter()
        .find(|o| o["id"] == "serviceTier")
        .expect("serviceTier opt");
    assert_eq!(speed_opt["options"].as_array().map(Vec::len), Some(3));
    let thought_opt = opts
        .iter()
        .find(|o| o["id"] == "thought_level")
        .expect("thought_level opt");
    assert_eq!(
        thought_opt["options"]
            .as_array()
            .and_then(|a| a.last())
            .and_then(|v| v["value"].as_str()),
        Some("ultrabrowse")
    );
}

#[test]
fn a_model_id_with_a_slash_keeps_its_provider() {
    let ids = |provider: &str, id: &str| -> Vec<String> {
        AsideCatalog::from_remote_models(&[json!({"id": id, "provider": provider})], None)
            .models
            .into_iter()
            .map(|m| m.id)
            .collect()
    };
    assert_eq!(
        ids("opencodex", "anthropic/claude-opus-5-6"),
        ["opencodex/anthropic/claude-opus-5-6"]
    );
    assert_eq!(
        ids("opencodex", "opencodex/gpt-6.1-terra"),
        ["opencodex/gpt-6.1-terra"]
    );
    assert_eq!(
        ids("openrouter", "google/gemini-4-neon"),
        ["openrouter/google/gemini-4-neon"]
    );
    // Another provider's name that only starts the same.
    assert_eq!(ids("open", "opencodex/m"), ["open/opencodex/m"]);
    assert_eq!(ids("aside", "aside/normal"), ["aside/normal"]);
}

#[test]
fn clamps_unsupported_effort_and_speed() {
    assert_eq!(
        clamp_effort("xhigh", &["low".to_owned(), "medium".to_owned()]),
        "medium"
    );
    assert_eq!(
        clamp_speed("ultrafast", &["standard".to_owned(), "fast".to_owned()]),
        "fast"
    );
    assert_eq!(clamp_speed("fast", &["standard".to_owned()]), "standard");
}

#[test]
fn fallback_marks_catalog_unverified_without_live_usage() {
    let unverified = AsideCatalog::fallback(None, None, LocalAsideModels::default());
    assert!(!unverified.catalog_verified);
    let sel = unverified.default_selection();
    let opts = unverified.build_config_options(&sel, unverified.transport_mode);
    let model_opt = opts.iter().find(|o| o["id"] == "model").unwrap();
    assert_eq!(model_opt["_meta"]["catalogVerified"], json!(false));

    let verified = AsideCatalog::fallback(
        Some(AsideUsageSummary {
            plan_slug: Some("pro".to_owned()),
            plan_name: Some("Pro".to_owned()),
            remaining_percent: Some(80),
            ..AsideUsageSummary::default()
        }),
        None,
        LocalAsideModels::default(),
    );
    assert!(verified.catalog_verified);
    let sel2 = verified.default_selection();
    let opts2 = verified.build_config_options(&sel2, verified.transport_mode);
    let model_opt2 = opts2.iter().find(|o| o["id"] == "model").unwrap();
    assert_eq!(model_opt2["_meta"]["catalogVerified"], json!(true));

    let malformed = AsideCatalog::from_remote_models(
        &[
            json!({"id": "", "provider": ""}),
            json!({"id": "/", "provider": "aside"}),
            json!({"id": "  ", "provider": "opencodex"}),
        ],
        None,
    );
    assert!(!malformed.catalog_verified);
    assert!(malformed.remote_error.is_some());
}

#[test]
fn guarded_model_strips_fast_speeds_and_forces_standard_on_remote_and_cli() {
    let cat = AsideCatalog::from_remote_models(
        &[json!({
            "id": "gpt-6.3-astra",
            "provider": "openai-codex",
            "name": "GPT-6.3-Astra",
            "reasoning": true,
            "availableThinkingLevels": ["medium", "high"],
            "supportsFastMode": true,
            "supportsUltrafastMode": true
        })],
        None,
    );
    let model = cat.find_model("openai-codex/gpt-6.3-astra").expect("model");
    assert_eq!(model.speeds, vec![SPEED_STANDARD]);

    let mut sel = SessionSelection {
        model: "openai-codex/gpt-6.3-astra".into(),
        effort: "high".into(),
        speed: SPEED_ULTRAFAST.into(),
        mode: MODE_FULL_ACCESS.into(),
    };
    let remote_wire = crate::remote::build_remote_model_selection(&sel).expect("wire");
    assert_eq!(remote_wire["speed"], json!("standard"));

    let cli_args =
        crate::cli::build_turn_args(&crate::config::AsideAcpConfig::for_test(), &sel, None, "hi");
    assert!(
        cli_args.windows(2).any(|w| w == ["--speed", "standard"]),
        "CLI must pin --speed standard for guarded model: {cli_args:?}"
    );
    assert!(!cli_args.iter().any(|a| a == "fast" || a == "ultrafast"));

    cat.clamp_selection(&mut sel);
    assert_eq!(sel.speed, SPEED_STANDARD);
}
