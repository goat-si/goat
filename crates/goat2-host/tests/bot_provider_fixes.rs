//! Regression tests for multi-provider bot deferred switching (`held_inputs` & `RequestKind::Resend`)
//! and `Command::CreateBot` provider/model/options validation.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    AgentSurfaceErrorCode, BotFace, ClientFrame, InputMode, ModelSelection, ProviderInstanceId,
    ProviderOptionSelection, ProviderOptionSelectionValue, RequestKind, RequestOutcome,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::TurnStartResult;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::json;

async fn setup_multi_provider_host(
    dir: &std::path::Path,
) -> (Host, FakeEngine, FakeEngine, FakeEngine) {
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let claude = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let antigravity = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });

    codex.set_probe(Ok(serde_json::from_value(json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [{
            "slug": "gpt-6-astra",
            "name": "GPT 6 Astra",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "optionDescriptors": [
                    {
                        "type": "select",
                        "id": "reasoningEffort",
                        "label": "Reasoning Effort",
                        "role": "reasoning",
                        "options": [
                            { "id": "low", "label": "Low" },
                            { "id": "medium", "label": "Medium", "isDefault": true },
                            { "id": "high", "label": "High" }
                        ]
                    },
                    {
                        "type": "select",
                        "id": "serviceTier",
                        "label": "Service Tier",
                        "options": [
                            { "id": "default", "label": "Default" },
                            { "id": "priority", "label": "Priority" }
                        ]
                    }
                ]
            }
        }],
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap()));

    claude.set_probe(Ok(serde_json::from_value(json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [{
            "slug": "claude-sonnet-4-6",
            "name": "Claude Sonnet 4.6",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "optionDescriptors": [
                    {
                        "type": "select",
                        "id": "effort",
                        "label": "Effort",
                        "role": "reasoning",
                        "options": [
                            { "id": "low", "label": "Low" },
                            { "id": "medium", "label": "Medium", "isDefault": true },
                            { "id": "high", "label": "High" }
                        ]
                    }
                ]
            }
        }],
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap()));

    antigravity.set_probe(Ok(serde_json::from_value(json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [{
            "slug": "ag-pro-2",
            "name": "AG Pro 2",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "optionDescriptors": [
                    {
                        "type": "select",
                        "id": "thought_level",
                        "label": "Thought Level",
                        "role": "reasoning",
                        "options": [
                            { "id": "low", "label": "Low" },
                            { "id": "medium", "label": "Medium", "isDefault": true },
                            { "id": "high", "label": "High" }
                        ]
                    }
                ]
            }
        }],
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap()));

    let (store, _) = LaneAStore::open(dir).unwrap();
    let host = Host::open_with_factories(
        HostOptions {
            bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
            ..HostOptions::new(
                dir.to_path_buf(),
                1,
                "tok".into(),
                dir.display().to_string(),
            )
        },
        Arc::new(store),
        BTreeMap::from([
            ("codex".to_owned(), Arc::new(codex.clone()) as _),
            ("claudeAgent".to_owned(), Arc::new(claude.clone()) as _),
            ("antigravity".to_owned(), Arc::new(antigravity.clone()) as _),
        ]),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "ref-init".into(),
        client_request_id: "ref-init".into(),
        instance_id: None,
        refresh_models: Some(true),
        machine: None,
    })
    .await
    .unwrap();

    (host, codex, claude, antigravity)
}

#[tokio::test]
async fn create_bot_validates_provider_enabled_model_and_sanitizes_options() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _codex, _claude, _antigravity) = setup_multi_provider_host(dir.path()).await;

    let face = BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };

    // 1. Unknown provider instance is rejected with InvalidRequest.
    let unknown = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "cb-unknown".into(),
            client_request_id: "cb-unknown".into(),
            name: "Unknown Bot".into(),
            purpose: "test".into(),
            face: face.clone(),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("nonexistent"),
                model: "foo".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap_err();
    assert_eq!(unknown.code, AgentSurfaceErrorCode::InvalidRequest);

    // 2. Wrong-provider model (claude model on codex) is rejected with InvalidRequest.
    let wrong_model = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "cb-wrong-model".into(),
            client_request_id: "cb-wrong-model".into(),
            name: "Mismatch Bot".into(),
            purpose: "test".into(),
            face: face.clone(),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "claude-sonnet-4-6".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap_err();
    assert_eq!(wrong_model.code, AgentSurfaceErrorCode::InvalidRequest);

    // 3. Disabled provider is rejected with InvalidRequest.
    host.command(ClientFrame::SetProviderInstance {
        req_id: "disable-claude".into(),
        client_request_id: "disable-claude".into(),
        instance_id: ProviderInstanceId::new("claudeAgent"),
        driver: "claudeAgent".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: None,
        config: Default::default(),
        environment: vec![],
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();

    let disabled = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "cb-disabled".into(),
            client_request_id: "cb-disabled".into(),
            name: "Disabled Bot".into(),
            purpose: "test".into(),
            face: face.clone(),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-6".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap_err();
    assert_eq!(disabled.code, AgentSurfaceErrorCode::InvalidRequest);

    // 4. Valid Antigravity bot with stale Codex options (`serviceTier`) + reasoning option
    // (`reasoningEffort: "high"`) sanitizes stale option and remaps reasoning to `thought_level`!
    let created = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "cb-ag-ok".into(),
            client_request_id: "cb-ag-ok".into(),
            name: "AG Bot".into(),
            purpose: "research".into(),
            face,
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("antigravity"),
                model: "ag-pro-2".into(),
                options: Some(vec![
                    ProviderOptionSelection {
                        id: "reasoningEffort".into(),
                        value: ProviderOptionSelectionValue::Text("high".into()),
                    },
                    ProviderOptionSelection {
                        id: "serviceTier".into(),
                        value: ProviderOptionSelectionValue::Text("priority".into()),
                    },
                ]),
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap();
    let bot_id = created.bot_id.expect("bot_id");
    let bot_tid = created.thread_id.expect("thread_id");
    let bot = WsHost::bots(&host)
        .into_iter()
        .find(|b| b.bot_id == bot_id)
        .expect("bot profile");
    assert_eq!(
        host.store()
            .card(&bot_tid)
            .unwrap()
            .engine
            .model_selection
            .options,
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }])
    );
    assert_eq!(
        bot.default_model_selection.instance_id.as_str(),
        "antigravity"
    );
    assert_eq!(bot.default_model_selection.model, "ag-pro-2");
    assert_eq!(
        bot.default_model_selection.options,
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }])
    );

    host.shutdown().await;
}

#[tokio::test]
async fn switch_provider_defer_if_busy_defers_on_held_inputs_and_open_resend_then_applies() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex, claude, antigravity) = setup_multi_provider_host(dir.path()).await;

    // Create a member bot starting on codex.
    let created = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "cb-defer".into(),
            client_request_id: "cb-defer".into(),
            name: "Defer Bot".into(),
            purpose: "test defer".into(),
            face: BotFace {
                shape: "circle".into(),
                color: "green".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6-astra".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap();
    let bot_id = created.bot_id.expect("bot_id");
    let tid = created.thread_id.expect("thread_id");

    // Start and complete one turn so the bot thread is started (`counters.runs >= 1`, `engine_ref` set).
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "turn-1".into(),
        client_request_id: "turn-1".into(),
        thread_id: tid.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    let start_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if codex.active_turn(&tid).is_some() {
            break;
        }
        assert!(Instant::now() < start_deadline, "bot turn 1 never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(codex.finish_turn(&tid, "hello back"));
    let idle_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if host.store().card(&tid).unwrap().active_run_id.is_none() {
            break;
        }
        assert!(Instant::now() < idle_deadline, "bot turn 1 never finished");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // --- Case 1: held_inputs + open RequestKind::Resend (from real TurnStartResult::Unknown) ---
    codex.push_turn_result(
        &tid,
        TurnStartResult::Unknown {
            reason: "connection dropped".into(),
        },
    );
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "turn-2-unknown".into(),
        client_request_id: "turn-2-unknown".into(),
        thread_id: tid.clone(),
        text: "uncertain message".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();

    let resend_deadline = Instant::now() + Duration::from_secs(10);
    let resend_req_id = loop {
        if let Some(fold) = host.store().fold(&tid)
            && !fold.held_inputs.is_empty()
            && let Some(req) = fold
                .open_requests
                .iter()
                .find(|r| r.kind == RequestKind::Resend)
        {
            break req.request_id.clone();
        }
        assert!(
            Instant::now() < resend_deadline,
            "held_inputs + RequestKind::Resend never appeared"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    // Updating the bot's provider calls `Msg::SwitchProvider { defer_if_busy: true }` -> MUST
    // return Ok(()) and defer (NOT fail with InvalidRequest)!
    host.command(ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: "upd-bot-defer-1".into(),
        client_request_id: "upd-bot-defer-1".into(),
        bot_id: bot_id.clone(),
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
        final_confirm: None,
        capabilities: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    })
    .await
    .expect("update_bot with held_inputs must defer, not fail with InvalidRequest");

    // Still on codex until the Resend request is resolved.
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "codex"
    );

    // Dropping the resend request clears both held_inputs & Resend and triggers the deferred switch!
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "drop-resend-1".into(),
        client_request_id: "drop-resend-1".into(),
        thread_id: tid.clone(),
        request_id: resend_req_id,
        outcome: RequestOutcome::Dropped,
        option_id: None,
        text: None,
        answers: None,
    })
    .await
    .unwrap();

    let switch_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if host
            .store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str()
            == "claudeAgent"
        {
            break;
        }
        assert!(
            Instant::now() < switch_deadline,
            "deferred switch to claudeAgent did not apply after dropping held_inputs"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // --- Case 2: defer on held_inputs + RequestKind::Resend, then resolve with RequestOutcome::Resend ---
    // The deferred switch to antigravity must commit BEFORE the resent input starts on antigravity!
    claude.push_turn_result(
        &tid,
        TurnStartResult::Unknown {
            reason: "claude transport timeout".into(),
        },
    );
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "turn-3-unknown".into(),
        client_request_id: "turn-3-unknown".into(),
        thread_id: tid.clone(),
        text: "please retry on antigravity".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();

    let resend2_deadline = Instant::now() + Duration::from_secs(10);
    let resend2_id = loop {
        if let Some(fold) = host.store().fold(&tid)
            && let Some(req) = fold
                .open_requests
                .iter()
                .find(|r| r.kind == RequestKind::Resend)
        {
            break req.request_id.clone();
        }
        assert!(
            Instant::now() < resend2_deadline,
            "second RequestKind::Resend never appeared"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    host.command(ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: "upd-bot-defer-2".into(),
        client_request_id: "upd-bot-defer-2".into(),
        bot_id: bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("antigravity"),
            model: "ag-pro-2".into(),
            options: None,
        }),
        instructions: None,
        exclude_shared_memory: None,
        final_confirm: None,
        capabilities: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    })
    .await
    .expect("update_bot with open Resend must defer, not fail with InvalidRequest");

    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "claudeAgent"
    );

    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "resend-2".into(),
        client_request_id: "resend-2".into(),
        thread_id: tid.clone(),
        request_id: resend2_id,
        outcome: RequestOutcome::Resend,
        option_id: None,
        text: None,
        answers: None,
    })
    .await
    .unwrap();

    let switch_deadline2 = Instant::now() + Duration::from_secs(10);
    loop {
        if host
            .store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str()
            == "antigravity"
            && antigravity.active_turn(&tid).is_some()
        {
            break;
        }
        assert!(
            Instant::now() < switch_deadline2,
            "deferred switch to antigravity did not apply and start resent turn"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(antigravity.finish_turn(&tid, "handled on antigravity"));

    host.shutdown().await;
}
