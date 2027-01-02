//! Fail-first tests for Codex `thread/resume` -> `thread/fork` auto-fallback on
//! `modelProviderMismatch`, verifying history preservation, confinement/config preservation, and
//! non-mismatch error non-fallback.

use super::test_actor::{TestActor, test_actor};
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

    let TestActor {
        mut actor,
        commands,
        events: mut event_rx,
        busy,
        goal_ready,
        redact,
        output_redaction,
        hooks_gen,
        force_stop,
        ..
    } = test_actor(conn.clone(), inbound);
    actor.spec_thread = ThreadId::from("thr-live-decline");
    actor.cwd = "/tmp/resume-cwd".into();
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
        program: None,
        ended: Default::default(),
        force_stop,
        child: Default::default(),
        answered_secrets: Default::default(),
        native_skills: None,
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

#[tokio::test]
async fn resume_of_a_session_put_away_in_codex_says_how_to_go_on_and_forks_nothing() {
    let id = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";
    for (codex_says, goat_says) in [
        (format!("session {id} is archived"), "Unarchive it in Codex"),
        (
            format!("no rollout found for thread id {id}"),
            "Start a new thread",
        ),
    ] {
        let refusal = json!({"code": -32600, "message": codex_says});
        let spec = resume_spec("gpt-6.1-terra", id);
        let (opened, requests, _) =
            run_resume_script_with_diagnostics(spec, false, refusal, None).await;
        let (stage, message) = opened.expect_err("Codex refused the resume");
        assert_eq!(stage, "thread/resume");
        assert!(message.contains(goat_says), "{message}");
        assert!(
            requests.iter().all(|r| r["method"] != "thread/fork"),
            "{requests:?}"
        );
    }
}

/// The kill does not wait for the driver: here one that never runs again, as when it waits for a
/// file on a disk that does not answer.
#[cfg(unix)]
#[tokio::test]
async fn a_forced_stop_ends_the_process_while_the_driver_is_stuck() {
    let (client_to_server, _server_from_client) = tokio::io::duplex(1024);
    let (_server_to_client, client_from_server) = tokio::io::duplex(1024);
    let (conn, inbound) = Connection::start_with(
        client_to_server,
        client_from_server,
        None,
        TransportConfig::default(),
    );
    let mut launch = Launch::new("/bin/sh")
        .arg("-c")
        .arg("trap '' TERM; echo ready; while :; do sleep 1; done");
    launch.kill_grace = Duration::from_secs(30);
    let mut child = ChildProcess::start(&launch).await.unwrap();
    let mut line = String::new();
    let mut output = tokio::io::BufReader::new(child.take_stdout().unwrap());
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::io::AsyncBufReadExt::read_line(&mut output, &mut line),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(line, "ready\n");
    let pgid = child.pid();
    let stuck = test_actor(conn.clone(), inbound);
    *stuck.actor.child.lock().await = Some(child);
    let session = CodexSession {
        commands: stuck.commands,
        busy: stuck.busy,
        goal_delivery: Arc::new(std::sync::Mutex::new(GoalDelivery::default())),
        goal_ready: stuck.goal_ready,
        pgid,
        redact: stuck.redact,
        output_redaction: stuck.output_redaction,
        conn,
        cwd: "/tmp".into(),
        thread_id: ThreadId::from("thr-stuck"),
        codex_thread_id: "thr-live".into(),
        hooks_gen: stuck.hooks_gen,
        spawn_hooks_gen: 0,
        program: None,
        ended: Default::default(),
        force_stop: stuck.force_stop,
        child: Arc::clone(&stuck.actor.child),
        answered_secrets: Default::default(),
        native_skills: None,
    };
    let started = std::time::Instant::now();
    session.force_shutdown("stopped by force").await;
    let took = started.elapsed();
    let alive = crate::process::group_exists(pgid);
    drop(stuck.actor);
    assert!(!alive, "the process outlived a forced stop");
    assert!(took < Duration::from_secs(5), "{took:?}");
}
