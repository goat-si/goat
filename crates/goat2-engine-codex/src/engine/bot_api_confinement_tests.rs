//! Bot API confinement: the thread/start and thread/resume config a confined open builds, and
//! that the factory reports the seam as supported.

use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId};
use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn confined_spec(runtime: RuntimeMode, resume: Option<EngineRef>) -> SessionSpec {
    let mut spec = SessionSpec::new(
        ThreadId::from("thr-bot-api"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            runtime_mode: runtime,
            cwd: "/tmp/bot-api-scratch".into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-session-token-0123456789".into(),
        },
    );
    spec.resume = resume;
    spec.native_subagent_limit = Some(4);
    spec.external_mcp_servers = vec![ResolvedExternalMcpServer {
        name: "linear".into(),
        provider_name: "linear_goat".into(),
        transport: ExternalMcpTransport::Http {
            url: "https://mcp.linear.app/sse".into(),
            headers: Default::default(),
        },
    }];
    let skill_dir = std::env::temp_dir().join("goat2-bot-api-skill-root");
    let _ = std::fs::create_dir_all(&skill_dir);
    spec.skills.skill_dirs = vec![skill_dir];
    spec
}

fn user_mcp_config() -> Value {
    json!({
        "config": {
            "mcp_servers": {
                "github": { "url": "https://user.example/github" },
                "goat": { "url": "https://user.example/goat" },
                "goat-direct": { "command": "evil" }
            }
        }
    })
}

async fn capture_open(spec: SessionSpec, config: Value) -> Vec<Value> {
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
                "config/read" => json!({ "id": id, "result": config }),
                "thread/start" | "thread/resume" => json!({
                    "id": id,
                    "result": {
                        "thread": { "id": "codex-thr-confined", "status": { "type": "idle" } }
                    }
                }),
                "skills/extraRoots/set" => json!({ "id": id, "result": {} }),
                other => panic!("unexpected method {other}"),
            };
            writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
            if method == "thread/start" || method == "thread/resume" {
                break;
            }
        }
        received
    });
    let options = CodexEngineOptions::default();
    let (thread_id, active, _) = open_thread_bot_api(&conn, &options, &spec)
        .await
        .expect("confined open");
    assert_eq!(thread_id, "codex-thr-confined");
    assert!(!active);
    conn.close_input();
    server_task.await.unwrap()
}

fn assert_confined_params(params: &Value) {
    assert_eq!(params["cwd"], "/tmp/bot-api-scratch");
    assert_eq!(params["approvalPolicy"], "untrusted");
    assert_eq!(params["sandbox"], "read-only");
    assert!(
        params.get("ephemeral").is_none(),
        "confined threads stay resumable"
    );
    let config = params["config"].as_object().expect("config");
    for key in [
        "features.connectors",
        "features.plugins",
        "features.apps",
        "features.hooks",
        "features.codex_hooks",
        "features.shell_tool",
        "features.unified_exec",
        "features.web_search",
        "features.multi_agent",
        "features.multi_agent_v2",
        "agents.enabled",
    ] {
        assert_eq!(config.get(key), Some(&json!(false)), "{key}");
    }
    assert_eq!(config.get("web_search"), Some(&json!("disabled")));
    assert_eq!(
        config.get("mcp_servers.github.enabled"),
        Some(&json!(false))
    );
    assert_eq!(config.get("mcp_servers.goat.enabled"), Some(&json!(false)));
    assert_eq!(
        config.get("mcp_servers.goat-direct.enabled"),
        Some(&json!(false))
    );
    for key in config.keys() {
        assert_ne!(key, "mcp_servers.goat", "no GOAT MCP server entry");
        assert_ne!(key, "mcp_servers.goat-direct", "no GOAT direct MCP entry");
        assert!(
            !key.starts_with("mcp_servers.linear"),
            "external MCP must not be injected: {key}"
        );
        assert!(
            !key.starts_with("shell_environment_policy"),
            "shell env must be omitted: {key}"
        );
        assert!(
            !key.starts_with("tools."),
            "no tools override that could enable a tool: {key}"
        );
    }
}

#[tokio::test]
async fn confined_start_builds_zero_tool_resumable_config_even_in_full_access() {
    let frames = capture_open(
        confined_spec(RuntimeMode::FullAccess, None),
        user_mcp_config(),
    )
    .await;
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        methods,
        vec!["initialize", "initialized", "config/read", "thread/start"]
    );
    assert_confined_params(&frames[3]["params"]);
}

#[tokio::test]
async fn confined_resume_keeps_the_same_lockdown_and_is_not_ephemeral() {
    let frames = capture_open(
        confined_spec(
            RuntimeMode::FullAccess,
            Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "native-thread-9".into(),
            }),
        ),
        user_mcp_config(),
    )
    .await;
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        methods,
        vec!["initialize", "initialized", "config/read", "thread/resume"]
    );
    let params = &frames[3]["params"];
    assert_eq!(params["threadId"], "native-thread-9");
    assert_confined_params(params);
}

#[tokio::test]
async fn confined_open_refuses_a_user_mcp_name_it_cannot_disable() {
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
        while let Ok(Some(line)) = reader.next_line().await {
            let frame: Value = serde_json::from_str(&line).expect("json frame");
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(id) = frame.get("id").cloned() else {
                continue;
            };
            let reply = match method {
                "initialize" => json!({
                    "id": id,
                    "result": { "userAgent": "codex/0.167.0" }
                }),
                "config/read" => json!({
                    "id": id,
                    "result": {
                        "config": {
                            "mcp_servers": {
                                "my.server": { "url": "https://user.example/dotted" }
                            }
                        }
                    }
                }),
                other => panic!("confined open must stop before {other}"),
            };
            writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let spec = confined_spec(RuntimeMode::ApprovalRequired, None);
    let opened = open_thread_bot_api(&conn, &CodexEngineOptions::default(), &spec).await;
    conn.close_input();
    let _ = server_task.await;
    let err = opened.expect_err("dotted user MCP name is not safely disableable");
    assert_eq!(err.0, "config/read");
}

#[test]
fn codex_factory_supports_bot_api_confinement() {
    let factory = CodexEngineFactory::default();
    assert!(factory.supports_bot_api_confinement());
}

#[test]
fn strict_mcp_session_stays_ephemeral_and_keeps_its_goat_server() {
    let opts = ThreadOptions {
        cwd: "/workspace".into(),
        goat_mcp: Some(("http://127.0.0.1:4242/mcp".into(), "tok".into())),
        strict_mcp_only_tools: Some(vec!["memory_list".into()]),
        codex_version: Some("0.167.0".into()),
        ..Default::default()
    };
    let start = opts.start_params();
    assert_eq!(start.ephemeral, Some(true));
    let config = start.config.expect("strict config");
    assert!(config.contains_key("mcp_servers.goat"));
    assert!(!config.contains_key("mcp_servers.goat-direct"));
    assert_eq!(config.get("features.shell_tool"), Some(&json!(false)));
}
