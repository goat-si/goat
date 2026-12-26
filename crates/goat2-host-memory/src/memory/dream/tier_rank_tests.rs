//! Tier 1 `Auto` model ranking: non-chat filtering, context-window floor, input-cost ordering and
//! the lightweight keyword fallback, with the fail-closed consent / isolation checks unchanged.

use super::*;

fn model(id: &str) -> DreamModelDescriptor {
    DreamModelDescriptor {
        id: id.to_owned(),
        ..DreamModelDescriptor::default()
    }
}

fn priced(id: &str, micros: u64, ctx: Option<u64>) -> DreamModelDescriptor {
    DreamModelDescriptor {
        id: id.to_owned(),
        input_cost_micros_per_mtok: Some(micros),
        context_window_tokens: ctx,
        ..DreamModelDescriptor::default()
    }
}

fn provider(id: &str, models: Vec<DreamModelDescriptor>) -> DreamProviderCandidate {
    DreamProviderCandidate {
        provider_instance_id: id.to_owned(),
        driver_kind: "claudeAgent".to_owned(),
        authenticated: true,
        ready: true,
        supports_tool_disabled_isolation: true,
        supports_agentic_sandbox: true,
        models,
    }
}

fn consent(ids: &[&str]) -> DreamModelConsentConfig {
    DreamModelConsentConfig {
        authorized_providers: ids.iter().map(|s| (*s).to_owned()).collect(),
        revoked_providers: std::iter::once("*".to_owned()).collect(),
        ..DreamModelConsentConfig::default()
    }
}

/// A ready, authenticated provider entry as the host's provider list reports it.
fn entry_json(id: &str, driver: &str, models: &[&str]) -> serde_json::Value {
    let capabilities: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
        ))
        .expect("capabilities fixture"),
    )
    .expect("capabilities json");
    let models: Vec<serde_json::Value> = models
        .iter()
        .map(|m| serde_json::json!({ "slug": m, "name": m, "isCustom": false, "capabilities": null }))
        .collect();
    serde_json::json!({
        "instanceId": id,
        "driver": driver,
        "enabled": true,
        "capabilities": capabilities,
        "probe": {
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated" },
            "models": models, "checkedAt": "2026-12-09T00:00:00Z"
        },
        "config": [],
        "environment": []
    })
}

fn chosen(res: &DreamModelResolution) -> (String, String, String) {
    match &res.tier {
        DreamExecutionTier::Tier1AutoProvider {
            provider_instance_id,
            model_id,
            selection_reason,
            ..
        } => (
            provider_instance_id.clone(),
            model_id.clone(),
            selection_reason.clone(),
        ),
        other => panic!("expected Tier 1, got {other:?} ({:?})", res.fallback_reason),
    }
}

#[test]
fn red_first_lightweight_keywords_match_whole_tokens_only() {
    for id in [
        "gemini-2.5-pro",
        "gemini-3-pro-preview",
        "minimax-m2",
        "claude-sonnet-4-5",
    ] {
        assert!(!is_lightweight_model_id(id), "{id} must not be lightweight");
    }
    for id in [
        "gpt-4o-mini",
        "gemini-2.0-flash-lite",
        "claude-haiku-4-5",
        "gpt-3.5-turbo",
        "grok-4-fast",
        "model-highspeed",
        "o4-mini",
    ] {
        assert!(is_lightweight_model_id(id), "{id} must be lightweight");
    }
}

#[test]
fn red_first_auto_skips_non_chat_model_ids() {
    let pool = vec![provider(
        "p1",
        vec![
            model("text-embedding-3-small"),
            model("gpt-4o-mini-tts"),
            model("whisper-1"),
            model("whisperlarge-v3"),
            model("gpt-4o-mini-transcribe"),
            model("gpt-image-1"),
            model("omni-moderation-latest"),
            model("rerank-lite-1"),
            model("gpt-4o-audio-preview"),
            model("audioonly-mini"),
            model("text-to-speech-fast"),
            model("chat-large"),
        ],
    )];
    let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
    assert_eq!(chosen(&res).1, "chat-large");
}

#[test]
fn red_first_auto_falls_back_to_tier0_when_only_non_chat_models_exist() {
    let pool = vec![provider(
        "p1",
        vec![model("text-embedding-3-small"), model("whisper-1")],
    )];
    let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
    assert_eq!(res.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        res.fallback_reason.as_deref(),
        Some("no_eligible_model_in_authorized_pool")
    );
}

#[test]
fn red_first_active_non_chat_model_is_never_reused() {
    let pool = vec![
        provider("active", Vec::new()),
        provider("other", vec![model("chat-pro")]),
    ];
    let hint = DreamActiveProviderHint {
        provider_instance_id: "active".to_owned(),
        model_id: Some("text-embedding-3-large".to_owned()),
    };
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["active", "other"]),
        &pool,
        Some(&hint),
    );
    assert_eq!(chosen(&res).0, "other");
}

#[test]
fn chat_models_stay_eligible() {
    for id in [
        "gpt-4o",
        "gemini-2.5-flash",
        "claude-haiku-4-5",
        "llama-3.2-90b-vision-instruct",
        "pixtral-large-latest",
        "mistral-small-latest",
        "grok-4-fast",
        "deepseek-chat",
    ] {
        let pool = vec![provider("p1", vec![model(id)])];
        let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
        assert_eq!(chosen(&res).1, id, "{id} must stay eligible");
    }
}

#[test]
fn fail_closed_checks_still_win_over_cost_and_keywords() {
    // The only lightweight chat model sits on an unauthorized provider and on a provider without
    // tool isolation; neither may be chosen.
    let mut not_isolated = provider("iso-off", vec![model("chat-mini")]);
    not_isolated.supports_tool_disabled_isolation = false;
    let pool = vec![
        provider("unauthorized", vec![model("chat-mini")]),
        not_isolated,
        provider("authorized", vec![model("chat-pro")]),
    ];
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["authorized", "iso-off"]),
        &pool,
        None,
    );
    assert_eq!(chosen(&res).0, "authorized");
    let none = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&[]), &pool, None);
    assert_eq!(none.tier, DreamExecutionTier::Tier0Deterministic);
}

#[test]
fn red_first_auto_requires_known_context_window_of_128k() {
    let small = DreamModelDescriptor {
        id: "chat-mini".to_owned(),
        context_window_tokens: Some(32_768),
        ..DreamModelDescriptor::default()
    };
    let big = DreamModelDescriptor {
        id: "chat-pro".to_owned(),
        context_window_tokens: Some(200_000),
        ..DreamModelDescriptor::default()
    };
    let exact = DreamModelDescriptor {
        id: "chat-edge".to_owned(),
        context_window_tokens: Some(DREAM_TIER1_MIN_CONTEXT_TOKENS),
        ..DreamModelDescriptor::default()
    };
    let pool = vec![provider("p1", vec![small.clone(), big])];
    let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
    assert_eq!(chosen(&res).1, "chat-pro", "known 32k window is too small");
    assert!(is_tier1_eligible_model(&exact));
    assert!(is_tier1_eligible_model(&model("unknown-window-chat")));
    let only_small = vec![provider("p1", vec![small])];
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["p1"]),
        &only_small,
        None,
    );
    assert_eq!(res.tier, DreamExecutionTier::Tier0Deterministic);
}

#[test]
fn red_first_auto_ranks_the_authorized_pool_by_lowest_input_cost() {
    let pool = vec![
        provider(
            "a",
            vec![priced("alpha-pro", 3_000_000, None), model("alpha-mini")],
        ),
        provider("b", vec![priced("beta-large", 250_000, Some(400_000))]),
        provider("c", vec![priced("gamma-cheap-embedding", 10_000, None)]),
    ];
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["a", "b", "c"]),
        &pool,
        None,
    );
    assert_eq!(
        chosen(&res),
        (
            "b".to_owned(),
            "beta-large".to_owned(),
            "authorized_pool_lowest_cost".to_owned()
        ),
        "a known price beats keywords; non-chat models never win on price"
    );
}

#[test]
fn red_first_keyword_fallback_applies_when_no_price_is_known() {
    let pool = vec![
        provider("a", vec![model("alpha-pro")]),
        provider("b", vec![model("beta-large"), model("beta-flash")]),
    ];
    let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["a", "b"]), &pool, None);
    assert_eq!(
        chosen(&res),
        (
            "b".to_owned(),
            "beta-flash".to_owned(),
            "authorized_pool_lightweight".to_owned()
        )
    );
}

#[test]
fn red_first_active_provider_prefers_its_cheapest_eligible_model() {
    let pool = vec![
        provider(
            "active",
            vec![
                priced("a-mini", 1_000_000, Some(32_000)),
                priced("a-plus", 400_000, Some(200_000)),
                priced("a-max", 15_000_000, Some(200_000)),
            ],
        ),
        provider("other", vec![priced("o-cheap", 50_000, None)]),
    ];
    let hint = DreamActiveProviderHint {
        provider_instance_id: "active".to_owned(),
        model_id: Some("a-max".to_owned()),
    };
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["active", "other"]),
        &pool,
        Some(&hint),
    );
    assert_eq!(
        chosen(&res),
        (
            "active".to_owned(),
            "a-plus".to_owned(),
            "active_provider_lowest_cost".to_owned()
        )
    );
}

#[test]
fn pinned_policy_is_unchanged_by_ranking() {
    let pool = vec![provider(
        "p1",
        vec![priced("cheap-chat", 1, None), model("chosen-by-user")],
    )];
    let res = resolve_dream_model(
        &DreamModelPolicy::Pinned {
            provider_instance_id: "p1".to_owned(),
            model_id: "chosen-by-user".to_owned(),
        },
        &consent(&["p1"]),
        &pool,
        None,
    );
    assert_eq!(
        res.tier,
        DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id: "p1".to_owned(),
            model_id: "chosen-by-user".to_owned(),
        }
    );
}

#[test]
fn host_metadata_reaches_candidates_and_isolation_stays_driver_gated() {
    let entries: Vec<goat2_contracts::ServerProviderEntry> =
        serde_json::from_value(serde_json::json!([
            entry_json(
                "claude-main",
                "claudeAgent",
                &["claude-haiku-4-5", "text-embedding-3-small"]
            ),
            entry_json("codex-main", "codex", &["gpt-5-mini"]),
        ]))
        .expect("provider entries parse");
    let candidates = dream_candidates_with_metadata(&entries, |slug| match slug {
        "claude-haiku-4-5" => (Some(1.0), Some(200_000)),
        "text-embedding-3-small" => (Some(f64::NAN), None),
        _ => (None, None),
    });
    let claude = &candidates[0];
    assert!(claude.supports_tool_disabled_isolation);
    assert_eq!(claude.models[0].input_cost_micros_per_mtok, Some(1_000_000));
    assert_eq!(claude.models[0].context_window_tokens, Some(200_000));
    assert_eq!(
        claude.models[1].input_cost_micros_per_mtok, None,
        "an invalid price is unknown"
    );
    assert!(
        !candidates[1].supports_tool_disabled_isolation,
        "codex stays fail-closed"
    );
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["claude-main", "codex-main"]),
        &candidates,
        None,
    );
    assert_eq!(chosen(&res).1, "claude-haiku-4-5");
}

#[tokio::test(start_paused = true)]
async fn live_fallback_awaits_antigravity_publication_and_ignores_manifest_only_claude_models() {
    use goat2_contracts::{CatalogFreshness, ServerProviderEntry, ServerProviderState};
    let mut agy: ServerProviderEntry =
        serde_json::from_value(entry_json("antigravity", "antigravity", &["account-model"]))
            .unwrap();
    agy.probe.status = ServerProviderState::Warning;
    let (tx, rx) = watch::channel(Some(vec![agy.clone()]));
    let mut pending = Box::pin(await_memory_inventory(rx));
    assert!(futures_util::poll!(&mut pending).is_pending());
    agy.probe.status = ServerProviderState::Ready;
    agy.probe.checked_at = Utc::now().to_rfc3339();
    agy.probe.catalog_fetched_at = Some(agy.probe.checked_at.clone());
    agy.probe.catalog_freshness = Some(CatalogFreshness::Cached);
    tx.send_replace(Some(vec![agy.clone()]));
    assert!(futures_util::poll!(&mut pending).is_pending());
    agy.probe.catalog_freshness = Some(CatalogFreshness::Live);
    tx.send_replace(Some(vec![agy]));
    assert!(futures_util::poll!(&mut pending).is_ready());
    let mut claude: ServerProviderEntry = serde_json::from_value(entry_json(
        "claudeAgent",
        "claudeAgent",
        &["claude-haiku-5-5", "live-chat"],
    ))
    .unwrap();
    claude.probe.checked_at = Utc::now().to_rfc3339();
    claude.probe.catalog_fetched_at = Some(claude.probe.checked_at.clone());
    claude.probe.models[1].supports_text_generation = Some(true);
    let rows = memory_inventory(Some(vec![claude]));
    assert_eq!(rows[0].probe.models.len(), 1);
    assert_eq!(rows[0].probe.models[0].slug, "live-chat");
}

#[test]
fn live_fallback_concurrent_append_rearms_third_stall() {
    let dir = tempfile::tempdir().unwrap();
    let store = DreamCursorStore::new(dir.path().to_owned());
    let mut cursor = DreamCursor::default();
    for _ in 0..2 {
        cursor.record_run_progress(Utc::now(), 0, true, true, None, None);
    }
    store.save(&cursor).unwrap();
    store.record_completed_session().unwrap();
    cursor.record_run_progress(Utc::now(), 0, true, true, None, None);
    let committed = commit_cursor_snapshot(&store, &cursor, 0).unwrap();
    assert!(committed.backlog_remaining);
    assert!(committed.should_auto_dream(Utc::now() + chrono::Duration::days(2), true, 86400, 5));
}

#[tokio::test(start_paused = true)]
async fn p1_2_pinned_antigravity_awaits_live_catalog_even_when_codex_already_fresh() {
    use goat2_contracts::{CatalogFreshness, ServerProviderEntry, ServerProviderState};

    let now = Utc::now().to_rfc3339();
    let mut codex: ServerProviderEntry =
        serde_json::from_value(entry_json("codex", "codex", &["gpt-6-luna"])).unwrap();
    codex.probe.status = ServerProviderState::Ready;
    codex.probe.checked_at = now.clone();
    codex.probe.catalog_fetched_at = Some(now.clone());
    codex.probe.catalog_freshness = Some(CatalogFreshness::Live);

    let mut agy: ServerProviderEntry = serde_json::from_value(entry_json(
        "antigravity",
        "antigravity",
        &["gemini-4-hydrogen"],
    ))
    .unwrap();
    agy.probe.status = ServerProviderState::Warning;

    let (tx, rx) = watch::channel(Some(vec![codex.clone(), agy.clone()]));
    assert!(
        !memory_probes_current(&[codex.clone(), agy.clone()]),
        "memory_probes_current must be false while antigravity is still settling (Warning)"
    );
    let mut pending = Box::pin(await_memory_inventory(rx));
    assert!(
        futures_util::poll!(&mut pending).is_pending(),
        "await_memory_inventory must NOT short-circuit on codex while antigravity is still Warning"
    );

    agy.probe.status = ServerProviderState::Ready;
    agy.probe.checked_at = now.clone();
    agy.probe.catalog_fetched_at = Some(now);
    agy.probe.catalog_freshness = Some(CatalogFreshness::Cached);
    tx.send_replace(Some(vec![codex.clone(), agy.clone()]));
    assert!(
        futures_util::poll!(&mut pending).is_pending(),
        "await_memory_inventory must keep waiting while antigravity catalog is Cached"
    );

    agy.probe.catalog_freshness = Some(CatalogFreshness::Live);
    tx.send_replace(Some(vec![codex.clone(), agy.clone()]));
    assert!(
        futures_util::poll!(&mut pending).is_ready(),
        "await_memory_inventory must complete once antigravity publishes Live catalog"
    );
    assert!(memory_probes_current(&[codex, agy]));
}

#[tokio::test(start_paused = true)]
async fn p1_2_pinned_and_auto_inventory_edge_cases_error_unauth_and_dynamic_5s_cap() {
    use goat2_contracts::{
        CatalogFreshness, ServerProviderAuthStatus, ServerProviderEntry, ServerProviderState,
    };

    let now = Utc::now().to_rfc3339();
    let mut codex: ServerProviderEntry =
        serde_json::from_value(entry_json("codex", "codex", &["gpt-6-luna"])).unwrap();
    codex.probe.status = ServerProviderState::Ready;
    codex.probe.checked_at = now.clone();
    codex.probe.catalog_fetched_at = Some(now.clone());
    codex.probe.catalog_freshness = Some(CatalogFreshness::Live);

    // 1. Pinned antigravity waits for live catalog even while codex is fresh, and settles immediately
    //    when antigravity transitions to Error (even with stale Cached freshness) or Unauthenticated.
    let mut agy: ServerProviderEntry = serde_json::from_value(entry_json(
        "antigravity",
        "antigravity",
        &["gemini-4-hydrogen"],
    ))
    .unwrap();
    agy.probe.status = ServerProviderState::Warning;
    assert!(!memory_probes_current_for(
        &[codex.clone(), agy.clone()],
        Some("antigravity")
    ));
    assert!(
        memory_probes_current_for(&[codex.clone(), agy.clone()], Some("codex")),
        "pinning already-fresh codex must not wait on unrelated antigravity"
    );
    let (tx, rx) = watch::channel(Some(vec![codex.clone(), agy.clone()]));
    let mut pinned_wait = Box::pin(await_memory_inventory_for(rx, Some("antigravity")));
    assert!(futures_util::poll!(&mut pinned_wait).is_pending());
    agy.probe.status = ServerProviderState::Error;
    agy.probe.catalog_freshness = Some(CatalogFreshness::Cached);
    tx.send_replace(Some(vec![codex.clone(), agy.clone()]));
    assert!(
        futures_util::poll!(&mut pinned_wait).is_ready(),
        "Error + Cached must settle immediately and never stall"
    );

    // 2. Unauthenticated antigravity settles immediately.
    agy.probe.status = ServerProviderState::Warning;
    agy.probe.auth.status = ServerProviderAuthStatus::Unauthenticated;
    let (_tx2, rx2) = watch::channel(Some(vec![codex.clone(), agy.clone()]));
    let mut unauth_wait = Box::pin(await_memory_inventory_for(rx2, Some("antigravity")));
    assert!(futures_util::poll!(&mut unauth_wait).is_ready());

    // 3. Auto mode (pinned = None): if codex publishes fresh mid-wait while antigravity remains
    //    stuck in Warning, Auto mode dynamically caps the remaining wait to 5s (not 20s).
    let mut agy_warn: ServerProviderEntry = serde_json::from_value(entry_json(
        "antigravity",
        "antigravity",
        &["gemini-4-hydrogen"],
    ))
    .unwrap();
    agy_warn.probe.status = ServerProviderState::Warning;
    let (tx3, rx3) = watch::channel(Some(vec![agy_warn.clone()]));
    let mut auto_wait = Box::pin(await_memory_inventory_for(rx3, None));
    assert!(futures_util::poll!(&mut auto_wait).is_pending());
    // Codex arrives fresh after 1s -> remaining wait capped to 5s from now (total 6s < 20s).
    tokio::time::advance(Duration::from_secs(1)).await;
    tx3.send_replace(Some(vec![codex, agy_warn]));
    assert!(futures_util::poll!(&mut auto_wait).is_pending());
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(
        futures_util::poll!(&mut auto_wait).is_ready(),
        "Auto mode must cap remaining wait to 5s once another provider publishes fresh"
    );
}
