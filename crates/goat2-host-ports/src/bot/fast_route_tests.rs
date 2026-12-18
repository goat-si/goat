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

#[test]
fn off_by_default_and_every_hard_skip_keeps_the_primary() {
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let cat = catalog();
    let route = |config: &BotFastRoutingConfig, turn: &FastRouteTurn<'_>| {
        resolve_fast_route(config, turn, &primary, &codex(), &cat)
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
    let route = resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat).unwrap();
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
            &cat
        )
        .is_none()
    );
    // Context must fit in 60% of the candidate's window; unknown usage never fits.
    cat.retain(|m| m.slug != "gpt-5-mini");
    let full = FastRouteTurn {
        used_tokens: Some(120_001),
        ..quick("thanks")
    };
    assert!(resolve_fast_route(&on(), &full, &primary, &codex(), &cat).is_none());
    let edge = FastRouteTurn {
        used_tokens: Some(120_000),
        ..quick("thanks")
    };
    assert!(resolve_fast_route(&on(), &edge, &primary, &codex(), &cat).is_some());
    let unknown = FastRouteTurn {
        used_tokens: None,
        ..quick("thanks")
    };
    assert!(resolve_fast_route(&on(), &unknown, &primary, &codex(), &cat).is_none());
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
    )
    .unwrap();
    assert_eq!(route.selection.model, "claude-haiku-4");
    // No parent options to carry; the model's tier menu gets the standard tier pinned.
    assert_eq!(route.selection.options, Some(vec![standard()]));
    assert!(
        resolve_fast_route(&pick("gpt-5-mini"), &quick("hi"), &primary, &codex(), &cat).is_none()
    );
    assert!(
        resolve_fast_route(
            &pick("claude-opus-5"),
            &quick("hi"),
            &primary,
            &codex(),
            &cat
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
    assert!(resolve_fast_route(&on(), &quick("hi"), &primary, &codex(), &cat).is_none());
}

#[test]
fn effort_downgrade_needs_opt_in_no_pin_and_a_catalog_value() {
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let cat = vec![model("claude-opus-5", 200_000)];
    assert!(
        resolve_fast_route(&on(), &quick("hi"), &primary, &codex(), &cat).is_none(),
        "off"
    );
    let allow = BotFastRoutingConfig {
        allow_effort_downgrade: true,
        ..on()
    };
    let route = resolve_fast_route(&allow, &quick("hi"), &primary, &codex(), &cat).unwrap();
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
    assert!(resolve_fast_route(&allow, &pinned, &primary, &codex(), &cat).is_none());
    // Already low: nothing to lower.
    let low = sel("claude", "claude-opus-5", Some("low"));
    assert!(resolve_fast_route(&allow, &quick("hi"), &low, &codex(), &cat).is_none());
    // "none" when the catalog has no "low".
    let mut only_none = model("claude-opus-5", 200_000);
    only_none.options[0].choices = Some(vec!["none".into(), "high".into()]);
    let route = resolve_fast_route(&allow, &quick("hi"), &primary, &codex(), &[only_none]).unwrap();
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
    assert!(resolve_fast_route(&allow, &quick("hi"), &primary, &codex(), &[bare]).is_none());
}

fn standard() -> ProviderOptionSelection {
    ProviderOptionSelection {
        id: SERVICE_TIER_OPTION_ID.into(),
        value: ProviderOptionSelectionValue::Text(STANDARD_SERVICE_TIER.into()),
    }
}

fn with_tier(mut selection: ModelSelection, tier: &str) -> ModelSelection {
    let options = selection.options.get_or_insert_with(Vec::new);
    options.retain(|o| o.id != SERVICE_TIER_OPTION_ID);
    options.push(ProviderOptionSelection {
        id: SERVICE_TIER_OPTION_ID.into(),
        value: ProviderOptionSelectionValue::Text(tier.into()),
    });
    selection
}

fn tiers_of(route: &FastRoute) -> Vec<ProviderOptionSelectionValue> {
    route
        .selection
        .options
        .iter()
        .flatten()
        .filter(|o| o.id == SERVICE_TIER_OPTION_ID)
        .map(|o| o.value.clone())
        .collect()
}

/// A fast route never bills a faster tier (Codex Fast is `priority`, alias `fast`): the primary's
/// tier is never carried, the standard tier is pinned where the model has a tier menu, and a
/// model whose menu lacks the standard tier is never a route.
#[test]
fn a_fast_route_always_runs_on_the_standard_service_tier() {
    let cat = catalog();
    let allow = BotFastRoutingConfig {
        allow_effort_downgrade: true,
        ..on()
    };
    for tier in ["priority", "fast", "flex", "default"] {
        let primary = with_tier(sel("claude", "claude-opus-5", Some("high")), tier);
        let sibling = resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat)
            .expect("a sibling route");
        assert_eq!(sibling.kind, FastRouteKind::SiblingModel);
        assert_eq!(
            tiers_of(&sibling),
            [standard().value.clone()],
            "sibling from {tier}"
        );
        let own = [model("claude-opus-5", 200_000)];
        let lowered = resolve_fast_route(&allow, &quick("thanks"), &primary, &codex(), &own)
            .expect("an effort route");
        assert_eq!(lowered.kind, FastRouteKind::EffortDowngrade);
        assert_eq!(
            tiers_of(&lowered),
            [standard().value.clone()],
            "effort from {tier}"
        );
    }

    // A tier menu without the standard tier: neither the sibling nor the effort route exists.
    let mut priority_only = model("claude-haiku-4", 200_000);
    priority_only.options[1].choices = Some(vec!["priority".into()]);
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let cat = [model("claude-opus-5", 200_000), priority_only.clone()];
    assert!(resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat).is_none());
    let own_priority_only = CatalogModel {
        slug: "claude-opus-5".into(),
        ..priority_only
    };
    assert!(
        resolve_fast_route(
            &allow,
            &quick("thanks"),
            &primary,
            &codex(),
            &[own_priority_only]
        )
        .is_none()
    );

    // No tier menu at all: no tier is sent.
    let mut plain = model("claude-haiku-4", 200_000);
    plain.options.truncate(1);
    let primary = with_tier(sel("claude", "claude-opus-5", Some("high")), "priority");
    let cat = [model("claude-opus-5", 200_000), plain];
    let route = resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat).unwrap();
    assert!(tiers_of(&route).is_empty());
}

/// A thread without an enabled opt-in (every coding thread today) keeps its own selection,
/// including its tier, whatever the message and the catalog say.
#[test]
fn without_an_enabled_opt_in_nothing_routes() {
    let primary = with_tier(sel("claude", "claude-opus-5", Some("high")), "default");
    let cat = catalog();
    let off = BotFastRoutingConfig {
        enabled: false,
        fast_model: Some("claude-haiku-4".into()),
        allow_effort_downgrade: true,
    };
    for text in ["thanks", "hi", "ok", "?"] {
        assert!(resolve_fast_route(&off, &quick(text), &primary, &codex(), &cat).is_none());
        assert!(
            resolve_fast_route(
                &BotFastRoutingConfig::default(),
                &quick(text),
                &primary,
                &codex(),
                &cat
            )
            .is_none()
        );
    }
}

fn fast_switch(on: bool) -> ProviderOptionSelection {
    ProviderOptionSelection {
        id: FAST_MODE_OPTION_ID.into(),
        value: ProviderOptionSelectionValue::Flag(on),
    }
}

fn switchable(slug: &str, tier_menu: bool) -> CatalogModel {
    let mut m = model(slug, 200_000);
    if !tier_menu {
        m.options.retain(|o| o.id != SERVICE_TIER_OPTION_ID);
    }
    m.options.push(CatalogOption {
        id: FAST_MODE_OPTION_ID.into(),
        choices: None,
    });
    m
}

/// The `fastMode` switch is billing too (Codex reads `true` as the `fast` tier): a primary's
/// `fastMode: true` never reaches a routed turn, with or without a tier menu, and a model
/// offering the switch gets it pinned off.
#[test]
fn a_fast_route_never_carries_fast_mode() {
    let allow = BotFastRoutingConfig {
        allow_effort_downgrade: true,
        ..on()
    };
    for tier_menu in [true, false] {
        let mut primary = sel("claude", "claude-opus-5", Some("high"));
        let options = primary.options.get_or_insert_with(Vec::new);
        options.retain(|o| o.id != SERVICE_TIER_OPTION_ID);
        options.push(fast_switch(true));
        let cat = [
            switchable("claude-opus-5", tier_menu),
            switchable("claude-haiku-4", tier_menu),
        ];
        for (config, kind) in [
            (on(), FastRouteKind::SiblingModel),
            (allow.clone(), FastRouteKind::EffortDowngrade),
        ] {
            let cat: Vec<_> = if kind == FastRouteKind::EffortDowngrade {
                cat[..1].to_vec()
            } else {
                cat.to_vec()
            };
            let route = resolve_fast_route(&config, &quick("thanks"), &primary, &codex(), &cat)
                .expect("a route");
            assert_eq!(route.kind, kind);
            let options = route.selection.options.clone().unwrap_or_default();
            assert!(
                !options.contains(&fast_switch(true)),
                "{kind:?} {options:?}"
            );
            assert!(
                options.contains(&fast_switch(false)),
                "{kind:?} {options:?}"
            );
            assert_eq!(
                tiers_of(&route),
                if tier_menu {
                    vec![standard().value.clone()]
                } else {
                    vec![]
                },
                "{kind:?} tier_menu={tier_menu}"
            );
        }
        // A sibling without the switch gets no fastMode at all.
        let mut plain = model("claude-haiku-4", 200_000);
        if !tier_menu {
            plain.options.retain(|o| o.id != SERVICE_TIER_OPTION_ID);
        }
        let route = resolve_fast_route(
            &on(),
            &quick("thanks"),
            &primary,
            &codex(),
            &[switchable("claude-opus-5", tier_menu), plain],
        )
        .unwrap();
        assert!(
            route
                .selection
                .options
                .iter()
                .flatten()
                .all(|o| o.id != FAST_MODE_OPTION_ID)
        );
    }
    // A fastMode that is a menu, not a plain switch, is never routed to.
    let mut odd = model("claude-haiku-4", 200_000);
    odd.options.push(CatalogOption {
        id: FAST_MODE_OPTION_ID.into(),
        choices: Some(vec!["on".into()]),
    });
    let primary = sel("claude", "claude-opus-5", Some("high"));
    let cat = [model("claude-opus-5", 200_000), odd];
    assert!(resolve_fast_route(&on(), &quick("thanks"), &primary, &codex(), &cat).is_none());
}
