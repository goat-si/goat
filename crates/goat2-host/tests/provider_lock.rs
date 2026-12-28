//! Gap G9 (owner decision following v1 deriveLockedProvider): a thread keeps its provider; a
//! model on another provider instance is refused instead of running on the old driver.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::{McpHost, SurfaceResult, ThreadStartMcpInput, WsHost, thread_start_input};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn setup() -> (Host, tempfile::TempDir) {
    let (host, _fake, dir) = setup_with_fake().await;
    (host, dir)
}

async fn setup_with_fake() -> (Host, FakeEngine, tempfile::TempDir) {
    setup_with_script(FakeScript::default()).await
}

async fn setup_with_script(script: FakeScript) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(script);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, fake, dir)
}

fn selection(instance: &str, model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: model.into(),
        options: None,
    }
}

async fn started_thread(host: &Host) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "r".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("g9".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(selection("codex", "gpt-6.1-terra")),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

fn change(id: &ThreadId, key: &str, selection: ModelSelection) -> ClientFrame {
    ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        model_selection: Some(selection),
        runtime_mode: None,
        follow_up_mode: None,
    }
}

#[tokio::test]
async fn a_model_on_another_provider_is_refused_and_nothing_changes() {
    let (host, _dir) = setup().await;
    let id = started_thread(&host).await;
    let refused = host
        .command(change(
            &id,
            "to-claude",
            selection("claudeAgent", "claude-sonnet-5-5"),
        ))
        .await
        .unwrap_err();
    assert_eq!(
        refused.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
    assert_eq!(
        refused.message,
        "This thread runs on Codex. Start a new thread to use Claude."
    );
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.model_selection.model, "gpt-6.1-terra");
    assert_eq!(card.engine.model_selection.instance_id.to_string(), "codex");
}

#[tokio::test]
async fn a_model_or_effort_change_on_the_same_provider_still_applies() {
    let (host, _dir) = setup().await;
    let id = started_thread(&host).await;
    let mut next = selection("codex", "gpt-6.1-mini");
    next.options = Some(vec![goat2_contracts::ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: goat2_contracts::ProviderOptionSelectionValue::Text("high".into()),
    }]);
    host.command(change(&id, "same", next.clone()))
        .await
        .unwrap();
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.model_selection, next);
}

#[tokio::test]
async fn an_empty_thread_moves_to_another_instance_and_starts_there() {
    let (host, fake, _dir) = setup_with_fake().await;
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "codex-2".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
    // No input yet: the thread can still move.
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "empty".into(),
            kind: ThreadKind::User,
            title: Some("empty".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection("codex", "gpt-6.1-terra")),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(change(&id, "move", selection("codex-2", "gpt-6.1-terra")))
        .await
        .expect("an unstarted thread moves");
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    // Its first run starts on the new instance.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "first".into(),
        thread_id: id.clone(),
        text: "go".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    while fake.start_targets().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30), "no engine start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let target = fake.start_targets().last().cloned().flatten().unwrap();
    assert_eq!(target.instance_id.to_string(), "codex-2");
    // Started now: without handoff support on the driver, moving back stays G9-refused.
    let mut caps = goat2_host::engine::codex::codex_capabilities();
    caps.sessions.supports_provider_switching_via_handoff = false;
    fake.set_capabilities(caps);
    let refused = host
        .command(change(&id, "back", selection("codex", "gpt-6.1-terra")))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "This thread runs on Codex (Account 2). Start a new thread to use Codex."
    );
}

/// An unstarted thread cannot move to an instance that is turned off: refused now with the
/// refusal its first start would give, and the thread keeps its instance (lane E review P3).
#[tokio::test]
async fn an_empty_thread_does_not_move_to_a_turned_off_instance() {
    let (host, _dir) = setup().await;
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "codex-off".into(),
        instance_id: "codex-off".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "empty".into(),
            kind: ThreadKind::User,
            title: Some("empty".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection("codex", "gpt-6.1-terra")),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let refused = host
        .command(change(&id, "off", selection("codex-off", "gpt-6.1-terra")))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "provider codex-off is turned off in settings"
    );
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex");
    assert_eq!(card.engine.model_selection.instance_id.to_string(), "codex");
}

fn probe_listing(models: &[&str]) -> goat2_contracts::ProviderProbeResult {
    let models: Vec<serde_json::Value> = models
        .iter()
        .map(|m| serde_json::json!({ "slug": m, "name": m, "isCustom": false, "isDefault": false, "capabilities": null }))
        .collect();
    serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0.0", "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": models,
        "checkedAt": "2026-11-29T00:00:00Z"
    }))
    .unwrap()
}

/// Two drivers: Codex (default instance `codex` listing `codex_models`, plus "Account 2" =
/// codex-2 listing acct2-model) and Claude (default instance `claudeAgent` listing
/// `claude_models`); waits until all three rows carry their probe.
async fn two_drivers(
    script: FakeScript,
    codex_models: &[&str],
    claude_models: &[&str],
) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(script);
    let claude = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe_listing(codex_models)));
    codex.set_probe_for("codex-2", Ok(probe_listing(&["acct2-model"])));
    claude.set_probe(Ok(probe_listing(claude_models)));
    let factories: std::collections::BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> =
        [
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
            ),
            (
                "claudeAgent".to_owned(),
                Arc::new(claude) as Arc<dyn goat2_host::engine::EngineFactory>,
            ),
        ]
        .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "codex-2".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
    let rx = host.watch_providers();
    let start = Instant::now();
    loop {
        let probed = rx.borrow().as_ref().is_some_and(|l| {
            ["codex", "codex-2", "claudeAgent"].iter().all(|id| {
                l.iter().any(|e| {
                    e.instance_id.as_str() == *id && e.probe.version.as_deref() == Some("1.0.0")
                })
            })
        });
        if probed {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no provider list: {:?}",
            rx.borrow().as_ref().map(|l| l
                .iter()
                .map(|e| (e.instance_id.to_string(), e.probe.version.clone()))
                .collect::<Vec<_>>())
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (host, codex, dir)
}

/// G9c (lane E review of G9, then its P2 on 6188928354): models belong to the driver. A
/// same-instance change to a model only another driver lists would run that name on this
/// driver: refused as a provider change. Another account of the same driver, a custom id, or a
/// model both drivers list still apply.
#[tokio::test]
async fn a_model_only_another_driver_lists_is_refused() {
    let (host, _fake, _dir) = two_drivers(
        FakeScript::default(),
        &["gpt-6.1-terra", "shared-model"],
        &["claude-sonnet-5-5", "shared-model"],
    )
    .await;
    let id = started_thread(&host).await;
    let refused = host
        .command(change(
            &id,
            "claude",
            selection("codex", "claude-sonnet-5-5"),
        ))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "This thread runs on Codex. Start a new thread to use Claude."
    );
    assert_eq!(
        host.store().card(&id).unwrap().engine.model_selection.model,
        "gpt-6.1-terra"
    );
    for (key, model) in [
        ("account-2", "acct2-model"),
        ("custom", "my-custom-model"),
        ("shared", "shared-model"),
    ] {
        host.command(change(&id, key, selection("codex", model)))
            .await
            .unwrap_or_else(|e| panic!("{model}: {e:?}"));
        assert_eq!(
            host.store().card(&id).unwrap().engine.model_selection.model,
            model
        );
    }
}

/// G9c review P2: an own instance without a model list (probe failed, signed out, checking)
/// is unknown, not "this model is not ours": nothing is refused.
#[tokio::test]
async fn an_unknown_own_model_list_refuses_nothing() {
    let (host, _fake, _dir) = two_drivers(FakeScript::default(), &[], &["claude-sonnet-5-5"]).await;
    let id = started_thread(&host).await;
    host.command(change(
        &id,
        "claude",
        selection("codex", "claude-sonnet-5-5"),
    ))
    .await
    .unwrap();
}

/// G9c: MCP thread.start puts its model on the caller's instance, so a model only another
/// driver lists is refused before any child is created. A model only another instance of the
/// same driver lists is model_unavailable on the inherited instance (v1 resolveTarget,
/// OrchestratorMcpService.ts:888-897 @ 916b5ccc1b2); one the instance lists starts the child.
#[tokio::test]
async fn mcp_thread_start_refuses_a_model_of_another_driver() {
    let (host, fake, _dir) = two_drivers(
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
        &["gpt-6.1-terra"],
        &["claude-sonnet-5-5"],
    )
    .await;
    let id = started_thread(&host).await;
    let token = {
        let start = Instant::now();
        loop {
            let token = fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token {
                break token;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "engine never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let me = loop {
        match host.mcp().caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    };
    let before = host.store().cards().len();
    let refused = host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "review".into(),
                model: Some("claude-sonnet-5-5".into()),
                ..thread_start_input("")
            },
        )
        .await;
    match refused {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "model_provider");
            assert_eq!(
                error.message,
                "This thread runs on Codex, and claude-sonnet-5-5 is a Claude model. Omit model to give the child this thread's model, or name its provider with target.providerInstanceId."
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(host.store().cards().len(), before, "no child was created");
    let refused = host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "review".into(),
                model: Some("nobody-lists-it".into()),
                ..thread_start_input("")
            },
        )
        .await;
    match refused {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "model_unavailable");
            assert_eq!(
                error.message,
                "Model nobody-lists-it is not advertised by provider codex."
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(host.store().cards().len(), before, "no child was created");
    // A model only another account of the same provider has: the child names no account, so it starts there.
    let started = host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "review".into(),
                model: Some("acct2-model".into()),
                ..thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = &started else {
        panic!("{started:?}")
    };
    assert_eq!(value["started"]["providerInstanceId"], "codex-2");
    let started = host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "review".into(),
                model: Some("gpt-6.1-terra".into()),
                ..thread_start_input("")
            },
        )
        .await;
    assert!(matches!(started, SurfaceResult::Ok { .. }), "{started:?}");
}

/// P2-E slice 1 review (pool cc-03): an empty thread that moves to another provider takes its
/// model along, so a model only another driver lists is refused there as well, through
/// change_thread and through update_bot on a bot's own thread. The provider's own model moves.
#[tokio::test]
async fn a_move_with_a_model_only_another_driver_lists_is_refused() {
    let (host, _fake, _dir) = two_drivers(
        FakeScript::default(),
        &["gpt-6.1-terra"],
        &["claude-sonnet-5-5"],
    )
    .await;
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "empty".into(),
            kind: ThreadKind::User,
            title: Some("empty".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection("codex", "gpt-6.1-terra")),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let refused = host
        .command(change(
            &id,
            "move-wrong",
            selection("claudeAgent", "gpt-6.1-terra"),
        ))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "gpt-6.1-terra is a Codex model; pick a Claude model."
    );
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex");
    // A bot's default model goes through the same check.
    let bot = host.bots().into_iter().next().unwrap();
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_bot", "reqId": "r", "clientRequestId": "bot-move-wrong",
        "botId": bot.bot_id,
        "defaultModelSelection": {"instanceId": "claudeAgent", "model": "gpt-6.1-terra"},
    }))
    .unwrap();
    let refused = host.command(frame).await.unwrap_err();
    assert_eq!(
        refused.message,
        "gpt-6.1-terra is a Codex model; pick a Claude model."
    );
    assert_eq!(
        host.bots()
            .into_iter()
            .next()
            .unwrap()
            .default_model_selection,
        bot.default_model_selection
    );
    // The destination's own model moves.
    host.command(change(
        &id,
        "move-right",
        selection("claudeAgent", "claude-sonnet-5-5"),
    ))
    .await
    .unwrap();
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .engine
            .provider_instance_id
            .to_string(),
        "claudeAgent"
    );
}
/// Threads of a provider GOAT dropped, as an older GOAT saved them: `(instance, instance file row, engine ref driver, name)`.
fn retired_providers() -> [(
    &'static str,
    serde_json::Value,
    serde_json::Value,
    &'static str,
); 2] {
    use serde_json::json;
    [
        (
            "cursor",
            json!({"instanceId": "cursor", "driver": "cursor", "enabled": true}),
            json!("cursor"),
            "Cursor",
        ),
        (
            "gemini-cli",
            json!({"instanceId": "gemini-cli", "driver": "acpRegistry", "acpAgentId": "gemini", "enabled": true}),
            json!({"acpRegistry": {"agentId": "gemini"}}),
            "Gemini CLI",
        ),
    ]
}

/// A saved thread of a retired provider loads after a restart and stays readable. A new message and a new thread are
/// refused with a sentence that names the provider.
#[tokio::test]
async fn threads_of_retired_providers_stay_readable_and_refuse_new_runs() {
    use goat2_contracts::LogEvent;
    use goat2_host::store::ThreadStore as _;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let rows: Vec<_> = retired_providers().into_iter().map(|p| p.1).collect();
    std::fs::write(
        path.join("provider-instances.json"),
        json!(rows).to_string(),
    )
    .unwrap();
    let (store, _) = LaneAStore::open(&path).unwrap();
    for (instance, _, driver, _) in retired_providers() {
        let created = json!({
            "kind": "user", "title": format!("old {instance}"), "projectId": null, "botId": null, "parent": null,
            "engineRef": {"driver": driver, "id": "native-1"}, "followUpMode": "steer",
            "engine": {"providerInstanceId": instance, "runtimeMode": "full-access", "cwd": "/tmp",
                       "modelSelection": {"instanceId": instance, "model": "auto"}},
        });
        let id = ThreadId::new(format!("old-{instance}"));
        store
            .create(&id, serde_json::from_value(created).unwrap())
            .unwrap();
    }
    drop(store);

    let (store, _) = LaneAStore::open(&path).unwrap();
    let host = Host::open(
        HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        },
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_acp_registry(goat2_host::engine::acp::RegistrySource::new(&path).unwrap());
    host.start(&[]).await.unwrap();

    let failure = async |id: &ThreadId| {
        let mut cards = host.watch_cards();
        let reason = async {
            loop {
                let lines = host.store().read_after(id, 0).unwrap();
                let mut failed = lines.into_iter().filter_map(|line| match line.event {
                    LogEvent::RunFinished(run) => run.reason,
                    _ => None,
                });
                if let Some(reason) = failed.next_back() {
                    return reason;
                }
                let _ = cards.recv().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), reason)
            .await
            .unwrap_or_else(|_| panic!("{id}: the run never ended"))
    };
    for (instance, _, _, name) in retired_providers() {
        let id = ThreadId::new(format!("old-{instance}"));
        let card = host.store().card(&id).expect("the old thread is listed");
        assert_eq!(card.title, format!("old {instance}"));
        assert_eq!(card.engine_ref.unwrap().id, "native-1");
        assert_eq!(host.store().read_after(&id, 0).unwrap().len(), 1);
        let gone = format!(
            "GOAT no longer supports {name}. Its chats stay readable. Start a new chat with another provider."
        );
        let send: ClientFrame = serde_json::from_value(json!({
            "type": "send_input", "reqId": "r", "clientRequestId": format!("send-{instance}"),
            "threadId": id, "text": "again", "mode": "followup",
        }))
        .unwrap();
        host.command(send).await.unwrap();
        let why = failure(&id).await;
        assert!(why.contains(&gone), "{instance}: {why}");
        let start: ClientFrame = serde_json::from_value(json!({
            "type": "start_thread", "reqId": "r", "clientRequestId": format!("start-{instance}"), "kind": "user",
            "modelSelection": {"instanceId": instance, "model": "auto"}, "cwd": "/tmp", "text": "hello",
        }))
        .unwrap();
        let new = host.command(start).await.unwrap().thread_id.unwrap();
        let why = failure(&new).await;
        assert!(why.contains(&gone), "{instance}: {why}");
        assert!(host.store().card(&id).is_some(), "still listed");
    }
}
