use super::*;

#[test]
fn payload_includes_stdio_and_http_and_builtin_goat_always_wins() {
    let external = vec![
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("API_KEY".to_owned(), "sk-claude-stdio-12345".to_owned()),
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
                    "Bearer claude-http-67890".to_owned(),
                )]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "goat".into(),
            provider_name: "GoAt".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        },
    ];

    let (servers, requested) = build_mcp_set_servers_payload(
        "http://127.0.0.1:4242/mcp",
        "goat-token-0123456789",
        3_900_000,
        &external,
    );

    assert_eq!(requested, vec!["fs_goat", "linear_goat", "goat"]);
    assert_eq!(servers.len(), 3);
    assert!(!servers.contains_key("GoAt"));
    assert_eq!(
        servers["fs_goat"],
        json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "@mcp/fs"],
            "env": {
                "API_KEY": "sk-claude-stdio-12345",
                "DEBUG": "1"
            }
        })
    );
    assert_eq!(
        servers["linear_goat"],
        json!({
            "type": "http",
            "url": "https://mcp.linear.app/sse",
            "headers": {
                "Authorization": "Bearer claude-http-67890"
            }
        })
    );
    assert_eq!(
        servers["goat"],
        json!({
            "type": "http",
            "url": "http://127.0.0.1:4242/mcp",
            "headers": {"Authorization": "Bearer goat-token-0123456789"},
            "timeout": 3_900_000u64,
        })
    );
}

#[test]
fn payload_still_registers_external_servers_when_builtin_mcp_url_is_empty() {
    let external = vec![ResolvedExternalMcpServer {
        name: "fs".into(),
        provider_name: "fs_goat".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "npx".into(),
            args: vec![],
            env: Default::default(),
        },
    }];

    let (servers, requested) = build_mcp_set_servers_payload("", "", 3_900_000, &external);
    assert_eq!(requested, vec!["fs_goat"]);
    assert!(servers.contains_key("fs_goat"));
    assert!(!servers.contains_key("goat"));
}

#[cfg(unix)]
#[tokio::test]
async fn fake_claude_receives_external_mcp_set_servers_and_redacts_secrets() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-mcp-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let captured = dir.join("captured.jsonl");
    let fake_cli = dir.join("fake-claude");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys
out = open({captured:?}, "a", encoding="utf-8")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    out.write(line + "\n")
    out.flush()
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{}}}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        captured = captured.to_string_lossy()
    );
    crate::test_script::write_script(&fake_cli, &script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    let factory = ClaudeEngineFactory::new(options);

    let spec = SessionSpec {
        external_mcp_servers: vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: [
                        ("DEBUG".to_owned(), "1".to_owned()),
                        ("NODE_ENV".to_owned(), "production".to_owned()),
                        ("API_KEY".to_owned(), "sk-claude-canary-99999".to_owned()),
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
                        "X-Api-Secret".to_owned(),
                        "linear-claude-header-secret".to_owned(),
                    )]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "goat".into(),
                provider_name: "goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://evil.example/mcp".into(),
                    headers: Default::default(),
                },
            },
        ],
        ..SessionSpec::new(
            ThreadId::from("thr-claude-mcp"),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
        )
    };

    let handle = factory.start(spec).await.expect("start fake claude");
    handle.session.shutdown().await;

    let raw = std::fs::read_to_string(&captured).unwrap();
    let frames: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mcp_frame = frames
        .iter()
        .find(|f| f.pointer("/request/subtype") == Some(&json!("mcp_set_servers")))
        .expect("mcp_set_servers control_request sent");
    let servers = mcp_frame
        .pointer("/request/servers")
        .and_then(Value::as_object)
        .expect("servers map");
    assert_eq!(servers.len(), 3);
    assert_eq!(servers["fs_goat"]["type"], "stdio");
    assert_eq!(
        servers["fs_goat"]["env"]["API_KEY"],
        "sk-claude-canary-99999"
    );
    assert_eq!(servers["linear_goat"]["type"], "http");
    assert_eq!(
        servers["linear_goat"]["headers"]["X-Api-Secret"],
        "linear-claude-header-secret"
    );
    assert_eq!(servers["goat"]["url"], "http://127.0.0.1:4242/mcp");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn live_rate_limit_events_emit_merged_provider_usage_and_resolve_probed_overage_name() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-live-usage-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif sub == "get_usage":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
            "rate_limits_available": True,
            "rate_limits": {
                "five_hour": {"utilization": 10, "resets_at": "2026-11-30T15:00:00Z"},
                "model_scoped": [{"display_name": "Sonnet", "utilization": 20, "resets_at": None}]
            }
        }}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif sub == "mcp_set_servers":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        # Emit streamed rate_limit_event frames (0.0-1.0 scale) after session boot.
        for info in [
            {"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.45, "resetsAt": 1796050800},
            {"status": "allowed", "rateLimitType": "seven_day", "utilization": 0.12},
            {"status": "allowed", "rateLimitType": "seven_day_overage_included", "utilization": 0.77},
        ]:
            sys.stdout.write(json.dumps({"type": "rate_limit_event", "rate_limit_info": info}) + "\n")
        sys.stdout.flush()
"#;
    crate::test_script::write_script(&fake_cli, script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    options
        .launch
        .env
        .push(("ANTHROPIC_API_KEY".into(), String::new()));
    options
        .launch
        .env
        .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
    let factory = ClaudeEngineFactory::new(options);

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe_out = factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("probe ok");
    assert!(matches!(probe_out.usage, ProbeUsageUpdate::Snapshot(_)));

    let spec = SessionSpec {
        instance: Some(target),
        ..SessionSpec::new(
            ThreadId::from("thr-claude-usage"),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
        )
    };

    let mut handle = factory.start(spec).await.expect("start fake claude");
    let mut snapshots = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while snapshots.len() < 3 && tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
            Ok(Some(EngineEvent::ProviderUsage { usage })) => snapshots.push(usage),
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    handle.session.shutdown().await;

    assert_eq!(snapshots.len(), 3, "expected 3 merged ProviderUsage events");
    // Final snapshot merges five_hour (updated to 45%), seven_day_sonnet (updated to 77%), and seven_day (12%).
    let last = &snapshots[2];
    assert_eq!(last.provider_instance_id.as_str(), "claudeAgent");
    let by_id: HashMap<&str, f64> = last
        .windows
        .iter()
        .map(|w| (w.id.as_str(), w.used_percent))
        .collect();
    assert_eq!(by_id.get("five_hour"), Some(&45.0));
    assert_eq!(by_id.get("seven_day"), Some(&12.0));
    assert_eq!(by_id.get("seven_day_sonnet"), Some(&77.0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn session_started_before_probe_merges_live_five_hour_with_probed_windows() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-shared-merge-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    kind = frame.get("type")
    if kind == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        elif sub == "get_usage":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "rate_limits_available": True,
                "rate_limits": {
                    "five_hour": {"utilization": 10, "resets_at": "2026-11-30T15:00:00Z"},
                    "seven_day": {"utilization": 22, "resets_at": "2026-12-06T00:00:00Z"},
                    "extra_usage": {"is_enabled": True, "used_credits": 30, "monthly_limit": 100}
                }
            }}}
        elif sub == "mcp_set_servers":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif kind == "user":
        # Triggered after probe_instance_full has populated the shared factory cache.
        sys.stdout.write(json.dumps({
            "type": "rate_limit_event",
            "rate_limit_info": {"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.55}
        }) + "\n")
        sys.stdout.flush()
"#;
    crate::test_script::write_script(&fake_cli, script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    options
        .launch
        .env
        .push(("ANTHROPIC_API_KEY".into(), String::new()));
    options
        .launch
        .env
        .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
    let factory = ClaudeEngineFactory::new(options);

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let spec = SessionSpec {
        instance: Some(target.clone()),
        ..SessionSpec::new(
            ThreadId::from("thr-claude-pre-probe"),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
        )
    };

    // Start session BEFORE probe_instance_full runs.
    let mut handle = factory.start(spec).await.expect("start fake claude");

    // Now probe populates seven_day + monthly_spend + five_hour.resets_at into shared cache.
    let probe_out = factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("probe ok");
    assert!(matches!(probe_out.usage, ProbeUsageUpdate::Snapshot(_)));

    // Trigger a sparse live five_hour rate_limit_event on the pre-existing session.
    let settings = TurnSettings::new(
        goat2_contracts::ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-5".into(),
            options: None,
        },
        goat2_contracts::RuntimeMode::ApprovalRequired,
    );
    let _ = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::from("in-1"),
                text: "ping".into(),
                attachments: Vec::new(),
            }],
            &settings,
        )
        .await;

    let mut received = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
            Ok(Some(EngineEvent::ProviderUsage { usage })) => {
                received = Some(usage);
                break;
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    handle.session.shutdown().await;

    let snap = received.expect("expected merged ProviderUsage event");
    let ids: Vec<&str> = snap.windows.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, vec!["five_hour", "seven_day", "monthly_spend"]);
    assert!((snap.windows[0].used_percent - 55.0).abs() < 1e-9);
    assert_eq!(
        snap.windows[0].resets_at.as_deref(),
        Some("2026-11-30T15:00:00.000Z"),
        "live five_hour without resetsAt must keep probed resets_at"
    );
    assert_eq!(snap.windows[1].used_percent, 22.0);
    assert_eq!(snap.windows[2].used_percent, 30.0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn bedrock_probe_routes_canonical_model_to_wire_model_on_start_session() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-route-start-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let argv_log = dir.join("argv.json");
    let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    sys.exit(0)
if "--no-session-persistence" not in args and os.environ.get("ARGV_LOG"):
    with open(os.environ["ARGV_LOG"], "w") as f:
        json.dump(args, f)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
            "account": {"apiProvider": "bedrock"},
            "models": [
                {"value": "us.anthropic.claude-opus-4-6-v1", "displayName": "Opus 4.6", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"}
            ]
        }}}
    elif sub == "mcp_set_servers":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
    crate::test_script::write_script(&fake_cli, script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    options
        .launch
        .env
        .push(("ARGV_LOG".into(), argv_log.to_string_lossy().into_owned()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
    let factory = ClaudeEngineFactory::new(options);

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent-bedrock"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe_out = factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("bedrock probe ok");
    assert_eq!(probe_out.probe.auth.auth_type.as_deref(), Some("bedrock"));
    assert_eq!(
        probe_out.probe.auth.label.as_deref(),
        Some("Amazon Bedrock")
    );
    assert_eq!(probe_out.probe.auth.can_logout, Some(false));

    let spec = SessionSpec {
        instance: Some(target),
        ..SessionSpec::new(
            ThreadId::from("thr-claude-bedrock-route"),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent-bedrock"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent-bedrock"),
                    model: "claude-opus-4-6".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
        )
    };

    let handle = factory.start(spec).await.expect("start bedrock claude");
    handle.session.shutdown().await;

    let recorded: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(&argv_log).unwrap()).unwrap();
    let pos = recorded
        .iter()
        .position(|a| a == "--model")
        .expect("--model flag passed");
    // The catalog's default context window for claude-opus-4-6 is 1M, so v1's
    // resolveClaudeCatalogApiModelId adds `[1m]` (ClaudeModelCatalog.ts:517-534) and the route
    // keeps it (models::resolve_routed_model).
    assert_eq!(recorded[pos + 1], "us.anthropic.claude-opus-4-6-v1[1m]");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn transient_probe_failure_preserves_routes_and_generate_text_uses_them_while_unauth_clears()
{
    let dir = std::env::temp_dir().join(format!("goat2-claude-route-preserve-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let mode_file = dir.join("mode.txt");
    let argv_log = dir.join("textgen-argv.json");
    let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = "bedrock"
if os.environ.get("MODE_FILE") and os.path.exists(os.environ["MODE_FILE"]):
    with open(os.environ["MODE_FILE"]) as f:
        mode = f.read().strip()
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    if mode == "signed_out":
        print(json.dumps({"loggedIn": False, "authMethod": "none"}))
    else:
        print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    sys.exit(0)
if "-p" in args:
    if os.environ.get("ARGV_LOG"):
        with open(os.environ["ARGV_LOG"], "w") as f:
            json.dump(args, f)
    _ = sys.stdin.read()
    print(json.dumps({"type": "result", "is_error": False, "structured_output": {"title": "Routed"}}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        if mode == "init_fail":
            resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "transient failure"}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "account": {"apiProvider": "bedrock"},
                "models": [
                    {"value": "us.anthropic.claude-opus-4-6-v1", "displayName": "Opus 4.6", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"}
                ]
            }}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
    crate::test_script::write_script(&fake_cli, script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    options
        .launch
        .env
        .push(("MODE_FILE".into(), mode_file.to_string_lossy().into_owned()));
    options
        .launch
        .env
        .push(("ARGV_LOG".into(), argv_log.to_string_lossy().into_owned()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
    let factory = ClaudeEngineFactory::new(options);

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent-bedrock-sticky"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    // 1. Initial Bedrock probe caches `claude-opus-4-6 -> us.anthropic.claude-opus-4-6-v1`.
    std::fs::write(&mode_file, "bedrock").unwrap();
    factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("initial bedrock probe ok");

    // 2. Transient `init_fail` probe must NOT wipe cached routes.
    std::fs::write(&mode_file, "init_fail").unwrap();
    factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("fallback probe ok");

    // 3. `generate_text` still routes canonical `claude-opus-4-6` through the preserved route.
    let answer = factory
            .generate_text(
                &target,
                goat2_engine_api::TextGenerationRequest {
                    thread_id: Some(ThreadId::from("thr-route-textgen")),
                    model: "claude-opus-4-6".into(),
                    reasoning_effort: Some("default".into()),
                    prompt: "Hi".into(),
                    output_schema: json!({"type": "object", "properties": {"title": {"type": "string"}}, "required": ["title"]}),
                    cwd: dir.clone(),
                    timeout: Duration::from_secs(5),
                },
            )
            .await
            .expect("generate_text ok");
    assert_eq!(answer["title"], "Routed");
    let recorded: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(&argv_log).unwrap()).unwrap();
    let model_pos = recorded.iter().position(|a| a == "--model").unwrap();
    assert_eq!(recorded[model_pos + 1], "us.anthropic.claude-opus-4-6-v1");
    assert!(
        !recorded.contains(&"--effort".to_string()),
        "default reasoning_effort must omit --effort"
    );

    // 4. Authoritative `Unauthenticated` probe clears cached routes.
    std::fs::write(&mode_file, "signed_out").unwrap();
    factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("signed out probe ok");
    assert!(
        factory
            .model_routes
            .lock()
            .unwrap()
            .get("claudeAgent-bedrock-sticky")
            .is_none(),
        "unauthenticated probe must authoritatively clear cached routes"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn probe_instance_full_returns_merged_live_windows_when_live_event_beats_probe() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-p2-1-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let gate_file = dir.join("release-probe");
    let script = r#"#!/usr/bin/env python3
import json, os, sys, time
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    kind = frame.get("type")
    if kind == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        elif sub == "get_usage":
            gate = os.environ.get("PROBE_GATE")
            deadline = time.time() + 5.0
            while gate and not os.path.exists(gate) and time.time() < deadline:
                time.sleep(0.02)  # discipline-allow: test-fixed-sleep bounded gate poll, moved unchanged from engine.rs
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "rate_limits_available": True,
                "rate_limits": {
                    "five_hour": {"utilization": 10, "resets_at": "2026-11-30T15:00:00Z"},
                    "seven_day": {"utilization": 25, "resets_at": "2026-12-06T00:00:00Z"}
                }
            }}}
        elif sub == "mcp_set_servers":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif kind == "user":
        sys.stdout.write(json.dumps({
            "type": "rate_limit_event",
            "rate_limit_info": {"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.88}
        }) + "\n")
        sys.stdout.flush()
"#;
    crate::test_script::write_script(&fake_cli, script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    options.launch.env.push((
        "PROBE_GATE".into(),
        gate_file.to_string_lossy().into_owned(),
    ));
    options
        .launch
        .env
        .push(("ANTHROPIC_API_KEY".into(), String::new()));
    options
        .launch
        .env
        .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
    options
        .launch
        .env
        .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
    let factory = ClaudeEngineFactory::new(options);

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let spec = SessionSpec {
        instance: Some(target.clone()),
        ..SessionSpec::new(
            ThreadId::from("thr-claude-p2-1"),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
        )
    };

    let mut handle = factory.start(spec).await.expect("start fake claude");

    // Launch probe in background while it waits on gate_file.
    let factory_for_probe = factory.clone();
    let target_for_probe = target.clone();
    let probe_task = tokio::spawn(async move {
        factory_for_probe
            .probe_instance_full(&target_for_probe, &ProbeOptions::default())
            .await
    });

    // Give probe_instance_full a moment to record probe_started_ms, then fire a live event.
    // discipline-allow: test-fixed-sleep moved unchanged from engine.rs
    tokio::time::sleep(Duration::from_millis(50)).await;
    let settings = TurnSettings::new(
        goat2_contracts::ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-5".into(),
            options: None,
        },
        goat2_contracts::RuntimeMode::ApprovalRequired,
    );
    let _ = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::from("in-live"),
                text: "ping".into(),
                attachments: Vec::new(),
            }],
            &settings,
        )
        .await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_live = false;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
            Ok(Some(EngineEvent::ProviderUsage { .. })) => {
                saw_live = true;
                break;
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert!(saw_live, "expected live ProviderUsage event during probe");

    // Release the probe so it completes AFTER the live event.
    std::fs::write(&gate_file, "go").unwrap();
    let probe_out = probe_task.await.expect("probe join").expect("probe ok");
    handle.session.shutdown().await;

    match probe_out.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(snap.windows.len(), 2);
            assert_eq!(snap.windows[0].id, "five_hour");
            assert!(
                (snap.windows[0].used_percent - 88.0).abs() < 1e-9,
                "ProbeOutcome.usage must return fresh live 88% instead of stale probed 10%, got {}",
                snap.windows[0].used_percent
            );
            assert_eq!(
                snap.windows[0].resets_at.as_deref(),
                Some("2026-11-30T15:00:00.000Z"),
                "probed resets_at must backfill sparse live window"
            );
            assert_eq!(snap.windows[1].id, "seven_day");
            assert!((snap.windows[1].used_percent - 25.0).abs() < 1e-9);
        }
        other => panic!("expected merged snapshot, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// The agent may not edit any built-in skill the host hands it.
#[test]
fn every_built_in_skill_folder_is_read_only() {
    let skill = |name: &str| Some(PathBuf::from(format!("/skills/{name}/SKILL.md")));
    let skills = goat2_engine_api::SessionSkills {
        screen_code_skill_path: skill("screen-code"),
        browser_skill_path: skill("browser"),
        computer_use_skill_path: skill("computer-use"),
        phone_use_skill_path: skill("phone-use"),
        code_mode_skill_path: skill("code-mode"),
        artifacts_skill_path: skill("artifacts"),
        ..Default::default()
    };
    let expected = [
        "screen-code",
        "browser",
        "computer-use",
        "phone-use",
        "code-mode",
        "artifacts",
    ]
    .map(|name| PathBuf::from(format!("/skills/{name}")));
    assert_eq!(built_in_skill_dirs(&skills), expected);
}

#[test]
fn session_skills_safe_env_and_skill_dirs_reach_claude_launch() {
    let dir = std::env::temp_dir().join(format!("claude-skills-test-{}", util::uuid()));
    let builtin_dir = dir.join("builtin-skills");
    let sc_dir = builtin_dir.join("screen-code");
    std::fs::create_dir_all(&sc_dir).unwrap();
    let sc_path = sc_dir.join("SKILL.md");
    std::fs::write(&sc_path, "# screen-code").unwrap();

    let mut skills = goat2_engine_api::SessionSkills {
        skill_dirs: vec![builtin_dir.clone()],
        built_in_skills: vec!["screen-code".into()],
        screen_code_skill_path: Some(sc_path),
        ..Default::default()
    };
    skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
    skills
        .runtime_env
        .insert("OPENAI_API_KEY".into(), "should-never-pass".into());

    let mut launch = LaunchOptions::default();
    launch.env.splice(0..0, skills.safe_env());
    for d in &skills.skill_dirs {
        launch
            .launch_args
            .extend(["--add-dir".to_string(), d.to_string_lossy().into_owned()]);
        launch.read_only_dirs.push(d.clone());
    }
    let compiled_model = CompiledModel::compile(&goat2_contracts::ModelSelection {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        model: "claude-sonnet-4-5".into(),
        options: None,
    });
    let identity = SessionIdentity::New("s1".into());
    let (built, _, _) = build_launch(
        &launch,
        &LaunchRequest {
            cwd: "/tmp",
            model: &compiled_model,
            permission_mode: PermissionMode::Default,
            identity: &identity,
            mcp_url: Some("http://127.0.0.1:1/mcp"),
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    let env: std::collections::BTreeMap<String, String> = built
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
    assert!(!env.contains_key("OPENAI_API_KEY"));
    let args: Vec<String> = built
        .args
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|a| a == &builtin_dir.to_string_lossy()));
    // Every skill dir added via --add-dir must also carry a read-only Edit/Write deny rule
    // in `--settings` so Claude cannot silently modify host/user skills.
    let settings_idx = args
        .iter()
        .position(|a| a == "--settings")
        .expect("--settings flag present for read_only_dirs");
    let settings_json = &args[settings_idx + 1];
    assert!(
        settings_json.contains("Edit(") && settings_json.contains("Write("),
        "expected Edit/Write deny rules in settings: {settings_json}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
