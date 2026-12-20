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

async fn run_resume_script(
    spec: SessionSpec,
    bot_api_confined: bool,
    resume_error: Value,
    fork_reply: Option<Value>,
) -> (
    Result<(String, bool, Option<bool>), (&'static str, String)>,
    Vec<Value>,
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
    let options = CodexEngineOptions::default();
    let outcome = if bot_api_confined {
        open_thread_bot_api(&conn, &options, &spec).await
    } else {
        open_thread(&conn, &options, &spec).await
    };
    conn.close_input();
    let frames = server_task.await.unwrap();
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
