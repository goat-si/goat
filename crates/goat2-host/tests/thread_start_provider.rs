//! goat_thread_start takes a provider (owner 2026-12-01, GOAT 1's task.create target
//! @ 916b5ccc1b2: OrchestratorMcpService.ts:796-880, ProviderConstraints.ts:9-34): any engine can
//! start a GOAT child on any installed provider. Without providerInstanceId the child inherits
//! the caller's provider and G9c's cross-provider model refusal stays.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::{
    Caller, ChildTarget, McpHost, SurfaceResult, TargetOptions, ThreadStartArgs, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

fn model_json(slug: &str) -> serde_json::Value {
    // Models with a reasoning option: gpt-6.1-terra (reasoningEffort) and gemini-3-pro (thinking,
    // the Antigravity reasoning role).
    let capabilities = match slug {
        "gpt-6.1-terra" => serde_json::json!({ "optionDescriptors": [
            { "type": "select", "id": "reasoningEffort", "label": "Effort",
              "options": [{ "id": "low", "label": "Low" }, { "id": "high", "label": "High" }, { "id": "max", "label": "Max" }] }
        ]}),
        "gemini-3-pro" => serde_json::json!({ "optionDescriptors": [
            { "type": "select", "id": "thinking", "label": "Thinking", "role": "reasoning",
              "options": [{ "id": "low", "label": "Low" }, { "id": "high", "label": "High" }] }
        ]}),
        _ => serde_json::Value::Null,
    };
    serde_json::json!({ "slug": slug, "name": slug, "isCustom": false, "isDefault": false, "capabilities": capabilities })
}

fn probe_listing(models: &[&str]) -> goat2_contracts::ProviderProbeResult {
    let models: Vec<serde_json::Value> = models.iter().map(|m| model_json(m)).collect();
    serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0.0", "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": models,
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap()
}

fn target(provider: Option<&str>, model: Option<&str>) -> Option<ChildTarget> {
    Some(ChildTarget {
        provider_instance_id: provider.map(str::to_owned),
        model: model.map(str::to_owned),
        options: None,
    })
}

struct World {
    host: Host,
    codex: FakeEngine,
    antigravity: FakeEngine,
    _dir: tempfile::TempDir,
}

/// Codex (parent, auto-finish off so its run stays active for the caller), Claude and
/// Antigravity default instances, and a turned-off Codex instance "codex-off".
async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        // The fake children never finish; room for every child a test starts.
        max_children: 16,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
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
    codex.set_probe(Ok(probe_listing(&["gpt-6.1-terra"])));
    claude.set_probe(Ok(probe_listing(&["claude-sonnet-5-5"])));
    antigravity.set_probe(Ok(probe_listing(&["gemini-3-pro", "gemini-3-flash"])));
    let factories: std::collections::BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> =
        [
            ("codex", codex.clone()),
            ("claudeAgent", claude),
            ("antigravity", antigravity.clone()),
        ]
        .into_iter()
        .map(|(k, f)| {
            (
                k.to_owned(),
                Arc::new(f) as Arc<dyn goat2_host::engine::EngineFactory>,
            )
        })
        .collect();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::SetProviderInstance {
        custom_models: None,
        req_id: "r".into(),
        client_request_id: "codex-off".into(),
        instance_id: "codex-off".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: Some("Off".into()),
        config: Default::default(),
        environment: Vec::new(),
    })
    .await
    .unwrap();
    let rx = host.watch_providers();
    let start = Instant::now();
    loop {
        let probed = rx.borrow().as_ref().is_some_and(|l| {
            ["codex", "claudeAgent", "antigravity"].iter().all(|id| {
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
            "no provider list"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    World {
        host,
        codex,
        antigravity,
        _dir: dir,
    }
}

/// A Codex thread with an active run, and the MCP caller of that run.
async fn codex_parent(
    w: &World,
    runtime_mode: Option<goat2_contracts::RuntimeMode>,
) -> (ThreadId, Caller) {
    let id = w
        .host
        .command(ClientFrame::StartThread {
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "parent".into(),
            kind: ThreadKind::User,
            title: Some("parent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: "reasoningEffort".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("high".into()),
                }]),
            }),
            runtime_mode,
            cwd: Some("/tmp".into()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let start = Instant::now();
    let token = loop {
        let token = w.codex.calls().into_iter().rev().find_map(|c| match c {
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
    };
    let grant = w.host.grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        match w.host.caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    };
    (id, caller)
}

fn child_of(result: &SurfaceResult) -> ThreadId {
    match result {
        SurfaceResult::Ok { value, .. } => ThreadId::new(
            value["started"]["childThreadId"]
                .as_str()
                .unwrap()
                .to_owned(),
        ),
        other => panic!("{other:?}"),
    }
}

fn refusal(result: SurfaceResult) -> (String, String) {
    match result {
        SurfaceResult::Error { error } => (error.reason, error.message),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_codex_parent_starts_an_antigravity_child_with_a_live_transcript() {
    let w = world().await;
    let (_parent, me) = codex_parent(&w, None).await;
    let started = w
        .host
        .thread_start(
            &me,
            ThreadStartArgs {
                task: "summarize the log".into(),
                target: target(Some("antigravity"), None),
                ..Default::default()
            },
        )
        .await;
    let child = child_of(&started);
    // The answer names where the child runs (v1: check providerInstanceId, model and options).
    if let SurfaceResult::Ok { value, .. } = &started {
        assert_eq!(value["started"]["providerInstanceId"], "antigravity");
        assert_eq!(value["started"]["model"], "gemini-3-pro");
    }
    let card = w.host.store().card(&child).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "antigravity");
    assert_eq!(
        card.engine.model_selection.instance_id.to_string(),
        "antigravity"
    );
    // No model named on another provider: that provider's first listed model.
    assert_eq!(card.engine.model_selection.model, "gemini-3-pro");
    // The child runs on the Antigravity engine, as a GOAT thread of its own.
    let start = Instant::now();
    while !w
        .antigravity
        .calls()
        .iter()
        .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if *thread_id == child))
    {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "child never started on antigravity"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !w.codex
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if *thread_id == child)),
        "the child is not on the parent's engine"
    );
    // A model named with the provider is that provider's (no G9c refusal when it is explicit).
    let named = w
        .host
        .thread_start(
            &me,
            ThreadStartArgs {
                task: "second".into(),
                target: target(Some("antigravity"), Some("gemini-3-flash")),
                ..Default::default()
            },
        )
        .await;
    let card = w.host.store().card(&child_of(&named)).unwrap();
    assert_eq!(card.engine.model_selection.model, "gemini-3-flash");
}

#[tokio::test]
async fn unknown_turned_off_and_unlisted_targets_are_refused_before_any_child() {
    let w = world().await;
    let (_parent, me) = codex_parent(&w, None).await;
    let before = w.host.store().cards().len();
    let start = |provider: &str, model: Option<&str>| ThreadStartArgs {
        task: "x".into(),
        target: target(Some(provider), model),
        ..Default::default()
    };
    assert_eq!(
        refusal(w.host.thread_start(&me, start("nope", None)).await),
        (
            "provider_unavailable".to_owned(),
            "Provider instance nope is not registered.".to_owned()
        )
    );
    assert_eq!(
        refusal(w.host.thread_start(&me, start("codex-off", None)).await),
        (
            "provider_unavailable".to_owned(),
            "Provider codex-off cannot run a child task: Provider instance is disabled.".to_owned()
        )
    );
    assert_eq!(
        refusal(
            w.host
                .thread_start(&me, start("antigravity", Some("gpt-6.1-terra")))
                .await
        ),
        (
            "model_unavailable".to_owned(),
            "Model gpt-6.1-terra is not advertised by provider antigravity.".to_owned()
        )
    );
    assert_eq!(w.host.store().cards().len(), before, "no child was created");
    // Inheriting keeps G9c: another provider's model without naming that provider is refused.
    let (reason, _) = refusal(
        w.host
            .thread_start(
                &me,
                ThreadStartArgs {
                    task: "x".into(),
                    model: Some("claude-sonnet-5-5".into()),
                    ..Default::default()
                },
            )
            .await,
    );
    assert_eq!(reason, "model_provider");
    // Named with its provider, the same model starts a Claude child.
    let claude = w
        .host
        .thread_start(&me, start("claudeAgent", Some("claude-sonnet-5-5")))
        .await;
    let card = w.host.store().card(&child_of(&claude)).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "claudeAgent");
}

fn options_of(card: &goat2_contracts::ThreadCard) -> Vec<(String, String)> {
    card.engine
        .model_selection
        .options
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|o| {
            let value = match o.value {
                goat2_contracts::ProviderOptionSelectionValue::Text(v) => v,
                goat2_contracts::ProviderOptionSelectionValue::Flag(b) => b.to_string(),
            };
            (o.id, value)
        })
        .collect()
}

/// v1 task.create (task.ts guide, OrchestratorMcpService.ts:900-923, modelOptionOverrides.ts):
/// options inherit only for the same instance and model; each requested id replaces its
/// inherited value, [] clears them, unknown ids are refused; an Antigravity
/// "<family>-<thinking>" id runs the family with that thinking option.
#[tokio::test]
async fn options_inherit_on_the_same_model_and_follow_v1_overrides() {
    let w = world().await;
    let (_parent, me) = codex_parent(&w, None).await;
    let start = |t: Option<ChildTarget>| ThreadStartArgs {
        task: "x".into(),
        target: t,
        ..Default::default()
    };
    let card = |r: &SurfaceResult| w.host.store().card(&child_of(r)).unwrap();
    let high = vec![("reasoningEffort".to_owned(), "high".to_owned())];
    // Inherited on the same instance and model.
    let r = w.host.thread_start(&me, start(None)).await;
    assert_eq!(options_of(&card(&r)), high);
    // One id replaced, given as an object (v1 accepts a map or a list).
    let r = w
        .host
        .thread_start(
            &me,
            start(Some(ChildTarget {
                options: Some(
                    serde_json::from_value::<TargetOptions>(
                        serde_json::json!({"reasoningEffort": "max"}),
                    )
                    .unwrap(),
                ),
                ..Default::default()
            })),
        )
        .await;
    assert_eq!(
        options_of(&card(&r)),
        vec![("reasoningEffort".to_owned(), "max".to_owned())]
    );
    // [] clears.
    let r = w
        .host
        .thread_start(
            &me,
            start(Some(ChildTarget {
                options: Some(TargetOptions::List(Vec::new())),
                ..Default::default()
            })),
        )
        .await;
    assert!(options_of(&card(&r)).is_empty());
    // Another provider: nothing inherited.
    let r = w
        .host
        .thread_start(&me, start(target(Some("claudeAgent"), None)))
        .await;
    assert!(options_of(&card(&r)).is_empty());
    // Unknown ids and values outside the descriptor are refused before any child.
    let before = w.host.store().cards().len();
    let (reason, message) = refusal(
        w.host
            .thread_start(
                &me,
                start(Some(ChildTarget {
                    options: Some(
                        serde_json::from_value::<TargetOptions>(
                            serde_json::json!({"bogus": true, "reasoningEffort": "ultra"}),
                        )
                        .unwrap(),
                    ),
                    ..Default::default()
                })),
            )
            .await,
    );
    assert_eq!(reason, "invalid_params");
    assert_eq!(
        message,
        "Model gpt-6.1-terra on provider codex rejected options: Unknown option bogus; supported options: reasoningEffort. Option reasoningEffort must be one of: low, high, max."
    );
    assert_eq!(w.host.store().cards().len(), before);
    // Antigravity's thinking suffix.
    let r = w
        .host
        .thread_start(
            &me,
            start(target(Some("antigravity"), Some("gemini-3-pro-high"))),
        )
        .await;
    let c = card(&r);
    assert_eq!(c.engine.model_selection.model, "gemini-3-pro");
    assert_eq!(
        options_of(&c),
        vec![("thinking".to_owned(), "high".to_owned())]
    );
    // The model is named once.
    let (reason, _) = refusal(
        w.host
            .thread_start(
                &me,
                ThreadStartArgs {
                    task: "x".into(),
                    model: Some("gpt-6.1-terra".into()),
                    target: target(None, Some("gpt-6.1-terra")),
                    ..Default::default()
                },
            )
            .await,
    );
    assert_eq!(reason, "invalid_params");
}

/// v1 task.create runtimeMode: inherited by default, a lower one when named, never above the
/// parent.
#[tokio::test]
async fn a_child_runtime_mode_is_inherited_or_lower_never_above() {
    let w = world().await;
    let (_parent, me) = codex_parent(&w, Some(goat2_contracts::RuntimeMode::Auto)).await;
    let start = |mode: Option<goat2_contracts::RuntimeMode>| ThreadStartArgs {
        task: "x".into(),
        runtime_mode: mode,
        ..Default::default()
    };
    let r = w.host.thread_start(&me, start(None)).await;
    let card = w.host.store().card(&child_of(&r)).unwrap();
    assert_eq!(card.engine.runtime_mode, goat2_contracts::RuntimeMode::Auto);
    let r = w
        .host
        .thread_start(
            &me,
            start(Some(goat2_contracts::RuntimeMode::ApprovalRequired)),
        )
        .await;
    let card = w.host.store().card(&child_of(&r)).unwrap();
    assert_eq!(
        card.engine.runtime_mode,
        goat2_contracts::RuntimeMode::ApprovalRequired
    );
    let (reason, message) = refusal(
        w.host
            .thread_start(&me, start(Some(goat2_contracts::RuntimeMode::FullAccess)))
            .await,
    );
    assert_eq!(reason, "invalid_params");
    assert_eq!(
        message,
        "runtimeMode full-access is above this thread's auto; a child never runs above its parent."
    );
}
