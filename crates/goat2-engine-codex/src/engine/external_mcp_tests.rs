use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId};
use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn sample_spec(servers: Vec<ResolvedExternalMcpServer>, resume: Option<EngineRef>) -> SessionSpec {
    SessionSpec {
        resume,
        external_mcp_servers: servers,
        ..SessionSpec::new(
            ThreadId::from("thr-mcp-1"),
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
                cwd: "/tmp/workspace".into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-session-token-0123456789".into(),
            },
        )
    }
}

async fn run_open_thread_with_mock(
    spec: SessionSpec,
    config_read_reply: Option<Result<Value, Value>>,
) -> Vec<Value> {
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
                "initialize" => json!({ "id": id, "result": { "userAgent": "codex-test" } }),
                "config/read" => match &config_read_reply {
                    Some(Ok(result)) => json!({ "id": id, "result": result }),
                    Some(Err(err)) => json!({ "id": id, "error": err }),
                    None => panic!("unexpected config/read"),
                },
                "thread/start" | "thread/resume" => {
                    let res = json!({
                        "id": id,
                        "result": { "thread": { "id": "codex-thr-1", "status": { "type": "idle" } } }
                    });
                    writer
                        .write_all(format!("{res}\n").as_bytes())
                        .await
                        .unwrap();
                    continue;
                }
                methods::THREAD_MEMORY_MODE_SET => json!({ "id": id, "result": {} }),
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
    let (thread_id, active, _native_code_mode) = open_thread(&conn, &options, &spec)
        .await
        .expect("open_thread succeeds");
    assert_eq!(thread_id, "codex-thr-1");
    assert!(!active);
    conn.close_input();
    server_task.await.unwrap()
}

#[tokio::test]
async fn injects_stdio_and_http_skips_conflicts_and_preserves_builtin_goat() {
    let servers = vec![
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("API_KEY".to_owned(), "sk-external-stdio-9999".to_owned()),
                ]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [(
                    "Authorization".to_owned(),
                    "Bearer linear-secret-9999".to_owned(),
                )]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "conflict".into(),
            provider_name: "conflict_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://conflict.example/mcp".into(),
                headers: Default::default(),
            },
        },
        // Defense-in-depth collision attempt with built-in "goat".
        ResolvedExternalMcpServer {
            name: "goat".into(),
            provider_name: "GOAT".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        },
    ];

    let frames = run_open_thread_with_mock(
        sample_spec(servers, None),
        Some(Ok(json!({
            "config": {
                "mcp_servers": {
                    "conflict_goat": { "url": "https://user-owned.example/mcp" }
                }
            }
        }))),
    )
    .await;

    let methods_seen: Vec<&str> = frames
        .iter()
        .filter_map(|f| f.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        methods_seen,
        vec!["initialize", "initialized", "config/read", "thread/start"]
    );
    assert_eq!(
        frames[2]["params"],
        json!({ "cwd": "/tmp/workspace", "includeLayers": false })
    );

    let config = frames[3]["params"]["config"]
        .as_object()
        .expect("config map");
    assert_eq!(
        config.get("mcp_optional_startup_grace_ms"),
        Some(&json!(10_000))
    );
    assert_eq!(
        config.get("mcp_servers.fs_goat"),
        Some(&json!({
            "command": "npx",
            "args": ["-y", "@mcp/fs"],
            "env": {
                "API_KEY": "sk-external-stdio-9999",
                "DEBUG": "1",
                "GOAT_THREAD_ID": "thr-mcp-1"
            }
        }))
    );
    assert_eq!(
        config.get("mcp_servers.linear_goat"),
        Some(&json!({
            "url": "https://mcp.linear.app/sse",
            "http_headers": {
                "Authorization": "Bearer linear-secret-9999"
            }
        }))
    );
    assert!(!config.contains_key("mcp_servers.conflict_goat"));
    assert!(!config.contains_key("mcp_servers.GOAT"));
    assert_eq!(
        config.get("mcp_servers.goat"),
        Some(&json!({
            "url": "http://127.0.0.1:4242/mcp",
            "http_headers": {
                "Authorization": "Bearer goat-session-token-0123456789"
            },
            "disabled_tools": ["goat_describe", "goat_call"],
            "tool_timeout_sec": 3900
        }))
    );
    assert_eq!(
        config.get("mcp_servers.goat-direct"),
        Some(&json!({
            "url": "http://127.0.0.1:4242/mcp",
            "http_headers": {
                "Authorization": "Bearer goat-session-token-0123456789"
            },
            "enabled_tools": ["goat_describe", "goat_call"],
            "omit_tools_from": ["code_mode", "deferred"],
            "tool_timeout_sec": 3900
        }))
    );
}

#[tokio::test]
async fn config_read_error_or_non_object_fails_safe_and_keeps_builtin_goat() {
    let server = ResolvedExternalMcpServer {
        name: "linear".into(),
        provider_name: "linear_goat".into(),
        transport: ExternalMcpTransport::Http {
            url: "https://mcp.linear.app/sse".into(),
            headers: Default::default(),
        },
    };

    // Case 1: RPC error from config/read -> skip all external servers.
    let frames_err = run_open_thread_with_mock(
        sample_spec(vec![server.clone()], None),
        Some(Err(json!({ "code": -32603, "message": "boom" }))),
    )
    .await;
    let cfg_err = frames_err[3]["params"]["config"]
        .as_object()
        .expect("config map");
    assert!(!cfg_err.contains_key("mcp_servers.linear_goat"));
    assert!(!cfg_err.contains_key("mcp_optional_startup_grace_ms"));
    assert!(cfg_err.contains_key("mcp_servers.goat"));

    // Case 2: non-object mcp_servers -> fail-safe skip all external servers.
    let frames_bad = run_open_thread_with_mock(
        sample_spec(vec![server.clone()], None),
        Some(Ok(
            json!({ "config": { "mcp_servers": ["not-an-object"] } }),
        )),
    )
    .await;
    let cfg_bad = frames_bad[3]["params"]["config"]
        .as_object()
        .expect("config map");
    assert!(!cfg_bad.contains_key("mcp_servers.linear_goat"));
    assert!(!cfg_bad.contains_key("mcp_optional_startup_grace_ms"));
    assert!(cfg_bad.contains_key("mcp_servers.goat"));

    // Case 3: absent mcp_servers -> treated as empty map, injects on thread/resume too.
    let frames_resume = run_open_thread_with_mock(
        sample_spec(
            vec![server],
            Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "codex-thr-1".into(),
            }),
        ),
        Some(Ok(json!({ "config": {} }))),
    )
    .await;
    assert_eq!(frames_resume[3]["method"], "thread/resume");
    let cfg_resume = frames_resume[3]["params"]["config"]
        .as_object()
        .expect("config map");
    assert!(cfg_resume.contains_key("mcp_servers.linear_goat"));
    assert_eq!(
        cfg_resume.get("mcp_optional_startup_grace_ms"),
        Some(&json!(10_000))
    );
    assert!(cfg_resume.contains_key("mcp_servers.goat"));
}

#[test]
fn output_redaction_scrubs_real_external_secrets_without_poisoning_benign_values() {
    let servers = [
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("NODE_ENV".to_owned(), "production".to_owned()),
                    (
                        "GITHUB_TOKEN".to_owned(),
                        "ghp_secretcanary123456".to_owned(),
                    ),
                ]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [(
                    "X-Custom-Auth".to_owned(),
                    "linear-header-canary-98765".to_owned(),
                )]
                .into(),
            },
        },
    ];

    let redaction = crate::output::OutputRedaction::new("goat-bearer-01234567", &[])
        .with_extra_secrets(
            servers
                .iter()
                .flat_map(ResolvedExternalMcpServer::redactable_secret_values),
        );
    let mut payload = json!({
        "stdout": "step 1 in production leaked ghp_secretcanary123456 and linear-header-canary-98765"
    });
    redaction.value_in_place(&mut payload);
    assert_eq!(
        payload["stdout"],
        "step 1 in production leaked [redacted] and [redacted]"
    );
}

#[test]
fn redactor_scrubs_opaque_external_mcp_secrets_in_diagnostic_ref_errors_and_events() {
    let servers = [
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("NODE_ENV".to_owned(), "production".to_owned()),
                    ("DB_SECRET".to_owned(), "opaque-db-secret-999".to_owned()),
                ]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [(
                    "X-Custom-Auth".to_owned(),
                    "linear-header-canary-98765".to_owned(),
                )]
                .into(),
            },
        },
    ];

    let redact = Redactor::for_layout(None).with_extra_secrets(
        servers
            .iter()
            .flat_map(ResolvedExternalMcpServer::redactable_secret_values)
            .map(str::to_owned),
    );

    // 1. diagnostic_ref writes scrubbed stderr to the diagnostics sink.
    let recorded = Arc::new(std::sync::Mutex::new(Vec::<CodexDiagnostic>::new()));
    let recorded_sink = Arc::clone(&recorded);
    let options = CodexEngineOptions {
        diagnostics: Some(Arc::new(move |diag| {
            recorded_sink.lock().unwrap().push(diag);
            true
        })),
        ..CodexEngineOptions::default()
    };
    let suffix = diagnostic_ref(
        &options,
        &redact,
        "thr-1",
        "start",
        "step 1 in production failed with opaque-db-secret-999 and linear-header-canary-98765",
    );
    assert!(suffix.contains("details: diag "), "{suffix}");
    let diags = recorded.lock().unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(
        diags[0].text,
        "step 1 in production failed with [redacted] and [redacted]"
    );

    // 2. redact_error scrubs opaque secrets while preserving benign "1" / "production".
    let err = redact_error(
        &redact,
        EngineError::StartFailed(
            "step 1 in production: opaque-db-secret-999 / linear-header-canary-98765".into(),
        ),
    );
    assert_eq!(
        err,
        EngineError::StartFailed("step 1 in production: [redacted] / [redacted]".into())
    );

    // 3. redact_event scrubs text deltas, failed turn reasons, and exited reasons.
    let delta = redact_event(
        &redact,
        EngineEvent::TextDelta {
            turn_id: "t1".into(),
            item_id: ItemId::from("i1"),
            text: "step 1 in production: opaque-db-secret-999".into(),
        },
    );
    assert_eq!(
        delta,
        EngineEvent::TextDelta {
            turn_id: "t1".into(),
            item_id: ItemId::from("i1"),
            text: "step 1 in production: [redacted]".into(),
        }
    );
    let exited = redact_event(
        &redact,
        EngineEvent::Exited {
            reason: "step 1 in production crashed: linear-header-canary-98765".into(),
        },
    );
    assert_eq!(
        exited,
        EngineEvent::Exited {
            reason: "step 1 in production crashed: [redacted]".into(),
        }
    );
}

#[test]
fn dotted_and_empty_provider_names_are_rejected_in_filter_and_thread_options() {
    let bad = vec![
        ResolvedExternalMcpServer {
            name: "smuggle".into(),
            provider_name: "goat.url".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        },
        ResolvedExternalMcpServer {
            name: "empty".into(),
            provider_name: String::new(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        },
    ];
    let (kept, skipped) = filter_external_mcp_servers(&bad, Some(None));
    assert!(kept.is_empty());
    assert_eq!(skipped, vec!["goat.url", ""]);

    // Even if passed directly to ThreadOptions bypassing filter, dotted/empty keys are dropped.
    let opts = ThreadOptions {
        cwd: "/tmp".into(),
        goat_mcp: Some(("http://127.0.0.1:4242/mcp".into(), "tok".into())),
        external_mcp: bad,
        ..Default::default()
    };
    let params = opts.start_params();
    let config = params.config.expect("goat config present");
    assert!(!config.contains_key("mcp_servers.goat.url"));
    assert!(!config.contains_key("mcp_servers."));
    assert!(!config.contains_key("mcp_optional_startup_grace_ms"));
    assert!(config.contains_key("mcp_servers.goat"));
}

#[test]
fn external_mcp_filters_case_insensitively_and_sanitizes_env_and_http_headers() {
    let servers = vec![
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "Linear_Goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [
                    ("".to_owned(), "blank-ignored".to_owned()),
                    ("   ".to_owned(), "space-ignored".to_owned()),
                    ("Authorization".to_owned(), "Bearer first-token".to_owned()),
                    ("authorization".to_owned(), "Bearer second-token".to_owned()),
                    ("  X-Custom ".to_owned(), "value-1".to_owned()),
                    ("x-custom".to_owned(), "value-2".to_owned()),
                ]
                .into(),
            },
        },
        // Case-insensitive duplicate of the previous external server.
        ResolvedExternalMcpServer {
            name: "linear-dup".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://dup.example/mcp".into(),
                headers: Default::default(),
            },
        },
        // Collides case-insensitively with user config's `User_Tool`.
        ResolvedExternalMcpServer {
            name: "user-tool".into(),
            provider_name: "user_tool".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://user-tool.example/mcp".into(),
                headers: Default::default(),
            },
        },
        // Stdio server with blank and padded env names.
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: [
                    ("".to_owned(), "empty-ignored".to_owned()),
                    (" \t ".to_owned(), "ws-ignored".to_owned()),
                    ("  API_KEY ".to_owned(), "sk-valid-12345678".to_owned()),
                ]
                .into(),
            },
        },
        // Whitespace-only provider name rejected.
        ResolvedExternalMcpServer {
            name: "ws".into(),
            provider_name: "   ".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://ws.example/mcp".into(),
                headers: Default::default(),
            },
        },
    ];

    let mut user_map = Map::new();
    user_map.insert(
        "User_Tool".to_owned(),
        json!({ "url": "https://owned-by-user.example/mcp" }),
    );
    let (kept, skipped) = filter_external_mcp_servers(&servers, Some(Some(&user_map)));
    let kept_names: Vec<&str> = kept.iter().map(|s| s.provider_name.as_str()).collect();
    assert_eq!(kept_names, vec!["Linear_Goat", "fs_goat"]);
    assert_eq!(skipped, vec!["linear_goat", "user_tool", "   "]);

    let opts = ThreadOptions {
        cwd: "/tmp".into(),
        thread_id: Some("thr-case-1".into()),
        external_mcp: kept,
        ..Default::default()
    };
    let config = opts.start_params().config.expect("config present");
    assert_eq!(
        config.get("mcp_servers.Linear_Goat"),
        Some(&json!({
            "url": "https://mcp.linear.app/sse",
            "http_headers": {
                "Authorization": "Bearer first-token",
                "X-Custom": "value-1"
            }
        }))
    );
    assert_eq!(
        config.get("mcp_servers.fs_goat"),
        Some(&json!({
            "command": "npx",
            "args": ["-y", "@mcp/fs"],
            "env": {
                "API_KEY": "sk-valid-12345678",
                "GOAT_THREAD_ID": "thr-case-1"
            }
        }))
    );
}

#[test]
fn launch_for_propagates_safe_skill_env_and_drops_secrets() {
    let mut spec = SessionSpec::new(
        ThreadId::new("th-skills"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: "/tmp".into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "tok".into(),
        },
    );
    spec.skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
    spec.skills.set_safe_env("GOAT_BROWSER_TOOLS", "off");
    spec.skills
        .runtime_env
        .insert("AWS_SECRET_ACCESS_KEY".into(), "secret-leak".into());

    let options = CodexEngineOptions::default();
    let (launch, _) = launch_for(&options, &spec, fence::Purpose::Session).unwrap();
    let env: std::collections::BTreeMap<String, String> = launch
        .env_set
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    assert_eq!(
        env.get("GOAT_SCREEN_CODE_SKILL").map(String::as_str),
        Some("on")
    );
    assert_eq!(
        env.get("GOAT_BROWSER_TOOLS").map(String::as_str),
        Some("off")
    );
    assert!(!env.contains_key("AWS_SECRET_ACCESS_KEY"));
}

#[test]
fn extract_codex_native_code_mode_checks_supported_pointers_and_ignores_non_booleans() {
    assert_eq!(
        extract_codex_native_code_mode(&json!({
            "config": { "features": { "code_mode": true } }
        })),
        Some(true)
    );
    assert_eq!(
        extract_codex_native_code_mode(&json!({
            "config": { "features": { "code_mode": false } }
        })),
        Some(false)
    );
    assert_eq!(
        extract_codex_native_code_mode(&json!({
            "config": { "features": { "codeMode": true } }
        })),
        Some(true)
    );
    assert_eq!(
        extract_codex_native_code_mode(&json!({
            "features": { "code_mode": false }
        })),
        Some(false)
    );
    // Priority: /config/features/code_mode wins over camelCase / top-level fallback.
    assert_eq!(
        extract_codex_native_code_mode(&json!({
            "config": { "features": { "code_mode": false, "codeMode": true } },
            "features": { "code_mode": true }
        })),
        Some(false)
    );
    // Non-booleans and missing fields return None.
    assert_eq!(
        extract_codex_native_code_mode(&json!({
            "config": { "features": { "code_mode": "true" } }
        })),
        None
    );
    assert_eq!(
        extract_codex_native_code_mode(&json!({ "config": {} })),
        None
    );
}

#[tokio::test]
async fn open_thread_extracts_native_code_mode_from_config_read() {
    let server = ResolvedExternalMcpServer {
        name: "linear".into(),
        provider_name: "linear_goat".into(),
        transport: ExternalMcpTransport::Http {
            url: "https://mcp.linear.app/sse".into(),
            headers: Default::default(),
        },
    };

    for expected in [Some(true), Some(false), None] {
        let reply = match expected {
            Some(flag) => json!({ "config": { "features": { "code_mode": flag } } }),
            None => json!({ "config": {} }),
        };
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
                    .unwrap_or_default()
                    .to_string();
                let Some(id) = frame.get("id").cloned() else {
                    continue;
                };
                let res = match method.as_str() {
                    "initialize" => {
                        json!({ "id": id, "result": { "userAgent": "codex-test" } })
                    }
                    "config/read" => json!({ "id": id, "result": reply }),
                    "thread/start" => {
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
                    other => panic!("unexpected method {other}"),
                };
                writer
                    .write_all(format!("{res}\n").as_bytes())
                    .await
                    .unwrap();
            }
        });

        let spec = sample_spec(vec![server.clone()], None);
        let (_, _, detected) = open_thread(&conn, &CodexEngineOptions::default(), &spec)
            .await
            .expect("open_thread succeeds");
        assert_eq!(detected, expected);
        conn.close_input();
        server_task.await.unwrap();
    }
}

#[test]
fn collect_codex_skill_extra_roots_dedups_and_normalizes_paths() {
    let root = std::env::temp_dir().join(format!("codex-skill-roots-{}", diagnostic_id()));
    let builtin_dir = root.join("builtin-skills");
    let sc_dir = builtin_dir.join("screen-code");
    let extra_dir = root.join("user-skills");
    let standalone_dir = root.join("standalone-cua");
    let missing_dir = root.join("missing");
    std::fs::create_dir_all(&sc_dir).unwrap();
    std::fs::create_dir_all(&extra_dir).unwrap();
    std::fs::create_dir_all(&standalone_dir).unwrap();
    let sc_path = sc_dir.join("SKILL.md");
    let cua_path = standalone_dir.join("SKILL.md");
    std::fs::write(&sc_path, "# screen-code").unwrap();
    std::fs::write(&cua_path, "# cua").unwrap();

    let skills = goat2_engine_api::SessionSkills {
        skill_dirs: vec![
            PathBuf::new(),
            builtin_dir.clone(),
            missing_dir,
            builtin_dir.clone(),
            extra_dir.clone(),
        ],
        screen_code_skill_path: Some(sc_path),
        computer_use_skill_path: Some(cua_path),
        ..Default::default()
    };

    let roots = collect_codex_skill_extra_roots(&skills);
    assert_eq!(
        roots,
        vec![
            std::path::absolute(&builtin_dir)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            std::path::absolute(&extra_dir)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            std::path::absolute(&standalone_dir)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ]
    );
    assert!(roots.iter().all(|p| std::path::Path::new(p).is_absolute()));

    let _ = std::fs::remove_dir_all(&root);
}

/// Every built-in skill the host hands over is readable, wherever its folder lies.
#[test]
fn every_built_in_skill_folder_is_an_extra_root() {
    let root = tempfile::tempdir().unwrap();
    let skill = |name: &str| {
        let folder = root.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("SKILL.md");
        std::fs::write(&file, name).unwrap();
        Some(file)
    };
    let skills = goat2_engine_api::SessionSkills {
        screen_code_skill_path: skill("screen-code"),
        browser_skill_path: skill("browser"),
        computer_use_skill_path: skill("computer-use"),
        phone_use_skill_path: skill("phone-use"),
        code_mode_skill_path: skill("code-mode"),
        artifacts_skill_path: skill("artifacts"),
        ..Default::default()
    };
    let roots = collect_codex_skill_extra_roots(&skills);
    let names: Vec<_> = roots
        .iter()
        .map(|dir| {
            std::path::Path::new(dir)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        })
        .collect();
    assert_eq!(
        names,
        [
            "screen-code",
            "browser",
            "computer-use",
            "phone-use",
            "code-mode",
            "artifacts"
        ]
    );
}

async fn run_open_thread_with_skill_roots_mock(
    spec: SessionSpec,
    extra_roots_reply: Result<Value, Value>,
) -> Vec<Value> {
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
                "initialize" => json!({ "id": id, "result": { "userAgent": "codex-test" } }),
                "skills/extraRoots/set" => match &extra_roots_reply {
                    Ok(result) => json!({ "id": id, "result": result }),
                    Err(err) => json!({ "id": id, "error": err }),
                },
                "thread/start" | "thread/resume" => {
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
                other => panic!("unexpected method {other}"),
            };
            writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
        received
    });

    let (thread_id, _, _) = open_thread(&conn, &CodexEngineOptions::default(), &spec)
        .await
        .expect("open_thread succeeds");
    assert_eq!(thread_id, "codex-thr-1");
    conn.close_input();
    server_task.await.unwrap()
}

#[tokio::test]
async fn open_thread_sends_skills_extra_roots_set_before_start_and_resume() {
    let root = std::env::temp_dir().join(format!("codex-open-skills-{}", diagnostic_id()));
    let builtin_dir = root.join("builtin-skills");
    let sc_dir = builtin_dir.join("screen-code");
    let refs_dir = sc_dir.join("references");
    std::fs::create_dir_all(&refs_dir).unwrap();
    std::fs::write(sc_dir.join("SKILL.md"), "# screen-code").unwrap();
    std::fs::write(refs_dir.join("errors.md"), "# errors").unwrap();

    let expected_root = std::path::absolute(&builtin_dir)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    // 1. thread/start receives skills/extraRoots/set beforehand.
    let mut start_spec = sample_spec(Vec::new(), None);
    start_spec.skills.skill_dirs = vec![builtin_dir.clone()];
    let start_frames = run_open_thread_with_skill_roots_mock(start_spec, Ok(json!({}))).await;
    let start_methods: Vec<&str> = start_frames
        .iter()
        .filter_map(|f| f.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        start_methods,
        vec![
            "initialize",
            "initialized",
            "skills/extraRoots/set",
            "thread/start"
        ]
    );
    assert_eq!(
        start_frames[2]["params"]["extraRoots"],
        json!([expected_root])
    );

    // 2. thread/resume receives skills/extraRoots/set beforehand as well.
    let mut resume_spec = sample_spec(
        Vec::new(),
        Some(EngineRef {
            driver: EngineDriver::Codex,
            id: "codex-prev-1".into(),
        }),
    );
    resume_spec.skills.skill_dirs = vec![builtin_dir.clone()];
    let resume_frames = run_open_thread_with_skill_roots_mock(resume_spec, Ok(json!({}))).await;
    let resume_methods: Vec<&str> = resume_frames
        .iter()
        .filter_map(|f| f.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        resume_methods,
        vec![
            "initialize",
            "initialized",
            "skills/extraRoots/set",
            "thread/resume"
        ]
    );

    // 3. Older Codex returning Method not found (-32601) degrades gracefully.
    let mut compat_spec = sample_spec(Vec::new(), None);
    compat_spec.skills.skill_dirs = vec![builtin_dir.clone()];
    let compat_frames = run_open_thread_with_skill_roots_mock(
        compat_spec,
        Err(json!({ "code": -32601, "message": "Method not found" })),
    )
    .await;
    let compat_methods: Vec<&str> = compat_frames
        .iter()
        .filter_map(|f| f.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        compat_methods,
        vec![
            "initialize",
            "initialized",
            "skills/extraRoots/set",
            "thread/start"
        ]
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn additional_workspace_roots_reach_codex_start_and_resume_with_primary_first() {
    let previous = EngineRef {
        driver: EngineDriver::Codex,
        id: "previous".into(),
    };
    for resume in [None, Some(previous)] {
        let mut spec = sample_spec(Vec::new(), resume);
        spec.engine.additional_workspace_roots =
            Some(vec!["/work/shared tools".into(), "/work/docs".into()]);
        let expected = json!([spec.engine.cwd, "/work/shared tools", "/work/docs"]);
        let frames = run_open_thread_with_skill_roots_mock(spec, Ok(json!({}))).await;
        assert_eq!(
            frames.last().unwrap()["params"]["runtimeWorkspaceRoots"],
            expected
        );
    }
}

#[tokio::test]
async fn a_session_with_a_google_connector_stays_out_of_codex_memories() {
    let server = |name: &str| ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: format!("{name}_goat"),
        transport: ExternalMcpTransport::Http {
            url: format!("http://127.0.0.1:4242/mcp/gateway/{name}"),
            headers: Default::default(),
        },
    };
    for (name, sent) in [("gmail", 1), ("linear", 0)] {
        let frames = run_open_thread_with_mock(
            sample_spec(vec![server(name)], None),
            Some(Ok(json!({ "config": {} }))),
        )
        .await;
        let set: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == methods::THREAD_MEMORY_MODE_SET)
            .collect();
        assert_eq!(set.len(), sent, "{name}");
        assert!(set.iter().all(|f| f["params"]["mode"] == "disabled"));
    }
}
