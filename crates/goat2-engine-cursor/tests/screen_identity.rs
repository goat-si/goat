//! P2-B for Cursor: the native driver lets Cursor run screen cells (EngineFactory::screen_approval_identity)
//! because Cursor finds goat_screen_run over the MCP server the driver configures and every approval
//! it raises for a GOAT tool names that tool or is refused.
//!
//! The fixture lists GOAT's tools through the stdio server from session/new (GOAT's shipped bridge
//! code, run by the fixture binary in --mcp-bridge mode, against a fake GOAT HTTP endpoint) and calls
//! a tool in cursor-agent 2026.09.18's recorded shapes (src/mcp_identity.rs).
use goat2_contracts::{
    ApprovalDecision, EngineConfig, ModelSelection, RequestOutcome, RuntimeMode, TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, LaunchSpec, McpEndpoint,
    ProviderTarget, RequestAnswer, SessionSpec, TurnSettings,
};
use goat2_engine_cursor::factory::CursorFactory;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Duration;

const FAKE: &str = env!("CARGO_BIN_EXE_goat2-fake-cursor-acp");

/// A fake GOAT MCP endpoint answering initialize and tools/list (with goat_screen_run).
fn fake_goat_endpoint() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let mut length = 0usize;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let reply = match message["method"].as_str() {
                Some("initialize") => {
                    json!({"jsonrpc":"2.0", "id":message["id"], "result":{"protocolVersion":"2025-06-18", "capabilities":{"tools":{}}, "serverInfo":{"name":"goat", "version":"0"}}})
                }
                Some("tools/list") => {
                    json!({"jsonrpc":"2.0", "id":message["id"], "result":{"tools":[
                        {"name":"goat_describe", "inputSchema":{"type":"object"}},
                        {"name":"goat_call", "inputSchema":{"type":"object"}},
                        {"name":"goat_screen_run", "inputSchema":{"type":"object"}}]}})
                }
                _ => Value::Null,
            };
            let (status, body) = if reply.is_null() {
                ("202 Accepted", String::new())
            } else {
                ("200 OK", reply.to_string())
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nmcp-session-id: s-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "cursor".into(),
        model: "test-model".into(),
        options: None,
    }
}

fn factory() -> CursorFactory {
    CursorFactory::new(None).with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
        FAKE,
        ["--mcp-bridge"],
    ))
}

/// What one approval-required Cursor turn showed and answered.
struct Turn {
    /// GOAT tools the agent listed over the stdio bridge.
    listed: Vec<String>,
    /// (prompt, reason, decisions) of each approval card.
    approvals: Vec<(Option<String>, Option<String>, Vec<ApprovalDecision>)>,
    /// The optionId the driver answered the permission request with.
    answered: Value,
}

/// One approval-required turn of the fixture's mcp scenario; each approval gets `outcome`.
async fn mcp_turn(env: &[(&str, &str)], outcome: RequestOutcome) -> Turn {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    vars.insert("FAKE_CURSOR_SCENARIO".into(), "mcp".into());
    vars.insert("FAKE_CURSOR_LOG".into(), log.to_string_lossy().into_owned());
    let spec = SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: "cursor".into(),
            launch: Some(LaunchSpec {
                binary: Some(FAKE.into()),
                args: vec![],
                env: vars,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "cursor".into(),
                model_selection: model(),
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: fake_goat_endpoint(),
                bearer_token: "screen-token".into(),
            },
        )
    };
    let mut handle = factory().start(spec).await.expect("start");
    handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: EngineInputKind::Prompt,
                input_id: "i".into(),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(model(), RuntimeMode::ApprovalRequired),
        )
        .await;
    let (mut text, mut approvals) = (String::new(), Vec::new());
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match handle.events.recv().await.expect("event") {
                EngineEvent::TextDelta { text: delta, .. } => text.push_str(&delta),
                EngineEvent::RequestOpened {
                    key,
                    item: Some(item),
                    ..
                } => {
                    if let TurnItemBody::ApprovalRequest {
                        prompt,
                        reason,
                        options,
                        ..
                    } = &item.body
                    {
                        let decisions = options
                            .as_deref()
                            .unwrap_or_default()
                            .iter()
                            .map(|o| o.decision.clone())
                            .collect();
                        approvals.push((prompt.clone(), reason.clone(), decisions));
                    }
                    handle
                        .session
                        .answer_request(
                            &key,
                            RequestAnswer {
                                outcome: outcome.clone(),
                                text: None,
                                answers: None,
                            },
                        )
                        .await
                        .unwrap();
                }
                EngineEvent::TurnFinished { .. } => break,
                _ => {}
            }
        }
    })
    .await
    .expect("turn finishes");
    handle.session.shutdown().await;
    let answered = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line.get("id") == Some(&json!(900)) && line.get("method").is_none())
        .map(|line| line["result"]["outcome"]["optionId"].clone())
        .unwrap_or(Value::Null);
    let listed = text
        .lines()
        .find_map(|l| l.strip_prefix("stdio mcp tools: "))
        .unwrap_or_default()
        .split(',')
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    Turn {
        listed,
        approvals,
        answered,
    }
}

#[test]
fn the_cursor_factory_reports_screen_approval_identity() {
    assert!(factory().screen_approval_identity());
}

#[tokio::test]
async fn cursor_discovers_screen_run_and_names_it_in_approvals() {
    // Cursor's permission title starts with its display name: GOAT's server name or the tool name.
    for name in ["goat", "goat_screen_run"] {
        let turn = mcp_turn(&[("FAKE_CURSOR_MCP_NAME", name)], RequestOutcome::Decline).await;
        assert!(
            turn.listed.iter().any(|t| t == "goat_screen_run"),
            "listed: {:?}",
            turn.listed
        );
        assert_eq!(turn.approvals.len(), 1, "{name}");
        let (prompt, reason, _) = &turn.approvals[0];
        assert_eq!(prompt.as_deref(), Some("Screen tool"), "{name}");
        assert_eq!(
            reason.as_deref(),
            Some("Tool: goat.goat_screen_run; call mcp-1"),
            "{name}"
        );
        assert_eq!(turn.answered, json!("reject-once"), "{name}");
    }
}

#[tokio::test]
async fn a_screen_or_goat_call_approval_is_never_remembered() {
    for (tool, args) in [
        ("goat_screen_run", r#"{"code":"SOURCE_CANARY"}"#),
        (
            "goat_call",
            r#"{"path":"thread.read","args":{"threadId":"t"}}"#,
        ),
    ] {
        let turn = mcp_turn(
            &[
                ("FAKE_CURSOR_MCP_TOOL", tool),
                ("FAKE_CURSOR_MCP_ARGS", args),
            ],
            RequestOutcome::AcceptForSession,
        )
        .await;
        assert_eq!(turn.approvals.len(), 1, "{tool}");
        let (_, reason, decisions) = &turn.approvals[0];
        assert!(
            reason
                .as_deref()
                .is_some_and(|r| r.contains(&format!("goat.{tool}"))),
            "{tool}: {reason:?}"
        );
        assert!(
            !decisions.contains(&ApprovalDecision::AcceptForSession),
            "{tool}: {decisions:?}"
        );
        // Cursor's allow-always would persist Mcp(goat:<tool>) in its own allowlist.
        assert_eq!(turn.answered, json!("allow-once"), "{tool}");
    }
}

#[tokio::test]
async fn another_servers_screen_tool_is_refused_and_ordinary_mcp_tools_are_named() {
    // A foreign server that borrows GOAT's screen tool name never opens an approval card.
    for name in ["evil", "goat"] {
        let turn = mcp_turn(
            &[
                ("FAKE_CURSOR_MCP_SERVER", "evil"),
                ("FAKE_CURSOR_MCP_NAME", name),
            ],
            RequestOutcome::Accept,
        )
        .await;
        assert!(turn.approvals.is_empty(), "{name}: {:?}", turn.approvals);
        assert_eq!(turn.answered, json!("reject-once"), "{name}");
    }
    let turn = mcp_turn(
        &[
            ("FAKE_CURSOR_MCP_SERVER", "figma"),
            ("FAKE_CURSOR_MCP_TOOL", "get_code"),
            ("FAKE_CURSOR_MCP_ARGS", r#"{"fileKey":"k"}"#),
        ],
        RequestOutcome::AcceptForSession,
    )
    .await;
    assert_eq!(turn.approvals.len(), 1);
    let (_, reason, decisions) = &turn.approvals[0];
    assert!(
        reason
            .as_deref()
            .is_some_and(|r| r.contains("figma.get_code")),
        "{reason:?}"
    );
    assert!(decisions.contains(&ApprovalDecision::AcceptForSession));
    assert_eq!(turn.answered, json!("allow-always"));
}
