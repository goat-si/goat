//! Regression tests for multi-provider bot deferred switching (`held_inputs` & `RequestKind::Resend`)
//! and `Command::CreateBot` provider/model/options validation.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    AgentSurfaceErrorCode, BotFace, BotId, ClientFrame, Fold, InputMode, ModelSelection,
    ProviderInstanceId, ProviderOptionSelection, ProviderOptionSelectionValue, RequestId,
    RequestKind, RequestOutcome, ThreadId,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::TurnStartResult;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};

fn manual_engine() -> FakeEngine {
    FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
}

fn reasoning(id: &str, label: &str) -> Value {
    json!({
        "type": "select",
        "id": id,
        "label": label,
        "role": "reasoning",
        "options": [
            { "id": "low", "label": "Low" },
            { "id": "medium", "label": "Medium", "isDefault": true },
            { "id": "high", "label": "High" }
        ]
    })
}

fn set_model(engine: &FakeEngine, slug: &str, name: &str, descriptors: &[Value]) {
    engine.set_probe(Ok(serde_json::from_value(json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [{
            "slug": slug,
            "name": name,
            "isCustom": false,
            "isDefault": true,
            "capabilities": { "optionDescriptors": descriptors }
        }],
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap()));
}

async fn setup_multi_provider_host(
    dir: &std::path::Path,
) -> (Host, FakeEngine, FakeEngine, FakeEngine) {
    let codex = manual_engine();
    let claude = manual_engine();
    let antigravity = manual_engine();

    set_model(
        &codex,
        "gpt-6-astra",
        "GPT 6 Astra",
        &[
            reasoning("reasoningEffort", "Reasoning Effort"),
            json!({
                "type": "select",
                "id": "serviceTier",
                "label": "Service Tier",
                "options": [
                    { "id": "default", "label": "Default" },
                    { "id": "priority", "label": "Priority" }
                ]
            }),
        ],
    );
    set_model(
        &claude,
        "claude-sonnet-4-6",
        "Claude Sonnet 4.6",
        &[reasoning("effort", "Effort")],
    );
    set_model(
        &antigravity,
        "ag-pro-2",
        "AG Pro 2",
        &[reasoning("thought_level", "Thought Level")],
    );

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

fn selection(instance: &str, model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new(instance),
        model: model.into(),
        options: None,
    }
}

fn create_bot(
    key: &str,
    name: &str,
    purpose: &str,
    color: &str,
    model_selection: ModelSelection,
) -> ClientFrame {
    ClientFrame::CreateBot {
        runtime_mode: None,
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        name: name.into(),
        purpose: purpose.into(),
        face: BotFace {
            shape: "circle".into(),
            color: color.into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        model_selection,
        approved_fallbacks: None,
        final_confirm: None,
    }
}

async fn assert_invalid_bot(host: &Host, key: &str, name: &str, instance: &str, model: &str) {
    let frame = create_bot(key, name, "test", "blue", selection(instance, model));
    let error = host.command(frame).await.unwrap_err();
    assert_eq!(error.code, AgentSurfaceErrorCode::InvalidRequest);
}

#[tokio::test]
async fn create_bot_validates_provider_enabled_model_and_sanitizes_options() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _codex, _claude, _antigravity) = setup_multi_provider_host(dir.path()).await;

    // 1. Unknown provider instance is rejected with InvalidRequest.
    assert_invalid_bot(&host, "cb-unknown", "Unknown Bot", "nonexistent", "foo").await;

    // 2. Wrong-provider model (claude model on codex) is rejected with InvalidRequest.
    assert_invalid_bot(
        &host,
        "cb-wrong-model",
        "Mismatch Bot",
        "codex",
        "claude-sonnet-4-6",
    )
    .await;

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

    assert_invalid_bot(
        &host,
        "cb-disabled",
        "Disabled Bot",
        "claudeAgent",
        "claude-sonnet-4-6",
    )
    .await;

    // 4. Valid Antigravity bot with stale Codex options (`serviceTier`) + reasoning option
    // (`reasoningEffort: "high"`) sanitizes stale option and remaps reasoning to `thought_level`!
    let created = host
        .command(create_bot(
            "cb-ag-ok",
            "AG Bot",
            "research",
            "blue",
            ModelSelection {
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
        ))
        .await
        .unwrap();
    let bot_id = created.bot_id.expect("bot_id");
    let bot_tid = created.thread_id.expect("thread_id");
    let bot = WsHost::bots(&host)
        .into_iter()
        .find(|b| b.bot_id == bot_id)
        .expect("bot profile");
    let expected_options = Some(vec![ProviderOptionSelection {
        id: "thought_level".into(),
        value: ProviderOptionSelectionValue::Text("high".into()),
    }]);
    assert_eq!(
        host.store()
            .card(&bot_tid)
            .unwrap()
            .engine
            .model_selection
            .options,
        expected_options
    );
    assert_eq!(
        bot.default_model_selection.instance_id.as_str(),
        "antigravity"
    );
    assert_eq!(bot.default_model_selection.model, "ag-pro-2");
    assert_eq!(bot.default_model_selection.options, expected_options);

    host.shutdown().await;
}

async fn send(host: &Host, tid: &ThreadId, key: &str, text: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: tid.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
}

fn switch_provider(bot_id: &BotId, key: &str, instance: &str, model: &str) -> ClientFrame {
    ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: key.into(),
        client_request_id: key.into(),
        bot_id: bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: Some(selection(instance, model)),
        instructions: None,
        exclude_shared_memory: None,
        final_confirm: None,
        capabilities: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    }
}

fn unknown_start(engine: &FakeEngine, tid: &ThreadId, reason: &str) {
    engine.push_turn_result(
        tid,
        TurnStartResult::Unknown {
            reason: reason.into(),
        },
    );
}

fn open_resend(fold: &Fold) -> Option<RequestId> {
    fold.open_requests
        .iter()
        .find(|r| r.kind == RequestKind::Resend)
        .map(|req| req.request_id.clone())
}

async fn resolve(
    host: &Host,
    tid: &ThreadId,
    key: &str,
    request_id: RequestId,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: tid.clone(),
        request_id,
        outcome,
        option_id: None,
        text: None,
        answers: None,
    })
    .await
    .unwrap();
}

async fn wait_for<T>(interval_ms: u64, failure: &str, ready: impl Fn() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = ready() {
            return result;
        }
        // discipline-allow: test-wall-clock bounds the wait for host state
        assert!(Instant::now() < deadline, "{failure}");
        // discipline-allow: test-fixed-sleep bounded polling of in-process host and fake engine state
        tokio::time::sleep(Duration::from_millis(interval_ms)).await;
    }
}

#[tokio::test]
async fn switch_provider_defer_if_busy_defers_on_held_inputs_and_open_resend_then_applies() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex, claude, antigravity) = setup_multi_provider_host(dir.path()).await;

    // Create a member bot starting on codex.
    let created = host
        .command(create_bot(
            "cb-defer",
            "Defer Bot",
            "test defer",
            "green",
            selection("codex", "gpt-6-astra"),
        ))
        .await
        .unwrap();
    let bot_id = created.bot_id.expect("bot_id");
    let tid = created.thread_id.expect("thread_id");

    // Start and complete one turn so the bot thread is started (`counters.runs >= 1`, `engine_ref` set).
    send(&host, &tid, "turn-1", "hello").await;
    wait_for(10, "bot turn 1 never started", || codex.active_turn(&tid)).await;
    assert!(codex.finish_turn(&tid, "hello back"));
    let card = || host.store().card(&tid).unwrap();
    wait_for(10, "bot turn 1 never finished", || {
        card().active_run_id.is_none().then_some(())
    })
    .await;
    let provider = || card().engine.provider_instance_id;

    // --- Case 1: held_inputs + open RequestKind::Resend (from real TurnStartResult::Unknown) ---
    unknown_start(&codex, &tid, "connection dropped");
    send(&host, &tid, "turn-2-unknown", "uncertain message").await;
    let resend_req_id = wait_for(
        15,
        "held_inputs + RequestKind::Resend never appeared",
        || {
            let fold = host.store().fold(&tid)?;
            if fold.held_inputs.is_empty() {
                return None;
            }
            open_resend(&fold)
        },
    )
    .await;

    // Updating the bot's provider calls `Msg::SwitchProvider { defer_if_busy: true }` -> MUST
    // return Ok(()) and defer (NOT fail with InvalidRequest)!
    host.command(switch_provider(
        &bot_id,
        "upd-bot-defer-1",
        "claudeAgent",
        "claude-sonnet-4-6",
    ))
    .await
    .expect("update_bot with held_inputs must defer, not fail with InvalidRequest");

    // Still on codex until the Resend request is resolved.
    assert_eq!(provider().as_str(), "codex");

    // Dropping the resend request clears both held_inputs & Resend and triggers the deferred switch!
    resolve(
        &host,
        &tid,
        "drop-resend-1",
        resend_req_id,
        RequestOutcome::Dropped,
    )
    .await;
    wait_for(
        15,
        "deferred switch to claudeAgent did not apply after dropping held_inputs",
        || (provider().as_str() == "claudeAgent").then_some(()),
    )
    .await;

    // --- Case 2: defer on held_inputs + RequestKind::Resend, then resolve with RequestOutcome::Resend ---
    // The deferred switch to antigravity must commit BEFORE the resent input starts on antigravity!
    unknown_start(&claude, &tid, "claude transport timeout");
    send(&host, &tid, "turn-3-unknown", "please retry on antigravity").await;
    let resend2_id = wait_for(15, "second RequestKind::Resend never appeared", || {
        open_resend(&host.store().fold(&tid)?)
    })
    .await;

    host.command(switch_provider(
        &bot_id,
        "upd-bot-defer-2",
        "antigravity",
        "ag-pro-2",
    ))
    .await
    .expect("update_bot with open Resend must defer, not fail with InvalidRequest");

    assert_eq!(provider().as_str(), "claudeAgent");

    resolve(&host, &tid, "resend-2", resend2_id, RequestOutcome::Resend).await;
    wait_for(
        15,
        "deferred switch to antigravity did not apply and start resent turn",
        || {
            (provider().as_str() == "antigravity" && antigravity.active_turn(&tid).is_some())
                .then_some(())
        },
    )
    .await;
    assert!(antigravity.finish_turn(&tid, "handled on antigravity"));

    host.shutdown().await;
}
