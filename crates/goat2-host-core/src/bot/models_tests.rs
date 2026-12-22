use super::*;

fn reconcile_test_host(
    dir: &std::path::Path,
    engines: &[(&str, crate::engine::fake::FakeEngine)],
) -> Host {
    use crate::engine::EngineFactory;
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let factories: std::collections::BTreeMap<String, std::sync::Arc<dyn EngineFactory>> = engines
        .iter()
        .map(|(name, engine)| {
            (
                (*name).to_owned(),
                std::sync::Arc::new(engine.clone()) as std::sync::Arc<dyn EngineFactory>,
            )
        })
        .collect();
    Host::open_with_factories(
        crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        std::sync::Arc::new(store),
        factories,
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn pause_at(
    key: String,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    crate::core::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            key,
            crate::core::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    (entered_rx, release_tx)
}

#[tokio::test]
async fn no_op_reconcile_does_not_wait_for_command_lock() {
    use crate::engine::fake::FakeEngine;
    let dir = tempfile::tempdir().unwrap();
    let host = reconcile_test_host(
        dir.path(),
        &[("codex", FakeEngine::new(Default::default()))],
    );
    let _held = host.inner.command_lock.lock("test").await;
    tokio::time::timeout(std::time::Duration::from_secs(1), reconcile_locked(&host))
        .await
        .expect("a no-op reconciliation must not acquire the command lock");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_reconcile_does_not_block_other_send_and_ignores_stale_decision() {
    use crate::api::WsHost;
    use crate::engine::fake::FakeEngine;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    let host = reconcile_test_host(
        dir.path(),
        &[
            ("codex", codex.clone()),
            ("claudeAgent", FakeEngine::new(Default::default())),
        ],
    );
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let bot = host.bots_snapshot().into_iter().next().unwrap();
    let tid = bot.session_thread_id.clone();
    // A started, idle bot thread: its provider switch goes through the thread's actor.
    let first: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"r", "clientRequestId":"bot-first", "threadId":tid, "text":"hi", "mode":"followup"
    }))
    .unwrap();
    host.command(first).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ran = host
                .store()
                .fold(&tid)
                .is_some_and(|fold| fold.counters.runs > 0);
            if ran && codex.active_turn(&tid).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bot turn finished");
    let old = bot.default_model_selection.clone();
    let desired = ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "test-model".into(),
        options: None,
    };
    super::super::registry::update_bot(&host, &bot.bot_id, |b| b.default_model_selection = desired)
        .unwrap();
    let other: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type":"start_thread", "reqId":"r", "clientRequestId":"other-start", "kind":"user", "modelSelection": old
    }))
    .unwrap();
    let other_id = host.command(other).await.unwrap().thread_id.unwrap();
    let (entered, release) = pause_at(format!("switch-pause:{tid}"));
    let worker_host = host.clone();
    let worker = tokio::spawn(async move { reconcile_locked(&worker_host).await });
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .unwrap()
        .unwrap();
    let other: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"r", "clientRequestId":"other-send", "threadId":other_id, "text":"hello", "mode":"followup"
    }))
    .unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(2), host.command(other)).await;
    // A later profile edit supersedes the queued reconciliation without being overwritten.
    super::super::registry::update_bot(&host, &bot.bot_id, |b| {
        b.default_model_selection = old.clone();
        b.name = "Edited".into();
    })
    .unwrap();
    let _ = release.send(());
    worker.await.unwrap();
    assert!(
        sent.expect("other thread send blocked by reconciliation")
            .is_ok()
    );
    let after = host.bot(&bot.bot_id).unwrap();
    assert_eq!(after.name, "Edited");
    assert_eq!(after.default_model_selection, old);
    assert_eq!(
        super::super::registry::thread_selection(&host.store().card(&tid).unwrap()),
        old
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconcile_preserves_newer_change_thread_pending_switch() {
    use crate::api::WsHost;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let host = reconcile_test_host(
        dir.path(),
        &[
            ("codex", codex.clone()),
            ("claudeAgent", FakeEngine::new(Default::default())),
            ("grok", FakeEngine::new(Default::default())),
        ],
    );
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let bot = host.bots_snapshot().into_iter().next().unwrap();
    let tid = bot.session_thread_id.clone();
    let send: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"r", "clientRequestId":"race-start", "threadId":tid, "text":"busy", "mode":"followup"
    }))
    .unwrap();
    host.command(send).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while codex.active_turn(&tid).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bot turn started");
    let b = ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "model-b".into(),
        options: None,
    };
    let c = ModelSelection {
        instance_id: "grok".into(),
        model: "model-c".into(),
        options: None,
    };
    let update: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type":"update_bot", "reqId":"r", "clientRequestId":"race-b", "botId":bot.bot_id, "defaultModelSelection":b
    }))
    .unwrap();
    host.command(update).await.unwrap();
    let (entered, release) = pause_at(format!("bot-profile-pause:{tid}"));
    let change: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type":"change_thread", "reqId":"r", "clientRequestId":"race-c", "threadId":tid, "modelSelection":c
    }))
    .unwrap();
    let changing_host = host.clone();
    let changing = tokio::spawn(async move { changing_host.command(change).await });
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .unwrap()
        .unwrap();
    let worker_host = host.clone();
    let mut worker = tokio::spawn(async move { reconcile_locked(&worker_host).await });
    // Unfenced, the pass completes now and restores B while C's profile write is paused.
    let _ = tokio::time::timeout(Duration::from_millis(500), &mut worker).await;
    let pending = super::super::registry::persisted_pending_deferred_switch(
        &host,
        &host.store().card(&tid).unwrap(),
    );
    let _ = release.send(());
    changing.await.unwrap().unwrap();
    if !worker.is_finished() {
        worker.await.unwrap();
    }
    assert_eq!(
        pending,
        Some(c.clone()),
        "reconciliation replaced the newer pending selection"
    );
    assert_eq!(host.bot(&bot.bot_id).unwrap().default_model_selection, c);
    assert!(codex.finish_turn(&tid, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.store().card(&tid).unwrap().engine.provider_instance_id != c.instance_id {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("newer switch applied after turn");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_reconcile_does_not_switch_after_shutdown_begins() {
    use crate::engine::fake::FakeEngine;
    use std::{sync::atomic::Ordering, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let host = reconcile_test_host(
        dir.path(),
        &[
            ("codex", FakeEngine::new(Default::default())),
            ("claudeAgent", FakeEngine::new(Default::default())),
        ],
    );
    host.start(&[]).await.unwrap();
    // Keep the startup pass from racing the message under test.
    let _reconcile = host.inner.bot.reconcile_pass().await;
    let bot = host.bots_snapshot().into_iter().next().unwrap();
    let tid = bot.session_thread_id.clone();
    let original = super::super::registry::thread_selection(&host.store().card(&tid).unwrap());
    let desired = ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "test-model".into(),
        options: None,
    };
    super::super::registry::update_bot(&host, &bot.bot_id, |b| {
        b.default_model_selection = desired.clone()
    })
    .unwrap();
    let (entered, release) = pause_at(format!("switch-pause:{tid}"));
    let (reply, result) = tokio::sync::oneshot::channel();
    assert!(host.send(
        &tid,
        crate::core::actor::Msg::ReconcileBotProvider {
            bot_id: bot.bot_id,
            selection: desired.clone(),
            expected_profile: desired,
            expected: original.clone(),
            reply,
        }
    ));
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .unwrap()
        .unwrap();
    host.inner
        .engine_lifecycle
        .shutting_down
        .store(true, Ordering::SeqCst);
    let _ = release.send(());
    tokio::time::timeout(Duration::from_secs(10), result)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        super::super::registry::thread_selection(&host.store().card(&tid).unwrap()),
        original
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconcile_does_not_switch_once_shutdown_begins() {
    use crate::engine::fake::FakeEngine;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let host = reconcile_test_host(
        dir.path(),
        &[
            ("codex", FakeEngine::new(Default::default())),
            ("claudeAgent", FakeEngine::new(Default::default())),
        ],
    );
    host.start(&[]).await.unwrap();
    let bot = host.bots_snapshot().into_iter().next().unwrap();
    let original = super::super::registry::thread_selection(
        &host.store().card(&bot.session_thread_id).unwrap(),
    );
    super::super::registry::update_bot(&host, &bot.bot_id, |b| {
        b.default_model_selection = ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "test-model".into(),
            options: None,
        }
    })
    .unwrap();
    host.inner
        .engine_lifecycle
        .shutting_down
        .store(true, Ordering::SeqCst);
    reconcile_locked(&host).await;
    assert_eq!(
        super::super::registry::thread_selection(
            &host.store().card(&bot.session_thread_id).unwrap()
        ),
        original
    );
    host.shutdown().await;
}

fn m(slug: &str, default: bool) -> ServerProviderModel {
    serde_json::from_value(serde_json::json!({
        "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "isDefault": default, "capabilities": null
    }))
    .unwrap()
}

#[test]
fn resolves_like_v1_then_by_same_or_newer_family() {
    let catalog = vec![
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
        m("gpt-6.1-astra", false),
    ];
    assert_eq!(
        resolve(&catalog, "codex", "gpt-6.1-terra").as_deref(),
        Some("gpt-6.1-terra")
    );
    assert_eq!(
        resolve(&catalog, "codex", "GPT-6.2-ASTRA").as_deref(),
        Some("gpt-6.2-astra"),
        "by name"
    );
    assert_eq!(
        resolve(&catalog, "codex", "gpt-6-astra").as_deref(),
        Some("gpt-6.2-astra"),
        "newest of the family"
    );
    // No silent substitution: an unrelated model resolves to nothing (the catalog default is
    // only offered to an unstarted host-picked bot, see resolve_selection).
    assert_eq!(
        resolve(&catalog, "codex", "gpt-5.5"),
        None,
        "no catalog default"
    );
    assert_eq!(
        resolve(&[], "codex", "gpt-6-astra"),
        None,
        "no catalog: keep, shown unavailable"
    );
    let cursor = vec![m("composer-2", false), m("claude-opus-4-6", true)];
    assert_eq!(
        resolve(&cursor, "cursor", "composer").as_deref(),
        Some("composer-2"),
        "v1 Cursor alias"
    );
    let aliased = vec![m("gpt-5.4", false)];
    assert_eq!(
        resolve(&aliased, "codex", "gpt-5-codex").as_deref(),
        Some("gpt-5.4"),
        "v1 static alias"
    );
}

#[test]
fn families() {
    assert_eq!(family("gpt-6.2-astra"), ("gpt-astra".into(), vec![6, 2]));
    assert_eq!(
        family("gpt-5.3-codex-spark"),
        ("gpt-codex-spark".into(), vec![5, 3])
    );
    assert_eq!(family("composer"), ("composer".into(), vec![]));
}

fn sel(instance: &str, model: &str, options: &[(&str, &str)]) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: model.into(),
        options: (!options.is_empty()).then(|| {
            options
                .iter()
                .map(|(id, value)| ProviderOptionSelection {
                    id: (*id).into(),
                    value: ProviderOptionSelectionValue::Text((*value).into()),
                })
                .collect()
        }),
    }
}

/// A catalog model whose `reasoningEffort` offers only low / medium / high.
fn m_effort(slug: &str, default: bool) -> ServerProviderModel {
    serde_json::from_value(serde_json::json!({
        "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "isDefault": default,
        "capabilities": { "optionDescriptors": [{
            "type": "select", "id": "reasoningEffort", "label": "Reasoning", "role": "reasoning",
            "options": [{"id": "low", "label": "Low"}, {"id": "medium", "label": "Medium"}, {"id": "high", "label": "High"}]
        }] }
    }))
    .unwrap()
}

#[test]
fn same_family_never_resolves_to_an_older_version() {
    let catalog = vec![m("gpt-6.1-terra", true), m("gpt-6.2-astra", false)];
    assert_eq!(same_family(&catalog, "gpt-6.3-astra"), None);
    assert_eq!(resolve(&catalog, "codex", "gpt-6.3-astra"), None);
    assert_eq!(
        same_family(&catalog, "gpt-6.2-astra").as_deref(),
        Some("gpt-6.2-astra"),
        "the same version is not a downgrade"
    );
    assert_eq!(
        resolve_selection(
            &catalog,
            "codex",
            &sel("codex", "gpt-6.3-astra", &[]),
            false
        ),
        Err(ModelRefusal::Downgrade {
            selected: "gpt-6.3-astra".into(),
            newest_available: "gpt-6.2-astra".into(),
        })
    );
    // Even a host-picked unstarted bot never takes the older family member: it gets the
    // catalog default like any other unavailable host pick.
    assert_eq!(
        resolve_selection(&catalog, "codex", &sel("codex", "gpt-6.3-astra", &[]), true)
            .unwrap()
            .model,
        "gpt-6.1-terra"
    );
    // Numeric, not textual, version order: 6.10 is newer than 6.9.
    let tens = vec![m("gpt-6.10-astra", false), m("gpt-6.9-astra", true)];
    assert_eq!(
        same_family(&tens, "gpt-6.9-nova"),
        None,
        "another family is never a match"
    );
    assert_eq!(
        same_family(&tens, "gpt-6-astra").as_deref(),
        Some("gpt-6.10-astra")
    );
    // A catalog alias or name that points at an older version is no way around it.
    let aliased: Vec<ServerProviderModel> = serde_json::from_value(serde_json::json!([
        { "slug": "gpt-6.2-astra", "name": "GPT-6.4-ASTRA", "isCustom": false, "isDefault": false,
          "aliases": ["gpt-6.3-astra"], "capabilities": null },
        { "slug": "gpt-6.1-terra", "name": "GPT-6.1-TERRA", "isCustom": false, "isDefault": true, "capabilities": null }
    ]))
    .unwrap();
    assert_eq!(resolve(&aliased, "codex", "gpt-6.3-astra"), None, "alias");
    assert_eq!(resolve(&aliased, "codex", "gpt-6.4-astra"), None, "name");
    assert_eq!(
        resolve_selection(
            &aliased,
            "codex",
            &sel("codex", "gpt-6.3-astra", &[]),
            false
        ),
        Err(ModelRefusal::Downgrade {
            selected: "gpt-6.3-astra".into(),
            newest_available: "gpt-6.2-astra".into(),
        })
    );
    // A host pick never takes an older family member as its catalog default either: the first
    // model that is not one, else nothing.
    let older_default = vec![m("gpt-6.2-astra", true), m("gpt-6.1-terra", false)];
    assert_eq!(
        resolve_selection(
            &older_default,
            "codex",
            &sel("codex", "gpt-6.3-astra", &[]),
            true
        )
        .unwrap()
        .model,
        "gpt-6.1-terra"
    );
    assert_eq!(
        resolve_selection(
            &[m("gpt-6.2-astra", true)],
            "codex",
            &sel("codex", "gpt-6.3-astra", &[]),
            true
        ),
        Err(ModelRefusal::Downgrade {
            selected: "gpt-6.3-astra".into(),
            newest_available: "gpt-6.2-astra".into(),
        })
    );
}

#[test]
fn resolve_selection_refuses_unrelated_defaults_and_dropped_options_unless_host_picked() {
    let catalog = vec![
        m_effort("gpt-6.1-terra", true),
        m_effort("gpt-6.2-astra", false),
    ];
    let missing = sel("codex", "gpt-9-nova", &[]);
    assert_eq!(
        resolve_selection(&catalog, "codex", &missing, false),
        Err(ModelRefusal::ModelUnavailable {
            selected: "gpt-9-nova".into(),
            fallback: Some("gpt-6.1-terra".into()),
        })
    );
    assert_eq!(
        resolve_selection(&catalog, "codex", &missing, true),
        Ok(sel("codex", "gpt-6.1-terra", &[])),
        "a host-picked unstarted bot still follows the catalog default"
    );
    let xhigh = sel("codex", "gpt-6.1-terra", &[("reasoningEffort", "xhigh")]);
    assert_eq!(
        resolve_selection(&catalog, "codex", &xhigh, false),
        Err(ModelRefusal::OptionsDropped {
            model: "gpt-6.1-terra".into(),
            dropped: vec!["reasoningEffort".into()],
        })
    );
    // Upward alias keeps options the newer model offers.
    assert_eq!(
        resolve_selection(
            &catalog,
            "codex",
            &sel("codex", "gpt-6-astra", &[("reasoningEffort", "high")]),
            false
        ),
        Ok(sel(
            "codex",
            "gpt-6.2-astra",
            &[("reasoningEffort", "high")]
        ))
    );
    // A case-only difference is the same option value, not a dropped one.
    assert_eq!(
        resolve_selection(
            &catalog,
            "codex",
            &sel("codex", "gpt-6.1-terra", &[("reasoningEffort", "HIGH")]),
            false
        ),
        Ok(sel(
            "codex",
            "gpt-6.1-terra",
            &[("reasoningEffort", "high")]
        ))
    );
    assert!(
        resolve_selection(&catalog, "codex", &missing, false)
            .unwrap_err()
            .to_string()
            .contains("gpt-9-nova is not available here")
    );
    // Two reasoning options landing on one target option: equal values keep the intent, unequal
    // ones would lose one of them.
    let same = sel(
        "codex",
        "gpt-6.1-terra",
        &[("effort", "high"), ("reasoningEffort", "high")],
    );
    assert_eq!(
        resolve_selection(&catalog, "codex", &same, false).map(|s| s.options),
        Ok(sel("codex", "gpt-6.1-terra", &[("reasoningEffort", "high")]).options)
    );
    let clash = sel(
        "codex",
        "gpt-6.1-terra",
        &[("effort", "low"), ("reasoningEffort", "high")],
    );
    assert_eq!(
        resolve_selection(&catalog, "codex", &clash, false),
        Err(ModelRefusal::OptionsDropped {
            model: "gpt-6.1-terra".into(),
            dropped: vec!["reasoningEffort".into()],
        })
    );
}

fn probe(models: serde_json::Value) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0", "status": "ready",
        "auth": { "status": "authenticated" },
        "models": models,
        "checkedAt": "2026-12-05T00:00:00Z"
    }))
    .unwrap()
}

fn effort_models(slugs: &[(&str, bool)]) -> serde_json::Value {
    serde_json::to_value(
        slugs
            .iter()
            .map(|(slug, default)| m_effort(slug, *default))
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

async fn command(host: &Host, frame: serde_json::Value) {
    use crate::api::WsHost;
    let frame: crate::api::Command = serde_json::from_value(frame).unwrap();
    host.command(frame).await.unwrap();
}

async fn refresh(host: &Host, key: &str, ready: impl Fn(&[ServerProviderEntry]) -> bool) {
    command(
        host,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": key}),
    )
    .await;
    eventually("catalog published", || {
        host.inner
            .providers
            .current()
            .is_some_and(|list| ready(&list))
    })
    .await;
}

fn models_of(list: &[ServerProviderEntry], instance: &str) -> Option<Vec<String>> {
    list.iter()
        .find(|e| e.instance_id.as_str() == instance && !is_checking_status(e))
        .map(|e| e.probe.models.iter().map(|m| m.slug.clone()).collect())
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

async fn catalog_host(
    dir: &std::path::Path,
    engines: &[(&str, crate::engine::fake::FakeEngine)],
) -> Host {
    let host = reconcile_test_host(dir, engines);
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

fn member(host: &Host, selection: ModelSelection) -> goat2_contracts::BotProfile {
    super::super::registry::create_bot(
        host,
        "Scout".into(),
        "research".into(),
        goat2_contracts::BotFace {
            shape: "round".into(),
            color: "#10A37F".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        selection,
        goat2_contracts::BotRole::Member,
    )
    .unwrap()
}

/// The bot's profile (in memory and on disk) and its thread both still hold `expected`.
fn assert_kept(host: &Host, bot: &goat2_contracts::BotProfile, expected: &ModelSelection) {
    assert_eq!(
        &host.bot(&bot.bot_id).unwrap().default_model_selection,
        expected,
        "profile default changed"
    );
    let on_disk: goat2_contracts::BotProfile = serde_json::from_slice(
        &std::fs::read(
            host.options()
                .data_dir
                .join("bots")
                .join(format!("{}.json", bot.bot_id)),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        &on_disk.default_model_selection, expected,
        "persisted profile default changed"
    );
    assert_eq!(
        &super::super::registry::thread_selection(
            &host.store().card(&bot.session_thread_id).unwrap()
        ),
        expected,
        "thread selection changed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selected_bots_keep_models_the_catalog_lacks_or_would_downgrade_or_strip() {
    use crate::engine::fake::FakeEngine;
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(effort_models(&[
        ("gpt-6.1-terra", true),
        ("gpt-6.2-astra", false),
    ]))));
    let host = catalog_host(dir.path(), &[("codex", codex)]).await;
    refresh(&host, "rp-1", |list| {
        models_of(list, "codex").is_some_and(|m| m.len() == 2)
    })
    .await;

    // (a) same-family downgrade, (b) unrelated catalog default, (c) option stripping: each an
    // explicitly selected, unstarted bot whose profile and thread stay as they are (d).
    let downgrade = sel("codex", "gpt-6.3-astra", &[]);
    let unrelated = sel("codex", "gpt-9-nova", &[]);
    let stripped = sel("codex", "gpt-6.1-terra", &[("reasoningEffort", "xhigh")]);
    // (f) the owner's upward alias still applies to a selected bot, keeping its options.
    let upward = sel("codex", "gpt-6-astra", &[("reasoningEffort", "high")]);
    let bots: Vec<_> = [&downgrade, &unrelated, &stripped, &upward]
        .into_iter()
        .map(|s| member(&host, s.clone()))
        .collect();
    reconcile_locked(&host).await;

    assert_kept(&host, &bots[0], &downgrade);
    assert_kept(&host, &bots[1], &unrelated);
    assert_kept(&host, &bots[2], &stripped);
    assert_kept(
        &host,
        &bots[3],
        &sel("codex", "gpt-6.2-astra", &[("reasoningEffort", "high")]),
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_host_picked_bot_is_never_moved_to_the_catalog_default() {
    use crate::engine::fake::FakeEngine;
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(effort_models(&[("gpt-6-astra", true)]))));
    let host = catalog_host(dir.path(), &[("codex", codex.clone())]).await;
    refresh(&host, "rp-1", |list| {
        models_of(list, "codex").is_some_and(|m| m == ["gpt-6-astra"])
    })
    .await;
    let main = host.bots_snapshot().into_iter().next().unwrap();
    let tid = main.session_thread_id.clone();
    let original = sel("codex", "gpt-6-astra", &[]);
    assert_eq!(main.default_model_selection, original);
    command(
        &host,
        serde_json::json!({
            "type":"send_input", "reqId":"r", "clientRequestId":"m-1", "threadId":tid, "text":"hi", "mode":"followup"
        }),
    )
    .await;
    eventually("bot turn finished", || {
        host.store().fold(&tid).is_some_and(|f| f.counters.runs > 0)
            && codex.active_turn(&tid).is_none()
    })
    .await;

    // The catalog drops the whole family: the started bot keeps its model (shown unavailable).
    codex.set_probe(Ok(probe(effort_models(&[("gpt-6.1-terra", true)]))));
    refresh(&host, "rp-2", |list| {
        models_of(list, "codex").is_some_and(|m| m == ["gpt-6.1-terra"])
    })
    .await;
    reconcile_locked(&host).await;
    assert_kept(&host, &main, &original);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_unstarted_pick_is_never_moved_across_providers_but_the_first_start_pick_is() {
    use crate::engine::fake::FakeEngine;
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(serde_json::json!([]))));
    let claude = FakeEngine::new(Default::default());
    claude.set_probe(Ok(probe(effort_models(&[
        ("claude-haiku-4-5", false),
        ("claude-sonnet-4-6", true),
    ]))));
    let host = catalog_host(
        dir.path(),
        &[("codex", codex.clone()), ("claudeAgent", claude.clone())],
    )
    .await;
    let main = host.bots_snapshot().into_iter().next().unwrap();
    assert_eq!(
        main.default_model_selection,
        sel("codex", "gpt-6-astra", &[]),
        "first start before the catalog: the host's fallback pick"
    );
    refresh(&host, "rp-1", |list| {
        models_of(list, "codex").is_some_and(|m| m.is_empty())
            && models_of(list, "claudeAgent").is_some_and(|m| m.len() == 2)
    })
    .await;
    // (e) genuine first-start init: the host-picked default follows the only provider with models.
    reconcile_locked(&host).await;
    let first_start = sel("claudeAgent", "claude-sonnet-4-6", &[]);
    assert_kept(&host, &main, &first_start);

    // A person picks the very model the host picked, before the first message; then Claude lists
    // no models while Codex does. The explicit pick stays on Claude (profile and thread).
    command(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-pick",
            "botId": main.bot_id,
            "defaultModelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        }),
    )
    .await;
    let picked = first_start;
    assert_kept(&host, &main, &picked);
    codex.set_probe(Ok(probe(effort_models(&[("gpt-6.1-terra", true)]))));
    claude.set_probe(Ok(probe(serde_json::json!([]))));
    refresh(&host, "rp-2", |list| {
        models_of(list, "codex").is_some_and(|m| m.len() == 1)
            && models_of(list, "claudeAgent").is_some_and(|m| m.is_empty())
    })
    .await;
    reconcile_locked(&host).await;
    assert_kept(&host, &main, &picked);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deferred_switch_waits_instead_of_losing_options_after_a_catalog_change() {
    use crate::engine::fake::{FakeEngine, FakeScript};
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    codex.set_probe(Ok(probe(effort_models(&[("gpt-6-astra", true)]))));
    let claude = FakeEngine::new(Default::default());
    claude.set_probe(Ok(probe(effort_models(&[("claude-sonnet-4-6", true)]))));
    let host = catalog_host(
        dir.path(),
        &[("codex", codex.clone()), ("claudeAgent", claude.clone())],
    )
    .await;
    refresh(&host, "rp-1", |list| {
        models_of(list, "codex").is_some_and(|m| m.len() == 1)
            && models_of(list, "claudeAgent").is_some_and(|m| m.len() == 1)
    })
    .await;
    let main = host.bots_snapshot().into_iter().next().unwrap();
    let tid = main.session_thread_id.clone();
    command(
        &host,
        serde_json::json!({
            "type":"send_input", "reqId":"r", "clientRequestId":"busy", "threadId":tid, "text":"busy", "mode":"followup"
        }),
    )
    .await;
    eventually("bot turn running", || codex.active_turn(&tid).is_some()).await;
    // A person moves the busy bot to Claude with high effort: deferred until the turn ends.
    command(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-defer",
            "botId": main.bot_id,
            "defaultModelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6",
                "options": [{"id": "reasoningEffort", "value": "high"}]},
        }),
    )
    .await;
    let chosen = sel(
        "claudeAgent",
        "claude-sonnet-4-6",
        &[("reasoningEffort", "high")],
    );
    let pending = || {
        super::super::registry::persisted_pending_deferred_switch(
            &host,
            &host.store().card(&tid).unwrap(),
        )
    };
    assert_eq!(pending(), Some(chosen.clone()));

    // Claude's catalog no longer offers high effort: the catalog pass must not send (and so
    // persist) a stripped selection; the pending switch and the default stay as chosen.
    claude.set_probe(Ok(probe(serde_json::json!([{
        "slug": "claude-sonnet-4-6", "name": "CLAUDE-SONNET-4-6", "isCustom": false, "isDefault": true,
        "capabilities": { "optionDescriptors": [{
            "type": "select", "id": "reasoningEffort", "label": "Reasoning", "role": "reasoning",
            "options": [{"id": "low", "label": "Low"}]
        }] }
    }]))));
    refresh(&host, "rp-2", |list| {
        list.iter().any(|e| {
            e.instance_id.as_str() == "claudeAgent"
                && !is_checking_status(e)
                && dropped_options(
                    chosen.options.as_deref(),
                    e.probe.models[0]
                        .capabilities
                        .as_ref()
                        .and_then(|c| c.option_descriptors.as_deref())
                        .unwrap_or_default(),
                ) == ["reasoningEffort"]
        })
    })
    .await;
    reconcile_locked(&host).await;
    assert_eq!(pending(), Some(chosen.clone()), "pending switch stripped");
    assert_eq!(
        host.bot(&main.bot_id).unwrap().default_model_selection,
        chosen
    );
    // The turn ends: the thread's actor must not apply the switch either (stripped or as is).
    // The next message starts on Codex, which proves the switch did not land.
    assert!(codex.finish_turn(&tid, "done"));
    eventually("turn finished", || {
        codex.active_turn(&tid).is_none()
            && host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    command(
        &host,
        serde_json::json!({
            "type":"send_input", "reqId":"r", "clientRequestId":"after", "threadId":tid, "text":"after", "mode":"followup"
        }),
    )
    .await;
    eventually("next turn runs on codex", || {
        codex.active_turn(&tid).is_some()
    })
    .await;
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "codex"
    );
    assert_eq!(pending(), Some(chosen.clone()), "pending switch lost");
    assert_eq!(
        host.bot(&main.bot_id).unwrap().default_model_selection,
        chosen
    );
    assert!(codex.finish_turn(&tid, "done"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_value_pick_through_the_thread_model_picker_is_the_persons_choice() {
    use crate::engine::fake::FakeEngine;
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(serde_json::json!([]))));
    let claude = FakeEngine::new(Default::default());
    claude.set_probe(Ok(probe(effort_models(&[("claude-sonnet-4-6", true)]))));
    let host = catalog_host(
        dir.path(),
        &[("codex", codex.clone()), ("claudeAgent", claude.clone())],
    )
    .await;
    let main = host.bots_snapshot().into_iter().next().unwrap();
    refresh(&host, "rp-1", |list| {
        models_of(list, "codex").is_some_and(|m| m.is_empty())
            && models_of(list, "claudeAgent").is_some_and(|m| m.len() == 1)
    })
    .await;
    reconcile_locked(&host).await;
    let picked = sel("claudeAgent", "claude-sonnet-4-6", &[]);
    assert_kept(&host, &main, &picked);
    // The person picks the host's own model on the bot's thread, before the first message.
    command(
        &host,
        serde_json::json!({
            "type": "change_thread", "reqId": "r", "clientRequestId": "ct-pick",
            "threadId": main.session_thread_id,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        }),
    )
    .await;
    codex.set_probe(Ok(probe(effort_models(&[("gpt-6.1-terra", true)]))));
    claude.set_probe(Ok(probe(serde_json::json!([]))));
    refresh(&host, "rp-2", |list| {
        models_of(list, "codex").is_some_and(|m| m.len() == 1)
            && models_of(list, "claudeAgent").is_some_and(|m| m.is_empty())
    })
    .await;
    reconcile_locked(&host).await;
    assert_kept(&host, &main, &picked);
    host.shutdown().await;
}

fn provider_entry(
    instance_id: &str,
    driver: &str,
    enabled: bool,
    status: &str,
    models: Vec<ServerProviderModel>,
) -> ServerProviderEntry {
    serde_json::from_value(serde_json::json!({
        "instanceId": instance_id,
        "driver": driver,
        "enabled": enabled,
        "capabilities": crate::engine::codex::codex_capabilities(),
        "probe": {
            "installed": true,
            "version": "1.0",
            "status": status,
            "auth": { "status": "authenticated" },
            "models": models,
            "checkedAt": "2026-12-01T00:00:00Z"
        }
    }))
    .unwrap()
}

#[test]
fn best_provider_selection_prefers_enabled_ready_then_enabled_with_models() {
    let disabled_ready = provider_entry(
        "codex",
        "codex",
        false,
        "ready",
        vec![m("gpt-6.1-terra", true)],
    );
    let warning_with_models = provider_entry(
        "grok",
        "grok",
        true,
        "warning",
        vec![m("grok-4", false), m("grok-4-fast", true)],
    );
    let ready_empty = provider_entry("antigravity", "antigravity", true, "ready", vec![]);
    let ready_claude = provider_entry(
        "claudeAgent",
        "claudeAgent",
        true,
        "ready",
        vec![m("claude-haiku-4-5", false), m("claude-sonnet-4-6", true)],
    );

    let picked = best_provider_selection(&[
        disabled_ready.clone(),
        warning_with_models.clone(),
        ready_empty.clone(),
        ready_claude,
    ])
    .unwrap();
    assert_eq!(picked.instance_id.as_str(), "claudeAgent");
    assert_eq!(picked.model, "claude-sonnet-4-6");

    // Without any ready provider with models, fall back to enabled non-disabled with models.
    let fallback =
        best_provider_selection(&[disabled_ready.clone(), warning_with_models, ready_empty])
            .unwrap();
    assert_eq!(fallback.instance_id.as_str(), "grok");
    assert_eq!(fallback.model, "grok-4-fast");

    // No enabled provider with models -> None.
    assert!(best_provider_selection(&[disabled_ready]).is_none());
}

#[test]
fn sanitize_options_reads_a_session_mode_saved_by_an_earlier_build() {
    let descriptors: Vec<ProviderOptionDescriptor> = serde_json::from_value(serde_json::json!([{
        "type": "select",
        "id": "_goat2/session-mode",
        "label": "Mode",
        "options": [
            {"id": "_goat2/empty", "label": "Default"},
            {"id": "plan", "label": "Plan"}
        ]
    }]))
    .unwrap();
    let pick = |id: &str, value: &str| ProviderOptionSelection {
        id: id.into(),
        value: ProviderOptionSelectionValue::Text(value.into()),
    };
    let read = |options: &[ProviderOptionSelection]| {
        sanitize_options_for_descriptors(Some(options), &descriptors)
    };
    assert_eq!(
        read(&[pick("_t3/session-mode", "_t3/empty")]),
        Some(vec![pick("_goat2/session-mode", "_goat2/empty")])
    );
    // A pick saved under the current id wins, whatever the order.
    let old = pick("_t3/session-mode", "_t3/empty");
    let new = pick("_goat2/session-mode", "plan");
    for options in [[old.clone(), new.clone()], [new.clone(), old]] {
        assert_eq!(read(&options), Some(vec![new.clone()]));
        assert!(dropped_options(Some(&options), &descriptors).is_empty());
    }
}

#[test]
fn sanitize_options_remaps_reasoning_and_drops_unsupported_provider_options() {
    let target_descriptors: Vec<ProviderOptionDescriptor> =
        serde_json::from_value(serde_json::json!([
            {
                "type": "select",
                "id": "effort",
                "label": "Effort",
                "role": "reasoning",
                "options": [
                    {"id": "low", "label": "Low"},
                    {"id": "medium", "label": "Medium", "isDefault": true},
                    {"id": "high", "label": "High"}
                ]
            },
            {
                "type": "boolean",
                "id": "fastMode",
                "label": "Fast Mode"
            }
        ]))
        .unwrap();

    let from_codex = vec![
        ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        },
        ProviderOptionSelection {
            id: "serviceTier".into(),
            value: ProviderOptionSelectionValue::Text("priority".into()),
        },
        ProviderOptionSelection {
            id: "fastMode".into(),
            value: ProviderOptionSelectionValue::Flag(true),
        },
    ];
    let sanitized =
        sanitize_options_for_descriptors(Some(&from_codex), &target_descriptors).unwrap();
    assert_eq!(
        sanitized,
        vec![
            ProviderOptionSelection {
                id: "effort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            },
            ProviderOptionSelection {
                id: "fastMode".into(),
                value: ProviderOptionSelectionValue::Flag(true),
            },
        ]
    );

    // Unsupported reasoning value (e.g. "xhigh") is dropped cleanly.
    let unsupported = vec![ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: ProviderOptionSelectionValue::Text("xhigh".into()),
    }];
    assert_eq!(
        sanitize_options_for_descriptors(Some(&unsupported), &target_descriptors),
        None
    );
}

#[test]
fn sanitize_options_remaps_to_and_from_thought_level() {
    let thought_level_descriptors: Vec<ProviderOptionDescriptor> =
        serde_json::from_value(serde_json::json!([
            {
                "type": "select",
                "id": "thought_level",
                "label": "Thought Level",
                "role": "reasoning",
                "options": [
                    {"id": "low", "label": "Low"},
                    {"id": "medium", "label": "Medium", "isDefault": true},
                    {"id": "high", "label": "High"}
                ]
            }
        ]))
        .unwrap();
    let reasoning_effort_descriptors: Vec<ProviderOptionDescriptor> =
        serde_json::from_value(serde_json::json!([
            {
                "type": "select",
                "id": "reasoningEffort",
                "label": "Reasoning Effort",
                "role": "reasoning",
                "options": [
                    {"id": "low", "label": "Low"},
                    {"id": "medium", "label": "Medium"},
                    {"id": "high", "label": "High"}
                ]
            }
        ]))
        .unwrap();
    let effort_descriptors: Vec<ProviderOptionDescriptor> =
        serde_json::from_value(serde_json::json!([
            {
                "type": "select",
                "id": "effort",
                "label": "Effort",
                "role": "reasoning",
                "options": [
                    {"id": "low", "label": "Low"},
                    {"id": "medium", "label": "Medium"},
                    {"id": "high", "label": "High"}
                ]
            }
        ]))
        .unwrap();

    // reasoningEffort -> thought_level
    let from_reasoning_effort = vec![ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: ProviderOptionSelectionValue::Text("high".into()),
    }];
    assert_eq!(
        sanitize_options_for_descriptors(Some(&from_reasoning_effort), &thought_level_descriptors,),
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }])
    );

    // thought_level -> reasoningEffort
    let from_thought_level = vec![ProviderOptionSelection {
        id: "thought_level".into(),
        value: ProviderOptionSelectionValue::Text("high".into()),
    }];
    assert_eq!(
        sanitize_options_for_descriptors(Some(&from_thought_level), &reasoning_effort_descriptors,),
        Some(vec![ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }])
    );

    // effort -> thought_level and thought_level -> effort
    let from_effort = vec![ProviderOptionSelection {
        id: "effort".into(),
        value: ProviderOptionSelectionValue::Text("medium".into()),
    }];
    assert_eq!(
        sanitize_options_for_descriptors(Some(&from_effort), &thought_level_descriptors),
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("medium".into()),
        }])
    );
    let from_thought_medium = vec![ProviderOptionSelection {
        id: "thought_level".into(),
        value: ProviderOptionSelectionValue::Text("medium".into()),
    }];
    assert_eq!(
        sanitize_options_for_descriptors(Some(&from_thought_medium), &effort_descriptors),
        Some(vec![ProviderOptionSelection {
            id: "effort".into(),
            value: ProviderOptionSelectionValue::Text("medium".into()),
        }])
    );
}
