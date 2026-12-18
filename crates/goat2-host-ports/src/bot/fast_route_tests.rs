use super::*;
use goat2_contracts::{BotFastRoutingConfig, ModelSelection, ProviderInstanceId};

fn sel(instance: &str, model: &str, effort: Option<&str>) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from(instance),
        model: model.into(),
        options: effort.map(|e| {
            vec![
                ProviderOptionSelection {
                    id: EFFORT_OPTION_ID.into(),
                    value: ProviderOptionSelectionValue::Text(e.into()),
                },
                ProviderOptionSelection {
                    id: "serviceTier".into(),
                    value: ProviderOptionSelectionValue::Text("default".into()),
                },
            ]
        }),
    }
}

fn model(slug: &str, window: u64) -> CatalogModel {
    CatalogModel {
        slug: slug.into(),
        is_custom: false,
        refused: false,
        context_window_tokens: Some(window),
        options: vec![
            CatalogOption {
                id: EFFORT_OPTION_ID.into(),
                choices: Some(vec!["low".into(), "medium".into(), "high".into()]),
            },
            CatalogOption {
                id: "serviceTier".into(),
                choices: Some(vec!["default".into(), "priority".into()]),
            },
        ],
    }
}

fn on() -> BotFastRoutingConfig {
    BotFastRoutingConfig {
        enabled: true,
        fast_model: None,
        allow_effort_downgrade: false,
    }
}

fn quick(text: &str) -> FastRouteTurn<'_> {
    FastRouteTurn {
        tier: TurnTier::FastTier,
        text,
        from_person: true,
        briefed: false,
        model_pinned: false,
        effort_pinned: false,
        used_tokens: Some(10_000),
    }
}

fn codex() -> ProviderInstanceId {
    ProviderInstanceId::from("claude")
}

fn catalog() -> Vec<CatalogModel> {
    vec![
        model("claude-opus-5", 200_000),
        model("claude-haiku-4", 200_000),
    ]
}

fn never(_: &ProviderInstanceId, _: &str) -> bool {
    false
}

#[test]
fn off_by_default_and_every_hard_skip_keeps_the_primary() {
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let cat = catalog();
    let route = |config: &BotFastRoutingConfig, turn: &FastRouteTurn<'_>| {
        resolve_fast_route(config, turn, &primary, &codex(), &cat, never)
    };
    assert!(
        route(&BotFastRoutingConfig::default(), &quick("thanks")).is_none(),
        "default off"
    );
    assert!(
        route(&on(), &quick("thanks")).is_some(),
        "the baseline routes"
    );
    for (why, turn) in [
        (
            "automated",
            FastRouteTurn {
                from_person: false,
                ..quick("thanks")
            },
        ),
        (
            "briefed",
            FastRouteTurn {
                briefed: true,
                ..quick("thanks")
            },
        ),
        (
            "pinned",
            FastRouteTurn {
                model_pinned: true,
                ..quick("thanks")
            },
        ),
        (
            "standard",
            FastRouteTurn {
                tier: TurnTier::Standard,
                ..quick("thanks")
            },
        ),
        ("questions", quick("what? why? how?")),
        ("continuation", quick("ok")),
        ("continuation", quick("Yes, thanks")),
        ("continuation ko", quick("계속")),
        ("continuation ko", quick("진행해줘")),
        ("continuation ko", quick("응")),
    ] {
        assert!(route(&on(), &turn).is_none(), "{why}: {}", turn.text);
    }
    assert!(
        route(&on(), &quick("okra is tasty?")).is_some(),
        "ok needs a word boundary"
    );
    assert!(
        route(&on(), &quick("is it? really?")).is_some(),
        "two marks still quick"
    );
}

#[test]
fn the_classifier_itself_is_untouched_by_routing() {
    // Routing only reads the tier; a tool-using prior turn + "thanks" stays Standard as before
    // (bot_runtime a_quick_message_carries_the_fast_tier_hint_and_the_model_stays).
    let input = crate::bot::fast_tier::FastTierInput {
        text: "thanks",
        attachments: 0,
        from_person: true,
        prior_turn_used_tools: true,
        context_usage_ratio: Some(0.1),
        used_tokens: Some(1_000),
    };
    assert_eq!(
        crate::bot::fast_tier::classify_fast_tier(&input),
        TurnTier::Standard
    );
}

#[test]
fn auto_pick_is_same_instance_first_fast_marker_and_drops_effort() {
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let mut cat = vec![
        model("claude-opus-5", 200_000),
        CatalogModel {
            is_custom: true,
            ..model("my-fast-proxy", 200_000)
        },
        CatalogModel {
            refused: true,
            ..model("claude-haiku-3", 200_000)
        },
        model("claude-haiku-4", 200_000),
        model("gpt-5-mini", 400_000),
    ];
    let route =
        resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat, never).unwrap();
    assert_eq!(route.kind, FastRouteKind::SiblingModel);
    assert_eq!(route.selection.model, "claude-haiku-4");
    assert_eq!(route.selection.instance_id, primary.instance_id);
    let options = route.selection.options.unwrap();
    assert!(
        options.iter().all(|o| o.id != EFFORT_OPTION_ID),
        "effort dropped: {options:?}"
    );
    assert!(
        options.iter().any(|o| o.id == "serviceTier"),
        "offered options carried"
    );
    // A catalog of another instance is never used, whatever it holds.
    assert!(
        resolve_fast_route(
            &on(),
            &quick("thanks"),
            &primary,
            &ProviderInstanceId::from("claude-2"),
            &cat,
            never
        )
        .is_none()
    );
    // A latched model is skipped for the next one.
    let latched = |_: &ProviderInstanceId, m: &str| m == "claude-haiku-4";
    let next =
        resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat, latched).unwrap();
    assert_eq!(next.selection.model, "gpt-5-mini");
    // Context must fit in 60% of the candidate's window; unknown usage never fits.
    cat.retain(|m| m.slug != "gpt-5-mini");
    let full = FastRouteTurn {
        used_tokens: Some(120_001),
        ..quick("thanks")
    };
    assert!(resolve_fast_route(&on(), &full, &primary, &codex(), &cat, never).is_none());
    let edge = FastRouteTurn {
        used_tokens: Some(120_000),
        ..quick("thanks")
    };
    assert!(resolve_fast_route(&on(), &edge, &primary, &codex(), &cat, never).is_some());
    let unknown = FastRouteTurn {
        used_tokens: None,
        ..quick("thanks")
    };
    assert!(resolve_fast_route(&on(), &unknown, &primary, &codex(), &cat, never).is_none());
}

#[test]
fn explicit_fast_model_must_be_in_the_same_catalog() {
    let primary = sel("claude", "claude-opus-5", None);
    let cat = catalog();
    let pick = |m: &str| BotFastRoutingConfig {
        fast_model: Some(m.into()),
        ..on()
    };
    let route = resolve_fast_route(
        &pick("claude-haiku-4"),
        &quick("hi"),
        &primary,
        &codex(),
        &cat,
        never,
    )
    .unwrap();
    assert_eq!(route.selection.model, "claude-haiku-4");
    assert_eq!(route.selection.options, None);
    assert!(
        resolve_fast_route(
            &pick("gpt-5-mini"),
            &quick("hi"),
            &primary,
            &codex(),
            &cat,
            never
        )
        .is_none()
    );
    assert!(
        resolve_fast_route(
            &pick("claude-opus-5"),
            &quick("hi"),
            &primary,
            &codex(),
            &cat,
            never
        )
        .is_none()
    );
}

#[test]
fn fast_markers_are_whole_tokens() {
    for slug in [
        "claude-haiku-4",
        "gpt-5-mini",
        "gemini-2.5-flash",
        "o4-mini",
        "x/flash2",
        "grok-fast",
        "glm-4.5-air",
        "gpt-5.3-codex-spark",
    ] {
        assert!(has_fast_marker(slug), "{slug}");
    }
    for slug in [
        "gemini-2.5-pro",
        "airline-model",
        "miniature",
        "claude-opus-5",
        "smallish",
    ] {
        assert!(!has_fast_marker(slug), "{slug}");
    }
}

#[test]
fn a_fast_primary_looks_for_no_sibling() {
    let primary = sel("claude", "claude-haiku-4", None);
    let cat = vec![
        model("claude-haiku-4", 200_000),
        model("claude-haiku-5", 200_000),
    ];
    assert!(resolve_fast_route(&on(), &quick("hi"), &primary, &codex(), &cat, never).is_none());
}

#[test]
fn effort_downgrade_needs_opt_in_no_pin_and_a_catalog_value() {
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let cat = vec![model("claude-opus-5", 200_000)];
    assert!(
        resolve_fast_route(&on(), &quick("hi"), &primary, &codex(), &cat, never).is_none(),
        "off"
    );
    let allow = BotFastRoutingConfig {
        allow_effort_downgrade: true,
        ..on()
    };
    let route = resolve_fast_route(&allow, &quick("hi"), &primary, &codex(), &cat, never).unwrap();
    assert_eq!(route.kind, FastRouteKind::EffortDowngrade);
    assert_eq!(route.selection.model, "claude-opus-5");
    let options = route.selection.options.unwrap();
    assert!(options.contains(&ProviderOptionSelection {
        id: EFFORT_OPTION_ID.into(),
        value: ProviderOptionSelectionValue::Text("low".into()),
    }));
    assert_eq!(
        options.iter().filter(|o| o.id == EFFORT_OPTION_ID).count(),
        1
    );
    let pinned = FastRouteTurn {
        effort_pinned: true,
        ..quick("hi")
    };
    assert!(resolve_fast_route(&allow, &pinned, &primary, &codex(), &cat, never).is_none());
    // Already low: nothing to lower.
    let low = sel("claude", "claude-opus-5", Some("low"));
    assert!(resolve_fast_route(&allow, &quick("hi"), &low, &codex(), &cat, never).is_none());
    // "none" when the catalog has no "low".
    let mut only_none = model("claude-opus-5", 200_000);
    only_none.options[0].choices = Some(vec!["none".into(), "high".into()]);
    let route = resolve_fast_route(
        &allow,
        &quick("hi"),
        &primary,
        &codex(),
        &[only_none],
        never,
    )
    .unwrap();
    assert!(
        route
            .selection
            .options
            .unwrap()
            .iter()
            .any(|o| o.value == ProviderOptionSelectionValue::Text("none".into()))
    );
    // No effort option in the catalog: no fallback.
    let mut bare = model("claude-opus-5", 200_000);
    bare.options.clear();
    assert!(resolve_fast_route(&allow, &quick("hi"), &primary, &codex(), &[bare], never).is_none());
}

#[test]
fn the_latch_remembers_refusals() {
    let latch = FastRouteLatch::default();
    let claude = codex();
    assert!(!latch.is_latched(&claude, "claude-haiku-4"));
    assert!(latch.latch(&claude, "claude-haiku-4"));
    assert!(
        !latch.latch(&claude, "claude-haiku-4"),
        "second latch is a no-op"
    );
    assert!(latch.is_latched(&claude, "claude-haiku-4"));
    assert!(!latch.is_latched(&ProviderInstanceId::from("claude-2"), "claude-haiku-4"));
}

#[test]
fn a_run_reads_back_its_route_and_latch_key() {
    let own = sel("claude", "claude-opus-5", Some("high"));
    let why = |kind: goat2_contracts::FallbackKind| goat2_contracts::FallbackReason {
        kind,
        default_selection: own.clone(),
        unavailable: None,
    };
    let haiku = sel("claude", "claude-haiku-4", None);
    let fast = why(goat2_contracts::FallbackKind::FastRoute);
    let route = route_of_run(&haiku, Some(&fast)).unwrap();
    assert_eq!(route.kind, FastRouteKind::SiblingModel);
    assert_eq!(FastRouteLatch::key(&route), "claude-haiku-4");
    let low = sel("claude", "claude-opus-5", Some("low"));
    let route = route_of_run(&low, Some(&fast)).unwrap();
    assert_eq!(route.kind, FastRouteKind::EffortDowngrade);
    assert_eq!(FastRouteLatch::key(&route), "claude-opus-5@low");
    assert!(route_of_run(&haiku, None).is_none());
    assert!(
        route_of_run(
            &haiku,
            Some(&why(goat2_contracts::FallbackKind::ReplyOverride))
        )
        .is_none()
    );
}
