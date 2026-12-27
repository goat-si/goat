//! goat_thread_start takes a provider (owner 2026-12-01, GOAT 1's task.create target
//! @ 916b5ccc1b2: OrchestratorMcpService.ts:796-880, ProviderConstraints.ts:9-34): any engine can
//! start a GOAT child on any installed provider. Without providerInstanceId the child inherits
//! the caller's provider and G9c's cross-provider model refusal stays.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadStartMcpInput, ThreadStartMcpOptions,
    ThreadStartMcpTarget, WsHost, thread_start_input, thread_start_target,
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

fn target(provider: Option<&str>, model: Option<&str>) -> Option<ThreadStartMcpTarget> {
    Some(ThreadStartMcpTarget {
        provider_instance_id: provider.map(str::to_owned),
        driver: None,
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
        req_id: "r".into(),
        client_request_id: "codex-off".into(),
        instance_id: "codex-off".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: Some("Off".into()),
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
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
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
    let grant = w.host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        match w.host.mcp().caller(&grant).await {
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
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "summarize the log".into(),
                target: target(Some("antigravity"), None),
                ..thread_start_input("")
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
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "second".into(),
                target: target(Some("antigravity"), Some("gemini-3-flash")),
                ..thread_start_input("")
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
    let start = |provider: &str, model: Option<&str>| ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: "x".into(),
        target: target(Some(provider), model),
        ..thread_start_input("")
    };
    assert_eq!(
        refusal(w.host.mcp().thread_start(&me, start("nope", None)).await),
        (
            "provider_unavailable".to_owned(),
            "Provider instance nope is not registered.".to_owned()
        )
    );
    assert_eq!(
        refusal(
            w.host
                .mcp()
                .thread_start(&me, start("codex-off", None))
                .await
        ),
        (
            "provider_unavailable".to_owned(),
            "Provider codex-off cannot run a child task: Provider instance is disabled.".to_owned()
        )
    );
    assert_eq!(
        refusal(
            w.host
                .mcp()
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
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "x".into(),
                    model: Some("claude-sonnet-5-5".into()),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    assert_eq!(reason, "model_provider");
    // Named with its provider, the same model starts a Claude child.
    let claude = w
        .host
        .mcp()
        .thread_start(&me, start("claudeAgent", Some("claude-sonnet-5-5")))
        .await;
    let card = w.host.store().card(&child_of(&claude)).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "claudeAgent");
}

/// Review of 00f00e6f8 and C5-41: a model the inherited instance does not list and a blank model
/// are refused (v1 OrchestratorMcpService.ts:888-897, TrimmedNonEmptyString); fields this host
/// does not serve yet are refused, not ignored; a keyed retry names the child's provider, model,
/// options and runtimeMode like the first answer, and options are left out when the child has
/// none.
#[tokio::test]
async fn retries_report_the_childs_engine_and_unserved_fields_are_refused() {
    let w = world().await;
    let (_parent, me) = codex_parent(&w, None).await;
    let before = w.host.store().cards().len();
    let with_model = |model: &str| ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        model: Some(model.into()),
        ..thread_start_input("x")
    };
    assert_eq!(
        refusal(
            w.host
                .mcp()
                .thread_start(&me, with_model("gpt-unlisted"))
                .await
        ),
        (
            "model_unavailable".to_owned(),
            "Model gpt-unlisted is not advertised by provider codex.".to_owned()
        )
    );
    assert_eq!(
        refusal(w.host.mcp().thread_start(&me, with_model("  ")).await).0,
        "invalid_params"
    );
    // continueFrom requires role='review'; unknown continueFrom and unreachable remote machine are
    // refused cleanly before creating a child.
    let no_role_continue: ThreadStartMcpInput =
        serde_json::from_value(serde_json::json!({"task": "x", "continueFrom": "thr_x"})).unwrap();
    assert_eq!(
        refusal(w.host.mcp().thread_start(&me, no_role_continue).await).0,
        "invalid_params"
    );
    let missing_continue: ThreadStartMcpInput = serde_json::from_value(
        serde_json::json!({"task": "x", "role": "review", "continueFrom": "thr_x"}),
    )
    .unwrap();
    assert_eq!(
        refusal(w.host.mcp().thread_start(&me, missing_continue).await).0,
        "thread_not_found"
    );
    let unreachable_machine: ThreadStartMcpInput = serde_json::from_value(
        serde_json::json!({"task": "x", "machine": {"nodeId": "remote", "name": "Remote"}}),
    )
    .unwrap();
    assert_eq!(
        refusal(w.host.mcp().thread_start(&me, unreachable_machine).await).0,
        "peer_unreachable"
    );
    assert_eq!(w.host.store().cards().len(), before, "no child was created");
    // role prefixes the child prompt (GOAT 1 parity) and isolation:'worktree' binds a worktree.
    let repo = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(repo.path())
            .status()
            .unwrap()
            .success()
    );
    let review_worktree: ThreadStartMcpInput = serde_json::from_value(
        serde_json::json!({"task": "review diff", "role": "review", "isolation": "worktree", "cwd": repo.path()}),
    )
    .unwrap();
    let review_res = w.host.mcp().thread_start(&me, review_worktree).await;
    let review_tid = child_of(&review_res);
    let review_child = w.host.store().card(&review_tid).unwrap();
    assert_eq!(
        review_child.workspace.as_ref().map(|w| &w.mode),
        Some(&goat2_contracts::ThreadEnvMode::Worktree)
    );
    let review_lines = w.host.store().read_after(&review_tid, 0).unwrap();
    let review_prompt = review_lines
        .iter()
        .find_map(|l| match &l.event {
            goat2_contracts::LogEvent::InputAccepted(i) => Some(i.text.as_str()),
            _ => None,
        })
        .expect("child should have received its first input");
    assert_eq!(
        review_prompt,
        "Act as the review sub-agent for this task.\n\nreview diff"
    );
    // A Claude child has no options: the answer leaves them out (absent-only, C5-41).
    let keyed = ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        target: target(Some("claudeAgent"), None),
        client_request_id: Some("retry-1".into()),
        ..thread_start_input("x")
    };
    let first = w.host.mcp().thread_start(&me, keyed.clone()).await;
    let again = w.host.mcp().thread_start(&me, keyed).await;
    for (result, retry) in [(first, false), (again, true)] {
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("{result:?}");
        };
        let started = &value["started"];
        assert_eq!(started["providerInstanceId"], "claudeAgent");
        assert_eq!(started["model"], "claude-sonnet-5-5");
        assert!(started.get("options").is_none(), "{started}");
        assert!(started["runtimeMode"].is_string(), "{started}");
        assert_eq!(value.get("deduplicated").is_some(), retry, "{value}");
        serde_json::from_value::<goat2_contracts::ThreadStartMcpStarted>(started.clone()).unwrap();
    }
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
    let start = |t: Option<ThreadStartMcpTarget>| ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: "x".into(),
        target: t,
        ..thread_start_input("")
    };
    let card = |r: &SurfaceResult| w.host.store().card(&child_of(r)).unwrap();
    let high = vec![("reasoningEffort".to_owned(), "high".to_owned())];
    // Inherited on the same instance and model.
    let r = w.host.mcp().thread_start(&me, start(None)).await;
    assert_eq!(options_of(&card(&r)), high);
    // One id replaced, given as an object (v1 accepts a map or a list).
    let r = w
        .host
        .mcp()
        .thread_start(
            &me,
            start(Some(ThreadStartMcpTarget {
                options: Some(
                    serde_json::from_value::<ThreadStartMcpOptions>(
                        serde_json::json!({"reasoningEffort": "max"}),
                    )
                    .unwrap(),
                ),
                ..thread_start_target()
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
        .mcp()
        .thread_start(
            &me,
            start(Some(ThreadStartMcpTarget {
                options: Some(ThreadStartMcpOptions::List(Vec::new())),
                ..thread_start_target()
            })),
        )
        .await;
    assert!(options_of(&card(&r)).is_empty());
    // Another provider: nothing inherited.
    let r = w
        .host
        .mcp()
        .thread_start(&me, start(target(Some("claudeAgent"), None)))
        .await;
    assert!(options_of(&card(&r)).is_empty());
    // Unknown ids and values outside the descriptor are refused before any child.
    let before = w.host.store().cards().len();
    let (reason, message) = refusal(
        w.host
            .mcp()
            .thread_start(
                &me,
                start(Some(ThreadStartMcpTarget {
                    options: Some(
                        serde_json::from_value::<ThreadStartMcpOptions>(
                            serde_json::json!({"bogus": true, "reasoningEffort": "ultra"}),
                        )
                        .unwrap(),
                    ),
                    ..thread_start_target()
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
        .mcp()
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
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "x".into(),
                    model: Some("gpt-6.1-terra".into()),
                    target: target(None, Some("gpt-6.1-terra")),
                    ..thread_start_input("")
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
    let start = |mode: Option<goat2_contracts::RuntimeMode>| ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: "x".into(),
        runtime_mode: mode,
        ..thread_start_input("")
    };
    let r = w.host.mcp().thread_start(&me, start(None)).await;
    let card = w.host.store().card(&child_of(&r)).unwrap();
    assert_eq!(card.engine.runtime_mode, goat2_contracts::RuntimeMode::Auto);
    let r = w
        .host
        .mcp()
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
            .mcp()
            .thread_start(&me, start(Some(goat2_contracts::RuntimeMode::FullAccess)))
            .await,
    );
    assert_eq!(reason, "runtime_mode_escalation_denied");
    assert_eq!(
        message,
        "Child runtime mode full-access is broader than parent mode auto."
    );
}

/// An agent that copies thread.launch's modelSelection spelling into task.create
/// (target.instanceId) gets the provider it named; GOAT 1's task.create only knew
/// providerInstanceId (OrchestratorMcpService.ts:796-880), and GOAT 2 refused instanceId with
/// "unknown field". Through goat_call, as agents send it. Two different instances, or the other
/// tool's key, are refused before anything starts, with the right shape in the message.
#[tokio::test]
async fn task_create_reads_target_instance_id_as_the_provider() {
    use goat2_host::api::{LAUNCH_MODEL_EXAMPLE, TASK_TARGET_EXAMPLE};
    use serde_json::json;
    let w = world().await;
    let (parent, _me) = codex_parent(&w, None).await;
    let token = w
        .codex
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == parent => Some(mcp_token),
            _ => None,
        })
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let mcp: Arc<dyn McpHost> = Arc::new(goat2_host_mcp_dispatch::McpSurface(w.host.clone()));
    tokio::spawn(axum::serve(listener, goat2_host::mcp::router(mcp)).into_future());
    let call = |path: &'static str, args: serde_json::Value| {
        let (url, token) = (url.clone(), token.clone());
        async move {
            let res = reqwest::Client::new()
                .post(&url)
                .bearer_auth(&token)
                .header("accept", "application/json, text/event-stream")
                .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                    "params":{"name":"goat_call","arguments":{"path":path,"args":args}}}))
                .send()
                .await
                .unwrap();
            assert!(res.status().is_success());
            let body: serde_json::Value = res.json().await.unwrap();
            // The envelope is always the JSON in content[0].text; structuredContent repeats it only for replies up to
            // STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES (an invalid_params error with thread.start's schema is larger).
            let result = &body["result"];
            let text = result["content"][0]["text"].as_str().unwrap();
            let envelope: serde_json::Value = serde_json::from_str(text).unwrap();
            if let Some(structured) = result.get("structuredContent") {
                assert_eq!(
                    *structured, envelope,
                    "{path}: structuredContent differs from the text"
                );
            }
            assert_eq!(
                result["isError"],
                envelope["status"] == "error",
                "{path}: {envelope}"
            );
            envelope
        }
    };

    let started = call(
        "task.create",
        json!({"task": "summarize the log", "clientRequestId": "alias-1", "target": {
            "instanceId": "antigravity", "model": "gemini-3-pro",
            "options": [{ "id": "thinking", "value": "high" }]}}),
    )
    .await;
    assert_eq!(started["status"], "ok", "{started}");
    assert_eq!(
        started["value"]["started"]["providerInstanceId"],
        "antigravity"
    );
    let child = started["value"]["started"]["childThreadId"]
        .as_str()
        .unwrap();
    let card = w
        .host
        .store()
        .card(&ThreadId::new(child.to_owned()))
        .unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "antigravity");
    assert_eq!(card.engine.model_selection.model, "gemini-3-pro");
    assert_eq!(
        options_of(&card),
        vec![("thinking".to_owned(), "high".to_owned())]
    );

    let conflict = json!({"providerInstanceId": "antigravity", "instanceId": "claudeAgent"});
    for (path, args, says, shape) in [
        (
            "task.create",
            json!({"task": "x", "target": conflict}),
            "name different provider instances",
            TASK_TARGET_EXAMPLE,
        ),
        (
            "thread.start",
            json!({"task": "x", "target": conflict}),
            "name different provider instances",
            TASK_TARGET_EXAMPLE,
        ),
        (
            "task.create",
            json!({"task": "x", "modelSelection": {"instanceId": "antigravity", "model": "m"}}),
            "task.create has no modelSelection",
            TASK_TARGET_EXAMPLE,
        ),
        (
            "thread.launch",
            json!({"title": "t", "modelSelection": {"instanceId": "antigravity",
                "providerInstanceId": "claudeAgent", "model": "m"}}),
            "name different provider instances",
            LAUNCH_MODEL_EXAMPLE,
        ),
        (
            "thread.launch",
            json!({"title": "t", "target": {"providerInstanceId": "antigravity"}}),
            "thread.launch has no target",
            LAUNCH_MODEL_EXAMPLE,
        ),
    ] {
        let out = call(path, args).await;
        assert_eq!(out["error"]["reason"], "invalid_params", "{path}: {out}");
        let message = out["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{path}: {message}");
        assert!(message.contains(shape), "{path}: {message}");
        assert!(!message.contains("claudeAgent"), "{path}: {message}");
    }
}
