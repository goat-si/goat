use super::*;
use crate::compaction::{
    ASYNC_COMPACTION_FEATURE_KEY, AUTO_COMPACT_TOKEN_LIMIT_KEY, AsyncCompactionLatch,
};
use crate::engine::start::{CompactionContext, open_thread_with_compaction};
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId};
use goat2_engine_api::McpEndpoint;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn sample_spec(cwd: &str) -> SessionSpec {
    SessionSpec::new(
        ThreadId::from("thr-compaction-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-session-token-0123456789".into(),
        },
    )
}

async fn run_mock_open(
    user_agent: &str,
    spec: &SessionSpec,
    ctx: &CompactionContext<'_>,
    reject_async_compaction: bool,
) -> Vec<Value> {
    let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
    let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
    let (conn, _inbound) = Connection::start_with(
        client_to_server,
        client_from_server,
        None,
        TransportConfig::default(),
    );
    let ua = user_agent.to_owned();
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
            let has_async = frame
                .pointer("/params/config/features.async_compaction")
                .is_some();
            received.push(frame);
            let Some(id) = id else {
                continue;
            };
            let reply = match method.as_str() {
                "initialize" => json!({ "id": id, "result": { "userAgent": ua } }),
                "thread/start" | "thread/resume" => {
                    if reject_async_compaction && has_async {
                        json!({
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "unknown feature key `features.async_compaction`"
                            }
                        })
                    } else {
                        let res = json!({
                            "id": id,
                            "result": { "thread": { "id": "codex-thr-1", "status": { "type": "idle" } } }
                        });
                        writer
                            .write_all(format!("{res}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                }
                other => panic!("unexpected method {other}"),
            };
            writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
        received
    });

    let options = CodexEngineOptions::default();
    let (thread_id, _, _) = open_thread_with_compaction(&conn, &options, spec, ctx)
        .await
        .expect("open_thread_with_compaction succeeds");
    assert_eq!(thread_id, "codex-thr-1");
    conn.close_input();
    server_task.await.unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "goat2-codex-compaction-{label}-{}-{}",
        std::process::id(),
        diagnostic_id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn enables_async_compaction_on_0_163_plus_and_skips_older_versions() {
    let home = temp_dir("ver");
    std::fs::write(home.join("config.toml"), "model_context_window = 200000\n").unwrap();
    let cwd = temp_dir("ver-cwd");
    let spec = sample_spec(&cwd.to_string_lossy());
    let latch = AsyncCompactionLatch::default();
    let ctx = CompactionContext {
        config_home: &home,
        launch_args: &[],
        env_opt_out: false,
        instance_key: "codex-1",
        latch: &latch,
    };

    let frames_new = run_mock_open("codex-cli/0.163.0", &spec, &ctx, false).await;
    let start_cfg = frames_new
        .iter()
        .find(|f| f["method"] == "thread/start")
        .and_then(|f| f.pointer("/params/config"))
        .and_then(Value::as_object)
        .expect("thread/start config");
    assert_eq!(
        start_cfg.get(ASYNC_COMPACTION_FEATURE_KEY),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        start_cfg.get(AUTO_COMPACT_TOKEN_LIMIT_KEY),
        Some(&json!(170_000))
    );

    let frames_old = run_mock_open("codex-cli/0.162.9", &spec, &ctx, false).await;
    let old_cfg = frames_old
        .iter()
        .find(|f| f["method"] == "thread/start")
        .and_then(|f| f.pointer("/params/config"))
        .and_then(Value::as_object)
        .expect("thread/start config");
    assert!(!old_cfg.contains_key(ASYNC_COMPACTION_FEATURE_KEY));
    assert!(!old_cfg.contains_key(AUTO_COMPACT_TOKEN_LIMIT_KEY));

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn respects_config_toml_user_opt_out_and_env_override() {
    let home = temp_dir("optout");
    std::fs::write(
        home.join("config.toml"),
        "[features]\nasync_compaction = false\n",
    )
    .unwrap();
    let cwd = temp_dir("optout-cwd");
    let spec = sample_spec(&cwd.to_string_lossy());
    let latch = AsyncCompactionLatch::default();
    let ctx = CompactionContext {
        config_home: &home,
        launch_args: &[],
        env_opt_out: false,
        instance_key: "codex-1",
        latch: &latch,
    };
    let frames = run_mock_open("codex-cli/0.167.0", &spec, &ctx, false).await;
    let cfg = frames
        .iter()
        .find(|f| f["method"] == "thread/start")
        .and_then(|f| f.pointer("/params/config"))
        .and_then(Value::as_object)
        .expect("config");
    assert!(!cfg.contains_key(ASYNC_COMPACTION_FEATURE_KEY));

    // Env opt-out overrides an otherwise clean home.
    std::fs::write(home.join("config.toml"), "").unwrap();
    let env_ctx = CompactionContext {
        env_opt_out: true,
        ..ctx
    };
    let frames_env = run_mock_open("codex-cli/0.167.0", &spec, &env_ctx, false).await;
    let cfg_env = frames_env
        .iter()
        .find(|f| f["method"] == "thread/start")
        .and_then(|f| f.pointer("/params/config"))
        .and_then(Value::as_object)
        .expect("config");
    assert!(!cfg_env.contains_key(ASYNC_COMPACTION_FEATURE_KEY));

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn rpc_rejection_latches_off_per_instance_and_recovers_without_retry_loop() {
    let home = temp_dir("latch");
    let cwd = temp_dir("latch-cwd");
    let spec = sample_spec(&cwd.to_string_lossy());
    let latch = AsyncCompactionLatch::default();
    let ctx = CompactionContext {
        config_home: &home,
        launch_args: &[],
        env_opt_out: false,
        instance_key: "codex-legacy",
        latch: &latch,
    };

    // First session: thread/start rejects features.async_compaction -> retries once cleanly without it.
    let first_frames = run_mock_open("codex-cli/0.167.0", &spec, &ctx, true).await;
    let starts: Vec<&Value> = first_frames
        .iter()
        .filter(|f| f["method"] == "thread/start")
        .collect();
    assert_eq!(
        starts.len(),
        2,
        "expected initial attempt + 1 fallback retry"
    );
    assert_eq!(
        starts[0].pointer("/params/config/features.async_compaction"),
        Some(&Value::Bool(true))
    );
    assert!(
        starts[1]
            .pointer("/params/config/features.async_compaction")
            .is_none()
    );
    assert!(latch.is_latched_off("codex-legacy"));
    assert!(!latch.is_latched_off("codex-other"));

    // Second session on same instance: omits flag upfront (only 1 thread/start RPC, zero retries).
    let second_frames = run_mock_open("codex-cli/0.167.0", &spec, &ctx, true).await;
    let second_starts: Vec<&Value> = second_frames
        .iter()
        .filter(|f| f["method"] == "thread/start")
        .collect();
    assert_eq!(second_starts.len(), 1);
    assert!(
        second_starts[0]
            .pointer("/params/config/features.async_compaction")
            .is_none()
    );

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&cwd);
}
