//! Tier 1 `Auto` model ranking: non-chat filtering, context-window floor, input-cost ordering,
//! lightweight keyword fallback, fail-closed consent/isolation checks, and live catalog settling.

use goat2_contracts::{CatalogFreshness, ServerProviderAuthStatus, ServerProviderState};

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

fn auto_resolve(
    ids: &[&str],
    pool: &[DreamProviderCandidate],
    hint: Option<&DreamActiveProviderHint>,
) -> DreamModelResolution {
    resolve_dream_model(&DreamModelPolicy::Auto, &consent(ids), pool, hint)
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

fn auto_pick(
    ids: &[&str],
    pool: &[DreamProviderCandidate],
    hint: Option<&DreamActiveProviderHint>,
) -> (String, String, String) {
    chosen(&auto_resolve(ids, pool, hint))
}

fn entry_json(id: &str, driver: &str, models: &[&str]) -> serde_json::Value {
    let caps: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
        ))
        .expect("capabilities fixture"),
    )
    .expect("capabilities json");
    let models: Vec<_> = models
        .iter()
        .map(|m| serde_json::json!({ "slug": m, "name": m, "isCustom": false, "capabilities": null }))
        .collect();
    serde_json::json!({
        "instanceId": id, "driver": driver, "enabled": true, "capabilities": caps,
        "probe": {
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated" }, "models": models, "checkedAt": "2026-12-09T00:00:00Z"
        },
        "config": [], "environment": []
    })
}

fn probe_entry(
    id: &str,
    driver: &str,
    models: &[&str],
    state: ServerProviderState,
    freshness: Option<CatalogFreshness>,
    now: Option<&str>,
) -> goat2_contracts::ServerProviderEntry {
    let mut e: goat2_contracts::ServerProviderEntry =
        serde_json::from_value(entry_json(id, driver, models)).unwrap();
    e.probe.status = state;
    if let Some(ts) = now {
        e.probe.checked_at = ts.to_owned();
        e.probe.catalog_fetched_at = Some(ts.to_owned());
    }
    e.probe.catalog_freshness = freshness;
    e
}

#[test]
fn red_first_lightweight_keywords_match_whole_tokens_only() {
    for id in [
        "gemini-2.5-pro",
        "gemini-3-pro-preview",
        "minimax-m2",
        "claude-sonnet-4-5",
    ] {
        assert!(!is_lightweight_model_id(id), "{id}");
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
        assert!(is_lightweight_model_id(id), "{id}");
    }
}

#[test]
fn auto_filters_non_chat_models_and_keeps_chat_models_eligible() {
    let non_chat = [
        "text-embedding-3-small",
        "gpt-4o-mini-tts",
        "whisper-1",
        "whisperlarge-v3",
        "gpt-4o-mini-transcribe",
        "gpt-image-1",
        "omni-moderation-latest",
        "rerank-lite-1",
        "gpt-4o-audio-preview",
        "audioonly-mini",
        "text-to-speech-fast",
        "chat-large",
    ];
    let pool = vec![provider("p1", non_chat.into_iter().map(model).collect())];
    assert_eq!(auto_pick(&["p1"], &pool, None).1, "chat-large");

    // Falls back to Tier 0 when only non-chat models exist.
    let only_nc = vec![provider(
        "p1",
        vec![model("text-embedding-3-small"), model("whisper-1")],
    )];
    let res = auto_resolve(&["p1"], &only_nc, None);
    assert_eq!(res.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        res.fallback_reason.as_deref(),
        Some("no_eligible_model_in_authorized_pool")
    );

    // Active non-chat model is never reused.
    let active_pool = vec![
        provider("active", vec![]),
        provider("other", vec![model("chat-pro")]),
    ];
    let hint = DreamActiveProviderHint {
        provider_instance_id: "active".into(),
        model_id: Some("text-embedding-3-large".into()),
    };
    assert_eq!(
        auto_pick(&["active", "other"], &active_pool, Some(&hint)).0,
        "other"
    );

    // Chat models stay eligible.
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
        assert_eq!(auto_pick(&["p1"], &pool, None).1, id);
    }
}

#[test]
fn fail_closed_checks_still_win_over_cost_and_keywords() {
    let mut not_iso = provider("iso-off", vec![model("chat-mini")]);
    not_iso.supports_tool_disabled_isolation = false;
    let pool = vec![
        provider("unauthorized", vec![model("chat-mini")]),
        not_iso,
        provider("authorized", vec![model("chat-pro")]),
    ];
    assert_eq!(
        auto_pick(&["authorized", "iso-off"], &pool, None).0,
        "authorized"
    );
    assert_eq!(
        auto_resolve(&[], &pool, None).tier,
        DreamExecutionTier::Tier0Deterministic
    );
}

#[test]
fn red_first_auto_requires_known_context_window_of_128k() {
    let mut small = model("chat-mini");
    small.context_window_tokens = Some(32_768);
    let mut big = model("chat-pro");
    big.context_window_tokens = Some(200_000);
    let mut exact = model("chat-edge");
    exact.context_window_tokens = Some(DREAM_TIER1_MIN_CONTEXT_TOKENS);

    let pool = vec![provider("p1", vec![small.clone(), big])];
    assert_eq!(auto_pick(&["p1"], &pool, None).1, "chat-pro");
    assert!(is_tier1_eligible_model(&exact));
    assert!(is_tier1_eligible_model(&model("unknown-window-chat")));
    let only_small = vec![provider("p1", vec![small])];
    assert_eq!(
        auto_resolve(&["p1"], &only_small, None).tier,
        DreamExecutionTier::Tier0Deterministic
    );
}

#[test]
fn auto_ranks_by_input_cost_keyword_fallback_active_provider_and_pinned() {
    // Lowest input cost beats keywords and skips non-chat.
    let cost_pool = vec![
        provider(
            "a",
            vec![priced("alpha-pro", 3_000_000, None), model("alpha-mini")],
        ),
        provider("b", vec![priced("beta-large", 250_000, Some(400_000))]),
        provider("c", vec![priced("gamma-cheap-embedding", 10_000, None)]),
    ];
    let pick = auto_pick(&["a", "b", "c"], &cost_pool, None);
    assert_eq!(
        pick,
        (
            "b".into(),
            "beta-large".into(),
            "authorized_pool_lowest_cost".into()
        )
    );

    // Keyword fallback when no price is known.
    let kw_pool = vec![
        provider("a", vec![model("alpha-pro")]),
        provider("b", vec![model("beta-large"), model("beta-flash")]),
    ];
    let pick = auto_pick(&["a", "b"], &kw_pool, None);
    assert_eq!(
        pick,
        (
            "b".into(),
            "beta-flash".into(),
            "authorized_pool_lightweight".into()
        )
    );

    // Active provider prefers its cheapest eligible model.
    let active_pool = vec![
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
        provider_instance_id: "active".into(),
        model_id: Some("a-max".into()),
    };
    let pick = auto_pick(&["active", "other"], &active_pool, Some(&hint));
    assert_eq!(
        pick,
        (
            "active".into(),
            "a-plus".into(),
            "active_provider_lowest_cost".into()
        )
    );

    // Pinned policy is unchanged by ranking.
    let pinned_pool = vec![provider(
        "p1",
        vec![priced("cheap-chat", 1, None), model("chosen-by-user")],
    )];
    let policy = DreamModelPolicy::Pinned {
        provider_instance_id: "p1".into(),
        model_id: "chosen-by-user".into(),
    };
    let res = resolve_dream_model(&policy, &consent(&["p1"]), &pinned_pool, None);
    assert_eq!(
        res.tier,
        DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id: "p1".into(),
            model_id: "chosen-by-user".into(),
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
        .unwrap();
    let cands = dream_candidates_with_metadata(&entries, |slug| match slug {
        "claude-haiku-4-5" => (Some(1.0), Some(200_000)),
        "text-embedding-3-small" => (Some(f64::NAN), None),
        _ => (None, None),
    });
    assert!(cands[0].supports_tool_disabled_isolation);
    assert_eq!(
        cands[0].models[0].input_cost_micros_per_mtok,
        Some(1_000_000)
    );
    assert_eq!(cands[0].models[0].context_window_tokens, Some(200_000));
    assert_eq!(cands[0].models[1].input_cost_micros_per_mtok, None);
    assert!(!cands[1].supports_tool_disabled_isolation);
    assert_eq!(
        auto_pick(&["claude-main", "codex-main"], &cands, None).1,
        "claude-haiku-4-5"
    );
}

#[tokio::test(start_paused = true)]
async fn live_fallback_awaits_antigravity_publication_and_ignores_manifest_only_claude_models() {
    let now = Utc::now().to_rfc3339();
    let mut agy = probe_entry(
        "antigravity",
        "antigravity",
        &["account-model"],
        ServerProviderState::Warning,
        None,
        None,
    );
    let (tx, rx) = watch::channel(Some(vec![agy.clone()]));
    let mut pending = Box::pin(await_memory_inventory(rx));
    assert!(futures_util::poll!(&mut pending).is_pending());
    agy = probe_entry(
        "antigravity",
        "antigravity",
        &["account-model"],
        ServerProviderState::Ready,
        Some(CatalogFreshness::Cached),
        Some(&now),
    );
    tx.send_replace(Some(vec![agy.clone()]));
    assert!(futures_util::poll!(&mut pending).is_pending());
    agy.probe.catalog_freshness = Some(CatalogFreshness::Live);
    tx.send_replace(Some(vec![agy]));
    assert!(futures_util::poll!(&mut pending).is_ready());

    let mut claude = probe_entry(
        "claudeAgent",
        "claudeAgent",
        &["claude-haiku-5-5", "live-chat"],
        ServerProviderState::Ready,
        None,
        Some(&now),
    );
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
async fn p1_2_pinned_and_auto_inventory_settling_and_dynamic_5s_cap() {
    let now = Utc::now().to_rfc3339();
    let codex = probe_entry(
        "codex",
        "codex",
        &["gpt-6-luna"],
        ServerProviderState::Ready,
        Some(CatalogFreshness::Live),
        Some(&now),
    );
    let agy_warn = || {
        probe_entry(
            "antigravity",
            "antigravity",
            &["gemini-4-hydrogen"],
            ServerProviderState::Warning,
            None,
            None,
        )
    };

    // 1. Waits for antigravity Live catalog even while codex is already fresh.
    let mut agy = agy_warn();
    let (tx, rx) = watch::channel(Some(vec![codex.clone(), agy.clone()]));
    assert!(!memory_probes_current(&[codex.clone(), agy.clone()]));
    let mut pending = Box::pin(await_memory_inventory(rx));
    assert!(futures_util::poll!(&mut pending).is_pending());
    agy = probe_entry(
        "antigravity",
        "antigravity",
        &["gemini-4-hydrogen"],
        ServerProviderState::Ready,
        Some(CatalogFreshness::Cached),
        Some(&now),
    );
    tx.send_replace(Some(vec![codex.clone(), agy.clone()]));
    assert!(futures_util::poll!(&mut pending).is_pending());
    agy.probe.catalog_freshness = Some(CatalogFreshness::Live);
    tx.send_replace(Some(vec![codex.clone(), agy.clone()]));
    assert!(futures_util::poll!(&mut pending).is_ready());
    assert!(memory_probes_current(&[codex.clone(), agy]));

    // 2. Pinned antigravity settles on Error+Cached or Unauthenticated; pinned codex does not wait.
    let mut agy2 = agy_warn();
    assert!(!memory_probes_current_for(
        &[codex.clone(), agy2.clone()],
        Some("antigravity")
    ));
    assert!(memory_probes_current_for(
        &[codex.clone(), agy2.clone()],
        Some("codex")
    ));
    let (tx2, rx2) = watch::channel(Some(vec![codex.clone(), agy2.clone()]));
    let mut pinned = Box::pin(await_memory_inventory_for(rx2, Some("antigravity")));
    assert!(futures_util::poll!(&mut pinned).is_pending());
    agy2.probe.status = ServerProviderState::Error;
    agy2.probe.catalog_freshness = Some(CatalogFreshness::Cached);
    tx2.send_replace(Some(vec![codex.clone(), agy2.clone()]));
    assert!(futures_util::poll!(&mut pinned).is_ready());

    agy2.probe.status = ServerProviderState::Warning;
    agy2.probe.auth.status = ServerProviderAuthStatus::Unauthenticated;
    let (_tx3, rx3) = watch::channel(Some(vec![codex.clone(), agy2]));
    let mut unauth = Box::pin(await_memory_inventory_for(rx3, Some("antigravity")));
    assert!(futures_util::poll!(&mut unauth).is_ready());

    // 3. Auto mode caps remaining wait to 5s once another provider publishes fresh.
    let agy_stuck = agy_warn();
    let (tx4, rx4) = watch::channel(Some(vec![agy_stuck.clone()]));
    let mut auto_wait = Box::pin(await_memory_inventory_for(rx4, None));
    assert!(futures_util::poll!(&mut auto_wait).is_pending());
    tokio::time::advance(Duration::from_secs(1)).await;
    tx4.send_replace(Some(vec![codex, agy_stuck]));
    assert!(futures_util::poll!(&mut auto_wait).is_pending());
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(futures_util::poll!(&mut auto_wait).is_ready());
}
