use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ProviderProbeResult, ServerProviderModel};

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::EngineFactory;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn probe_ready(slug: &str) -> ProviderProbeResult {
    let models: Vec<ServerProviderModel> = serde_json::from_value(serde_json::json!([{
        "slug": slug,
        "name": slug.to_uppercase(),
        "isCustom": false,
        "isDefault": true,
        "capabilities": null,
    }]))
    .unwrap();
    serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": models,
        "checkedAt": "2026-12-02T00:00:00Z",
    }))
    .unwrap()
}

async fn open_host(dir: &std::path::Path, engines: Vec<(&str, FakeEngine)>) -> Host {
    let (store, report) = LaneAStore::open(dir).unwrap();
    let stall = StallRecorder::open(dir).unwrap();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = engines
        .into_iter()
        .map(|(k, e)| (k.to_owned(), Arc::new(e) as Arc<dyn EngineFactory>))
        .collect();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    host
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[test]
fn bot_record_json_is_backward_compatible_with_plain_bot_profile() {
    let profile = BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        tools: None,
        connectors: None,
        bot_id: BotId::new("goat"),
        name: "GOAT".into(),
        purpose: "Main".into(),
        face: BotFace {
            shape: "goat".into(),
            color: "#0169CC".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        role: BotRole::Main,
        session_thread_id: ThreadId::new("t-main"),
        default_model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6.1-terra".into(),
            options: None,
        },
        instructions: Some("Keep replies concise.".into()),
        archived_at: None,
        exclude_shared_memory: false,
        capabilities: None,
        trust_origin: Default::default(),
        approved_fallbacks: Vec::new(),
        final_confirm: false,
        chat_tabs: Vec::new(),
    };

    // Plain BotProfile JSON deserializes as BotRecord with no pending switch.
    let plain_json = serde_json::to_vec(&profile).unwrap();
    let decoded: BotRecord = serde_json::from_slice(&plain_json).unwrap();
    assert_eq!(decoded.profile, profile);
    assert_eq!(decoded.pending_deferred_switch, None);

    // BotRecord without pending_deferred_switch omits the extra key on disk.
    let record_without_pending = serde_json::to_value(&decoded).unwrap();
    assert!(
        record_without_pending
            .get("pendingDeferredSwitch")
            .is_none()
    );

    // BotRecord with pending_deferred_switch round-trips and still parses as BotProfile.
    let pending = ModelSelection {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        model: "claude-sonnet-4-6".into(),
        options: None,
    };
    let with_pending = BotRecord {
        profile: profile.clone(),
        pending_deferred_switch: Some(pending.clone()),
        model_chosen_by: None,
    };
    let bytes = serde_json::to_vec_pretty(&with_pending).unwrap();
    let round_tripped: BotRecord = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(round_tripped.profile, profile);
    assert_eq!(round_tripped.pending_deferred_switch, Some(pending));
    let as_profile: BotProfile = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(as_profile, profile);
}

#[tokio::test]
async fn startup_load_bots_reconciles_mismatched_profile_to_active_thread_state() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe_ready("gpt-6.1-terra")));
    let claude = FakeEngine::new(FakeScript::default());
    claude.set_probe(Ok(probe_ready("claude-sonnet-4-6")));

    let host1 = open_host(
        dir.path(),
        vec![("codex", codex.clone()), ("claudeAgent", claude.clone())],
    )
    .await;
    let main = host1
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();
    let expected_active = thread_selection(&host1.store().card(&tid).unwrap());
    host1.shutdown().await;
    drop(host1);

    // Corrupt bots/goat.json to point at a mismatched provider/model with no pending switch.
    let path = dir.path().join("bots/goat.json");
    let mut stale_profile: BotProfile =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    stale_profile.default_model_selection = ModelSelection {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        model: "claude-sonnet-4-6".into(),
        options: None,
    };
    std::fs::write(&path, serde_json::to_vec_pretty(&stale_profile).unwrap()).unwrap();

    // Restart: load_bots reconciles profile back to the active thread's real provider/model.
    let host2 = open_host(dir.path(), vec![("codex", codex), ("claudeAgent", claude)]).await;
    let reloaded = host2
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    assert_eq!(reloaded.default_model_selection, expected_active);
    let persisted = read_bot_record(&path).unwrap();
    assert_eq!(persisted.profile.default_model_selection, expected_active);
    assert_eq!(persisted.pending_deferred_switch, None);
    assert_eq!(
        thread_selection(&host2.store().card(&tid).unwrap()),
        expected_active
    );
    host2.shutdown().await;
}

#[tokio::test]
async fn mid_turn_restart_with_pending_deferred_switch_applies_before_queued_followup() {
    let dir = tempfile::tempdir().unwrap();
    let codex1 = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex1.set_probe(Ok(probe_ready("gpt-6.1-terra")));
    let claude1 = FakeEngine::new(FakeScript::default());
    claude1.set_probe(Ok(probe_ready("claude-sonnet-4-6")));

    let host1 = open_host(
        dir.path(),
        vec![("codex", codex1.clone()), ("claudeAgent", claude1.clone())],
    )
    .await;
    host1
        .command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "rp-1".into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
        })
        .await
        .unwrap();
    let main = host1
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();

    // Start a turn on codex and leave it active.
    host1
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "in-1".into(),
            thread_id: tid.clone(),
            text: "in-flight codex turn".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("codex turn active", || codex1.active_turn(&tid).is_some()).await;

    // Request a cross-provider bot switch while busy -> deferred and persisted on disk.
    let target = ModelSelection {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        model: "claude-sonnet-4-6".into(),
        options: None,
    };
    host1
        .command(ClientFrame::UpdateBot {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            final_confirm: None,
            machine: None,
            tools: None,
            connectors: None,
            req_id: "r".into(),
            client_request_id: "ub-defer".into(),
            bot_id: main.bot_id.clone(),
            name: None,
            purpose: None,
            face: None,
            default_model_selection: Some(target.clone()),
            instructions: None,
            exclude_shared_memory: None,
            capabilities: None,
            approved_fallbacks: None,
            expected_pool_owner: None,
        })
        .await
        .unwrap();
    let path = dir.path().join("bots/goat.json");
    let persisted_before = read_bot_record(&path).unwrap();
    assert_eq!(
        persisted_before.pending_deferred_switch,
        Some(target.clone())
    );
    assert_eq!(
        host1
            .store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "codex"
    );

    // Queue a follow-up message behind the finishing turn before the restart.
    host1
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "in-2".into(),
            thread_id: tid.clone(),
            text: "must run on claude after restart".into(),
            mode: goat2_contracts::InputMode::Steer,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();

    // Simulate abrupt mid-turn host stop/restart (shut down host while turn is active, then
    // reopen the store and host with fresh engines).
    host1.shutdown().await;
    drop(host1);

    let codex2 = FakeEngine::new(FakeScript::default());
    codex2.set_probe(Ok(probe_ready("gpt-6.1-terra")));
    let claude2 = FakeEngine::new(FakeScript::default());
    claude2.set_probe(Ok(probe_ready("claude-sonnet-4-6")));
    let host2 = open_host(
        dir.path(),
        vec![("codex", codex2.clone()), ("claudeAgent", claude2.clone())],
    )
    .await;

    // Deferred switch must apply BEFORE the queued follow-up starts, so claude2 handles it and
    // codex2 never runs a turn.
    eventually("queued follow-up ran on claude after restart", || {
        !claude2.turn_texts(&tid).is_empty()
            && host2.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    assert!(
        codex2.turn_texts(&tid).is_empty(),
        "queued follow-up must not start on stale codex provider after restart"
    );
    assert_eq!(thread_selection(&host2.store().card(&tid).unwrap()), target);
    let persisted_after = read_bot_record(&path).unwrap();
    assert_eq!(persisted_after.profile.default_model_selection, target);
    assert_eq!(persisted_after.pending_deferred_switch, None);
    host2.shutdown().await;
}

#[tokio::test]
async fn mid_turn_restart_keeps_pending_deferred_switch_for_disabled_provider_until_it_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let codex1 = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex1.set_probe(Ok(probe_ready("gpt-6.1-terra")));
    let claude1 = FakeEngine::new(FakeScript::default());
    claude1.set_probe(Ok(probe_ready("claude-sonnet-4-6")));

    let host1 = open_host(
        dir.path(),
        vec![("codex", codex1.clone()), ("claudeAgent", claude1.clone())],
    )
    .await;
    host1
        .command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "rp-dis".into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
        })
        .await
        .unwrap();
    let main = host1
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();

    host1
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "dis-in-1".into(),
            thread_id: tid.clone(),
            text: "running on codex".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("codex active", || codex1.active_turn(&tid).is_some()).await;

    host1
        .command(ClientFrame::UpdateBot {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            final_confirm: None,
            machine: None,
            tools: None,
            connectors: None,
            req_id: "r".into(),
            client_request_id: "ub-defer-dis".into(),
            bot_id: main.bot_id.clone(),
            name: None,
            purpose: None,
            face: None,
            default_model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-6".into(),
                options: None,
            }),
            instructions: None,
            exclude_shared_memory: None,
            capabilities: None,
            approved_fallbacks: None,
            expected_pool_owner: None,
        })
        .await
        .unwrap();
    let path = dir.path().join("bots/goat.json");
    assert!(
        read_bot_record(&path)
            .unwrap()
            .pending_deferred_switch
            .is_some()
    );
    host1.shutdown().await;
    drop(host1);

    // Disable claudeAgent before restarting the host.
    std::fs::write(
        dir.path().join("provider-instances.json"),
        serde_json::to_vec_pretty(&serde_json::json!([
            { "instanceId": "codex", "driver": "codex", "enabled": true },
            { "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": false }
        ]))
        .unwrap(),
    )
    .unwrap();

    let codex2 = FakeEngine::new(FakeScript::default());
    codex2.set_probe(Ok(probe_ready("gpt-6.1-terra")));
    let claude2 = FakeEngine::new(FakeScript::default());
    claude2.set_probe(Ok(probe_ready("claude-sonnet-4-6")));
    let host2 = open_host(
        dir.path(),
        vec![("codex", codex2.clone()), ("claudeAgent", claude2.clone())],
    )
    .await;
    let chosen = ModelSelection {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        model: "claude-sonnet-4-6".into(),
        options: None,
    };
    // The thread keeps running Codex (its turns finish there, which is where the thread's
    // actor tries the switch and drops it for the turned-off provider) ...
    eventually("settled turn and queued work done on codex", || {
        host2.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    host2
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "dis-in-2".into(),
            thread_id: tid.clone(),
            text: "still on codex".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("turn ran on codex", || {
        codex2
            .turn_texts(&tid)
            .iter()
            .any(|t| t.contains("still on codex"))
            && host2.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    assert_eq!(
        host2
            .store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "codex"
    );
    // ... while the person's Claude pick stays the default and its switch stays pending.
    let bot_after = host2
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    assert_eq!(bot_after.default_model_selection, chosen);
    let persisted = read_bot_record(&path).unwrap();
    assert_eq!(persisted.profile.default_model_selection, chosen);
    assert_eq!(persisted.pending_deferred_switch, Some(chosen.clone()));

    // Turned back on: the catalog pass finishes the switch.
    host2
        .command(
            serde_json::from_value::<ClientFrame>(serde_json::json!({
                "type": "set_provider_instance", "reqId": "r", "clientRequestId": "re-enable",
                "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    host2
        .command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "rp-re-enable".into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
        })
        .await
        .unwrap();
    eventually("switch finished on claude", || {
        thread_selection(&host2.store().card(&tid).unwrap()) == chosen
            && read_bot_record(&path)
                .unwrap()
                .pending_deferred_switch
                .is_none()
    })
    .await;
    assert_eq!(
        host2
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap()
            .default_model_selection,
        chosen
    );
    host2.shutdown().await;
}
