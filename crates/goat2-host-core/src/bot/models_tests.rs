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
    let _reconcile = host.inner.bot_reconcile_lock.lock().await;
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
    host.inner.shutting_down.store(true, Ordering::SeqCst);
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
    host.inner.shutting_down.store(true, Ordering::SeqCst);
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
fn resolves_like_v1_then_by_family_then_default() {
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
    assert_eq!(
        resolve(&catalog, "codex", "gpt-5.5").as_deref(),
        Some("gpt-6.1-terra"),
        "catalog default"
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
