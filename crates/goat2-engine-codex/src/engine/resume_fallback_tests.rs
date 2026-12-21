//! Fail-first tests for Codex `thread/resume` -> `thread/fork` auto-fallback on
//! `modelProviderMismatch`, verifying history preservation, confinement/config preservation, and
//! non-mismatch error non-fallback.

use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId};
use goat2_engine_api::McpEndpoint;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn resume_spec(model: &str, resume_id: &str) -> SessionSpec {
    let mut spec = SessionSpec::new(
        ThreadId::from("thr-resume-fallback"),
        EngineConfig {
            additional_workspace_roots: Some(vec!["/tmp/extra-root".into()]),
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: model.into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp/resume-cwd".into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-session-token-0123456789".into(),
        },
    );
    spec.resume = Some(EngineRef {
        driver: EngineDriver::Codex,
        id: resume_id.into(),
    });
    spec
}

async fn run_resume_script_with_diagnostics(
    spec: SessionSpec,
    bot_api_confined: bool,
    resume_error: Value,
    fork_reply: Option<Value>,
) -> (
    Result<(String, bool, Option<bool>), (&'static str, String)>,
    Vec<Value>,
    Vec<CodexDiagnostic>,
) {
    let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
    let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
    let (conn, _inbound) = Connection::start_with(
        client_to_server,
        client_from_server,
        None,
        TransportConfig::default(),
    );
    let server_task = tokio::spawn(async move {
        let mut reader = BufReader::new(server_from_client).lines();
        let mut writer = server_to_client;
        let mut received = Vec::new();
        while let Ok(Some(line)) = reader.next_line().await {
            let frame: Value = serde_json::from_str(&line).expect("json frame");
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let id = frame.get("id").cloned();
            received.push(frame);
            let Some(id) = id else {
                continue;
            };
            let reply = match method.as_str() {
                "initialize" => json!({
                    "id": id,
                    "result": { "userAgent": "codex/0.167.0" }
                }),
                "config/read" => json!({
                    "id": id,
                    "result": {
                        "config": {
                            "mcp_servers": {
                                "user_srv": { "url": "https://user.example/mcp" }
                            }
                        }
                    }
                }),
                "thread/resume" => json!({
                    "id": id,
                    "error": resume_error,
                }),
                "thread/fork" => {
                    let body = fork_reply
                        .clone()
                        .expect("unexpected thread/fork when fork_reply is None");
                    if body.get("error").is_some() {
                        json!({ "id": id, "error": body["error"] })
                    } else {
                        json!({ "id": id, "result": body })
                    }
                }
                other => panic!("unexpected method {other}"),
            };
            writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
            if method == "thread/fork" {
                break;
            }
        }
        received
    });
    let captured = Arc::new(std::sync::Mutex::new(Vec::<CodexDiagnostic>::new()));
    let captured_sink = Arc::clone(&captured);
    let options = CodexEngineOptions {
        diagnostics: Some(Arc::new(move |diag| {
            captured_sink.lock().unwrap().push(diag);
            true
        })),
        ..Default::default()
    };
    let outcome = if bot_api_confined {
        open_thread_bot_api(&conn, &options, &spec).await
    } else {
        open_thread(&conn, &options, &spec).await
    };
    conn.close_input();
    let frames = server_task.await.unwrap();
    let diagnostics = captured.lock().unwrap().clone();
    (outcome, frames, diagnostics)
}

async fn run_resume_script(
    spec: SessionSpec,
    bot_api_confined: bool,
    resume_error: Value,
    fork_reply: Option<Value>,
) -> (
    Result<(String, bool, Option<bool>), (&'static str, String)>,
    Vec<Value>,
) {
    let (outcome, frames, _) =
        run_resume_script_with_diagnostics(spec, bot_api_confined, resume_error, fork_reply).await;
    (outcome, frames)
}

#[tokio::test]
async fn resume_model_provider_mismatch_falls_back_to_thread_fork_preserving_config() {
    let spec = resume_spec("gpt-6-new", "thr-old-provider");
    let resume_error = json!({
        "code": -32600,
        "message": "Cannot resume thread: model provider mismatch",
        "data": {
            "type": "modelProviderMismatch",
            "modelProvider": "openai",
            "currentModelProvider": "azure"
        }
    });
    let fork_reply = json!({
        "thread": { "id": "thr-forked-new", "status": { "type": "idle" } }
    });
    let (outcome, frames) = run_resume_script(spec, false, resume_error, Some(fork_reply)).await;
    let (thread_id, active, _) = outcome.expect("mismatch must auto-fork cleanly");
    assert_eq!(thread_id, "thr-forked-new");
    assert!(!active);

    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|f| f.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        methods,
        vec!["initialize", "initialized", "thread/resume", "thread/fork"]
    );
    let fork_params = &frames[3]["params"];
    assert_eq!(fork_params["threadId"], "thr-old-provider");
    assert_eq!(fork_params["model"], "gpt-6-new");
    assert_eq!(fork_params["cwd"], "/tmp/resume-cwd");
    assert_eq!(fork_params["excludeTurns"], true);
    assert_eq!(
        fork_params["runtimeWorkspaceRoots"],
        json!(["/tmp/resume-cwd", "/tmp/extra-root"])
    );
    let config = fork_params["config"]
        .as_object()
        .expect("fork preserves GOAT MCP config");
    assert!(config.contains_key("mcp_servers.goat"));
    assert!(config.contains_key("mcp_servers.goat-direct"));
}

#[tokio::test]
async fn resume_mismatch_under_bot_api_confinement_preserves_full_lockdown_on_fork() {
    let spec = resume_spec("gpt-6-new", "thr-confined-old");
    let resume_error = json!({
        "code": -32600,
        "message": "modelProviderMismatch",
        "data": {
            "type": "modelProviderMismatch",
            "modelProvider": "openai",
            "currentModelProvider": "gateway"
        }
    });
    let fork_reply = json!({
        "thread": { "id": "thr-confined-forked", "status": { "type": "idle" } }
    });
    let (outcome, frames) = run_resume_script(spec, true, resume_error, Some(fork_reply)).await;
    let (thread_id, _, _) = outcome.expect("confined mismatch must auto-fork cleanly");
    assert_eq!(thread_id, "thr-confined-forked");

    let fork_frame = frames
        .iter()
        .find(|f| f["method"] == "thread/fork")
        .expect("thread/fork sent");
    let params = &fork_frame["params"];
    assert_eq!(params["approvalPolicy"], "untrusted");
    assert_eq!(params["sandbox"], "read-only");
    assert!(params.get("ephemeral").is_none());
    let config = params["config"].as_object().expect("confined config");
    assert_eq!(config.get("features.shell_tool"), Some(&json!(false)));
    assert_eq!(
        config.get("mcp_servers.user_srv.enabled"),
        Some(&json!(false))
    );
    assert!(!config.contains_key("mcp_servers.goat"));
}

#[tokio::test]
async fn policy_conflict_and_unconfigured_provider_errors_never_trigger_fork() {
    for err_type in ["modelProviderPolicyConflict", "modelProviderNotConfigured"] {
        let spec = resume_spec("gpt-6-new", "thr-policy-old");
        let resume_error = json!({
            "code": -32600,
            // Even if message mentions "model provider mismatch", structured data.type wins.
            "message": "model provider mismatch blocked by policy",
            "data": {
                "type": err_type,
                "modelProvider": "openai",
                "requiredModelProvider": "enterprise"
            }
        });
        let (outcome, frames) = run_resume_script(spec, false, resume_error, None).await;
        let (stage, _) = outcome.expect_err("non-mismatch structured type must fail closed");
        assert_eq!(stage, "thread/resume", "{err_type}");
        assert!(
            frames.iter().all(|f| f["method"] != "thread/fork"),
            "{err_type} must never send thread/fork"
        );
    }
}

#[tokio::test]
async fn fork_failure_and_empty_fork_thread_id_surface_clean_errors() {
    let mismatch_err = || {
        json!({
            "code": -32600,
            "message": "modelProviderMismatch"
        })
    };

    // 1. thread/fork returns an RPC error -> propagates under "thread/fork" stage.
    let (outcome, _) = run_resume_script(
        resume_spec("gpt-6-new", "thr-old"),
        false,
        mismatch_err(),
        Some(json!({
            "error": { "code": -32601, "message": "method not found" }
        })),
    )
    .await;
    let (stage, msg) = outcome.expect_err("fork RPC error must fail");
    assert_eq!(stage, "thread/fork");
    assert!(msg.contains("method not found"), "{msg}");

    // 2. thread/fork answers with empty thread id -> fail closed.
    let (outcome, _) = run_resume_script(
        resume_spec("gpt-6-new", "thr-old"),
        false,
        mismatch_err(),
        Some(json!({
            "thread": { "id": "   ", "status": { "type": "idle" } }
        })),
    )
    .await;
    let (stage, msg) = outcome.expect_err("empty forked thread id must fail");
    assert_eq!(stage, "thread/fork");
    assert!(msg.contains("without a thread id"), "{msg}");
}

#[tokio::test]
async fn resume_active_writer_conflict_falls_back_to_thread_fork_preserving_config() {
    let spec = resume_spec("gpt-6-new", "thr-busy-writer");
    let resume_error = json!({
        "code": -32600,
        "message": "thread thr-busy-writer already has an active writer"
    });
    let fork_reply = json!({
        "thread": { "id": "thr-forked-writer", "status": { "type": "idle" } }
    });
    let (outcome, frames, diagnostics) =
        run_resume_script_with_diagnostics(spec, false, resume_error, Some(fork_reply)).await;
    let (thread_id, active, _) = outcome.expect("active writer conflict must auto-fork cleanly");
    assert_eq!(thread_id, "thr-forked-writer");
    assert!(!active);

    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|f| f.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        methods,
        vec!["initialize", "initialized", "thread/resume", "thread/fork"]
    );
    let fork_params = &frames[3]["params"];
    assert_eq!(fork_params["threadId"], "thr-busy-writer");
    assert_eq!(fork_params["model"], "gpt-6-new");
    assert_eq!(fork_params["cwd"], "/tmp/resume-cwd");
    assert_eq!(fork_params["excludeTurns"], true);
    assert_eq!(
        fork_params["runtimeWorkspaceRoots"],
        json!(["/tmp/resume-cwd", "/tmp/extra-root"])
    );
    let config = fork_params["config"]
        .as_object()
        .expect("fork preserves GOAT MCP config");
    assert!(config.contains_key("mcp_servers.goat"));
    assert!(config.contains_key("mcp_servers.goat-direct"));

    assert!(
        diagnostics.iter().any(|d| d.what == "resume_fallback"
            && d.text.to_ascii_lowercase().contains("active writer")),
        "expected resume_fallback diagnostic for active writer conflict: {diagnostics:?}"
    );
}

#[tokio::test]
async fn resume_active_writer_conflict_under_bot_api_confinement_preserves_lockdown_on_fork() {
    let spec = resume_spec("gpt-6-new", "thr-confined-busy");
    let resume_error = json!({
        "code": -32600,
        "message": "thread thr-confined-busy already has an active writer"
    });
    let fork_reply = json!({
        "thread": { "id": "thr-confined-forked-writer", "status": { "type": "idle" } }
    });
    let (outcome, frames) = run_resume_script(spec, true, resume_error, Some(fork_reply)).await;
    let (thread_id, _, _) = outcome.expect("confined active writer conflict must auto-fork");
    assert_eq!(thread_id, "thr-confined-forked-writer");

    let fork_frame = frames
        .iter()
        .find(|f| f["method"] == "thread/fork")
        .expect("thread/fork sent");
    let params = &fork_frame["params"];
    assert_eq!(params["approvalPolicy"], "untrusted");
    assert_eq!(params["sandbox"], "read-only");
    assert!(params.get("ephemeral").is_none());
    let config = params["config"].as_object().expect("confined config");
    assert_eq!(config.get("features.shell_tool"), Some(&json!(false)));
    assert_eq!(
        config.get("mcp_servers.user_srv.enabled"),
        Some(&json!(false))
    );
    assert!(!config.contains_key("mcp_servers.goat"));
}

#[tokio::test]
async fn resume_active_writer_fork_failure_surfaces_actionable_conflict_message() {
    let active_writer_err = || {
        json!({
            "code": -32600,
            "message": "thread thr-busy already has an active writer"
        })
    };

    // 1. thread/fork returns a non-conflict RPC error -> surfaces actionable active-writer guidance.
    let (outcome, _) = run_resume_script(
        resume_spec("gpt-6-new", "thr-busy"),
        false,
        active_writer_err(),
        Some(json!({
            "error": { "code": -32601, "message": "method not found" }
        })),
    )
    .await;
    let (stage, msg) = outcome.expect_err("fork RPC error must fail");
    assert_eq!(stage, "thread/fork");
    let lower = msg.to_ascii_lowercase();
    assert!(
        lower.contains("another client")
            && lower.contains("active writer")
            && lower.contains("method not found"),
        "{msg}"
    );

    // 2. thread/fork returns an empty thread id -> surfaces actionable active-writer guidance.
    let (outcome, _) = run_resume_script(
        resume_spec("gpt-6-new", "thr-busy"),
        false,
        active_writer_err(),
        Some(json!({
            "thread": { "id": "  ", "status": { "type": "idle" } }
        })),
    )
    .await;
    let (stage, msg) = outcome.expect_err("empty forked thread id must fail");
    assert_eq!(stage, "thread/fork");
    let lower = msg.to_ascii_lowercase();
    assert!(
        lower.contains("another client")
            && lower.contains("active writer")
            && lower.contains("without a thread id"),
        "{msg}"
    );
}

#[tokio::test]
async fn resume_unstructured_provider_mismatch_falls_back_unless_policy_excluded() {
    let (outcome, frames) = run_resume_script(
        resume_spec("gpt-6-new", "thr-unstructured"),
        false,
        json!({
            "code": -32600,
            "message": "Cannot resume thread: provider mismatch"
        }),
        Some(json!({
            "thread": { "id": "thr-forked-unstructured", "status": { "type": "idle" } }
        })),
    )
    .await;
    let (thread_id, _, _) = outcome.expect("unstructured provider mismatch must auto-fork");
    assert_eq!(thread_id, "thr-forked-unstructured");
    assert!(frames.iter().any(|f| f["method"] == "thread/fork"));

    let (outcome, frames) = run_resume_script(
        resume_spec("gpt-6-new", "thr-policy-unstructured"),
        false,
        json!({
            "code": -32600,
            "message": "provider mismatch",
            "data": { "type": "modelProviderPolicyConflict" }
        }),
        None,
    )
    .await;
    let (stage, _) = outcome.expect_err("policy conflict must fail closed");
    assert_eq!(stage, "thread/resume");
    assert!(frames.iter().all(|f| f["method"] != "thread/fork"));
}

async fn run_live_active_writer_decline(expected_method: &'static str, prompt: &str) {
    let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
    let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
    let (conn, inbound) = Connection::start_with(
        client_to_server,
        client_from_server,
        None,
        TransportConfig::default(),
    );
    let server_task = tokio::spawn(async move {
        let mut reader = BufReader::new(server_from_client).lines();
        let mut writer = server_to_client;
        let mut saw_expected = false;
        while let Ok(Some(line)) = reader.next_line().await {
            let frame: Value = serde_json::from_str(&line).expect("json frame");
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(id) = frame.get("id").cloned() else {
                continue;
            };
            if method == "config/read" {
                let reply = json!({
                    "id": id,
                    "result": { "config": {} }
                });
                writer
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                continue;
            }
            if method == expected_method {
                saw_expected = true;
                let reply = json!({
                    "id": id,
                    "error": {
                        "code": -32600,
                        "message": "thread thr-live already has an active writer"
                    }
                });
                writer
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                // Keep the server pipe open until Actor::exit closes stdin, mirroring a live
                // codex app-server that stays alive after declining with -32600.
                continue;
            }
            panic!("unexpected rpc method {method}");
        }
        assert!(
            saw_expected,
            "expected mock server to observe {expected_method}"
        );
    });

    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, mut event_rx) = mpsc::unbounded_channel();
    let (internal, internal_rx) = mpsc::unbounded_channel();
    let (goal_knowledge, goal_ready) = tokio::sync::watch::channel(GoalKnowledge::Pending);
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hooks_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let hooks_generations = Arc::new(crate::hooks::HooksGenerations::default());
    let hook_trust = hook_trust::HookTrust::new(hooks_generations, Path::new("/tmp"));
    let options = CodexEngineOptions::default();
    let redact = Redactor::default();
    let output_redaction = crate::output::OutputRedaction::new("", &[]);
    let actor = Actor {
        audio: Default::default(),
        busy: busy.clone(),
        codex_zone: jiff::tz::TimeZone::UTC,
        rejected: Arc::new(crate::auth::Rejections::default()),
        instance: "codex".into(),
        redact: redact.clone(),
        output_redaction: output_redaction.clone(),
        options: options.clone(),
        spec_thread: ThreadId::from("thr-live-decline"),
        cwd: "/tmp/resume-cwd".into(),
        additional_workspace_roots: Vec::new(),
        context: None,
        process_generation: 1,
        codex_thread: "thr-live".into(),
        runtime_mode: RuntimeMode::FullAccess,
        child: None,
        conn: conn.clone(),
        inbound,
        commands: command_rx,
        internal,
        internal_rx,
        events,
        owned: None,
        settled: VecDeque::new(),
        dispatch: None,
        next_attempt: 0,
        interrupt_pending: false,
        native_running: None,
        thread_active: false,
        goal_active: false,
        goal_knowledge,
        goal_revision: 0,
        goal_delivery: Arc::new(std::sync::Mutex::new(GoalDelivery::default())),
        held_goal: None,
        goal_activating: false,
        goal_activation_stopped: false,
        goal_activation_generation: 0,
        stopped_goal_activations: HashSet::new(),
        goal_pausing: 0,
        next_direct_goal: 0,
        direct_goals: HashMap::new(),
        last_finished_host_turn: None,
        turn_aliases: VecDeque::new(),
        allowance_epoch: 0,
        resume_busy: false,
        status_gen: 0,
        stopped_turns: HashSet::new(),
        usage: Default::default(),
        usage_route: UsageRouteState::Pending,
        subagents: crate::subagents::Subagents::default(),
        early: Vec::new(),
        pending: HashMap::new(),
        allowance: SessionAllowance::default(),
        subagent_allowances: HashMap::new(),
        file_change_kinds: HashMap::new(),
        steers: HashMap::new(),
        next_steer: 0,
        stop_deadline: None,
        late_stops: HashMap::new(),
        late_deferred: HashSet::new(),
        idle_deadline: None,
        terminals: terminal_watch::TerminalWatch::new(options.terminal_recheck, true),
        native_code_mode_reported: None,
        start_hold: None,
        strict_mcp_only_tools: None,
        bot_api_confined: false,
        hook_trust,
        configured_settings: None,
        last_turn_settings: None,
        exited: false,
    };
    tokio::spawn(actor.run());
    let session = CodexSession {
        commands,
        busy,
        goal_delivery: Arc::new(std::sync::Mutex::new(GoalDelivery::default())),
        goal_ready,
        pgid: 0,
        redact,
        output_redaction,
        conn,
        cwd: "/tmp/resume-cwd".into(),
        thread_id: ThreadId::from("thr-live-decline"),
        codex_thread_id: "thr-live".into(),
        hooks_gen,
        spawn_hooks_gen: 0,
    };
    let settings = TurnSettings::new(
        ModelSelection {
            instance_id: ProviderInstanceId::from("codex"),
            model: "gpt-6-new".into(),
            options: None,
        },
        RuntimeMode::FullAccess,
    );
    let input = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Codex, prompt, false),
        input_id: InputId::new("in-1"),
        text: prompt.into(),
        attachments: Vec::new(),
    }];
    let res = session.start_turn(input, &settings).await;
    match res {
        TurnStartResult::Declined { reason } => {
            let lower = reason.to_ascii_lowercase();
            assert!(
                lower.contains("another client") && lower.contains("active writer"),
                "{expected_method}: expected actionable active writer reason, got: {reason}"
            );
        }
        other => panic!("{expected_method}: expected Declined, got {other:?}"),
    }
    let exited = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match event_rx.recv().await {
                Some(EngineEvent::Exited { reason }) => return reason,
                Some(_) => continue,
                None => panic!("{expected_method}: event stream closed without Exited"),
            }
        }
    })
    .await
    .expect("session must exit after active writer decline");
    assert!(
        exited.to_ascii_lowercase().contains("active writer"),
        "{expected_method}: expected active writer exit reason, got: {exited}"
    );
    server_task.await.unwrap();
}

#[tokio::test]
async fn live_session_exits_on_turn_start_and_compact_active_writer_decline() {
    run_live_active_writer_decline("turn/start", "hello").await;
    run_live_active_writer_decline("thread/compact/start", "/compact").await;
}
