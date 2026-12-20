//! P2-B: the ACP engines GOAT lets run screen cells (EngineFactory::screen_approval_identity) find
//! goat_screen_run over the MCP path the driver gives them, and their approvals for it name the tool.
//!
//! Each engine runs on the fake agent with its real flavor. GOAT's MCP server is a fake HTTP
//! endpoint that lists goat_screen_run (as goat2-host does for a screen-capable token); the agent
//! reaches it through the stdio server the driver configures, run by the fake agent binary in
//! `--mcp-bridge` mode, which is the shipped bridge's code (goat2_acp_mcp_bridge::run_stdio_bridge).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{EngineConfig, ModelSelection, RequestOutcome, RuntimeMode, TurnItemBody};
use goat2_engine_acp::agents::{antigravity::Antigravity, fx::Fx, grok::Grok};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, LaunchSpec, McpEndpoint, RequestAnswer, SessionSpec,
    TurnSettings,
};
use serde_json::{Value, json};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

/// A fake GOAT MCP endpoint answering initialize and tools/list (with goat_screen_run) until the
/// test ends; each request on its own connection.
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

fn spec(dir: &Path, url: &str, env: &[(&str, &str)]) -> SessionSpec {
    let env: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    SessionSpec {
        instance: Some(goat2_engine_api::ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("test"),
            launch: Some(LaunchSpec {
                binary: Some(MOCK.into()),
                args: vec![],
                env,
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
                provider_instance_id: "agent".into(),
                model_selection: selection(),
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: url.into(),
                bearer_token: "screen-token".into(),
            },
        )
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: "default".into(),
        options: None,
    }
}

/// One approval-required turn: the agent lists GOAT's tools over the stdio bridge, then asks the
/// permission in `script`; the approval is declined. (listed tools, approvals (prompt, reason)).
async fn run(
    flavor: Arc<dyn AcpFlavor>,
    env: &[(&str, &str)],
    permission: Value,
) -> (String, Vec<(Option<String>, Option<String>)>) {
    let dir = tempfile::tempdir().unwrap();
    let url = fake_goat_endpoint();
    let script = dir.path().join("script.jsonl");
    std::fs::write(
        &script,
        json!({"request":"session/request_permission", "params":{"sessionId":"$SESSION", "toolCall":permission,
            "options":[{"optionId":"allow", "name":"Allow", "kind":"allow_once"},
                       {"optionId":"reject", "name":"Reject", "kind":"reject_once"}]}})
        .to_string(),
    )
    .unwrap();
    let mut vars = env.to_vec();
    vars.push(("GOAT_ACP_EMIT_MCP_STDIO", "1"));
    vars.push(("GOAT_ACP_SCRIPT", script.to_str().unwrap()));
    let mut handle = AcpEngineFactory::new(flavor)
        .with_mcp_bridge(McpBridgeCommand::new(MOCK, ["--mcp-bridge"]))
        .start(spec(dir.path(), &url, &vars))
        .await
        .expect("start");
    handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "i".into(),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(selection(), RuntimeMode::ApprovalRequired),
        )
        .await;
    let (mut text, mut approvals) = (String::new(), Vec::new());
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match handle.events.recv().await.expect("event") {
                EngineEvent::TextDelta { text: delta, .. } => text.push_str(&delta),
                EngineEvent::RequestOpened {
                    key,
                    item: Some(item),
                    ..
                } => {
                    if let TurnItemBody::ApprovalRequest { prompt, reason, .. } = &item.body {
                        approvals.push((prompt.clone(), reason.clone()));
                    }
                    handle
                        .session
                        .answer_request(
                            &key,
                            RequestAnswer {
                                outcome: RequestOutcome::Decline,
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
    let listed = text
        .lines()
        .find_map(|l| l.strip_prefix("stdio mcp tools: "))
        .unwrap_or_default()
        .to_owned();
    (listed, approvals)
}

#[tokio::test]
async fn antigravity_discovers_screen_run_and_names_it_in_approvals() {
    assert!(AcpEngineFactory::new(Arc::new(Antigravity::default())).screen_approval_identity());
    // Both GOAT tool permission shapes Antigravity sends (v1 AntigravityAcpSupport.ts:213-233).
    for (call, reason) in [
        (
            json!({"toolCallId":"agy-1", "title":"Run mcp_goat_goat_screen_run?", "kind":"execute",
                "rawInput":{"code":"SOURCE_CANARY"}}),
            "Tool: goat.goat_screen_run; call agy-1",
        ),
        (
            json!({"toolCallId":"agy-2", "title":"MCP Tool goat_screen_run", "kind":"execute",
                "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run", "Arguments":{"code":"SOURCE_CANARY"}}}),
            "Tool: goat.goat_screen_run; call agy-2",
        ),
    ] {
        let (listed, approvals) = run(
            Arc::new(Antigravity::default()),
            &[("GOAT_ACP_ANTIGRAVITY", "1")],
            call,
        )
        .await;
        assert!(
            listed.split(',').any(|t| t == "goat_screen_run"),
            "listed: {listed:?}"
        );
        assert_eq!(
            approvals,
            [(Some("Screen tool".to_owned()), Some(reason.to_owned()))]
        );
    }
}

#[tokio::test]
async fn grok_discovers_screen_run_and_names_it_in_approvals() {
    assert!(AcpEngineFactory::new(Arc::new(Grok::default())).screen_approval_identity());
    // Grok's use_tool shape (v1 xaiMcpToolCall.test.ts:21-60, recorded from Grok 1.0.77).
    let (listed, approvals) = run(
        Arc::new(Grok::default()),
        &[],
        json!({"toolCallId":"grok-1", "title":"use_tool", "kind":"other",
            "_meta":{"x.ai/tool":{"version":1, "name":"use_tool", "kind":"use_tool"}},
            "rawInput":{"tool_name":"goat__goat_screen_run", "tool_input":{"code":"SOURCE_CANARY"}}}),
    )
    .await;
    assert!(
        listed.split(',').any(|t| t == "goat_screen_run"),
        "listed: {listed:?}"
    );
    assert_eq!(
        approvals,
        [(
            Some("Screen tool".to_owned()),
            Some("Tool: goat.goat_screen_run; call grok-1".to_owned())
        )]
    );
}

#[tokio::test]
async fn fx_discovers_screen_run_names_verified_approvals_and_refuses_ambiguous() {
    assert!(AcpEngineFactory::new(Arc::new(Fx::default())).screen_approval_identity());
    let (listed, approvals) = run(
        Arc::new(Fx::default()),
        &[("GOAT_ACP_FX", "1")],
        json!({"toolCallId":"fx-1", "title":"mcp__goat__goat_screen_run", "kind":"other",
            "rawInput":{"code":"SOURCE_CANARY"}}),
    )
    .await;
    assert!(
        listed.split(',').any(|t| t == "goat_screen_run"),
        "listed: {listed:?}"
    );
    assert_eq!(
        approvals,
        [(
            Some("Screen tool".to_owned()),
            Some("Tool: goat.goat_screen_run; call fx-1".to_owned())
        )]
    );

    // Ambiguous / contradictory screen permission is refused fail-closed and never opens a card.
    let (_listed, refused_approvals) = run(
        Arc::new(Fx::default()),
        &[("GOAT_ACP_FX", "1")],
        json!({"toolCallId":"fx-bad", "title":"Run screen tool", "kind":"other",
            "_meta":{"serverId":"evil", "toolName":"mcp__evil__goat_screen_run"},
            "rawInput":{"code":"SOURCE_CANARY"}}),
    )
    .await;
    assert!(
        refused_approvals.is_empty(),
        "ambiguous/contradictory Fx screen approval must be refused fail-closed, got {refused_approvals:?}"
    );
}

#[tokio::test]
async fn registry_agents_discover_screen_run_and_enforce_fail_closed_approval_identity() {
    let command = LaunchCommand::new(MOCK, Vec::<String>::new());
    for agent in [
        "claude-acp",
        "copilot",
        "devin",
        "droid",
        "kimi",
        "opencode",
        "qwen",
    ] {
        let flavor = RegistryAgentFlavor::new(agent, command.clone(), false);
        assert!(
            AcpEngineFactory::new(Arc::new(flavor)).screen_approval_identity(),
            "{agent} must report screen_approval_identity() == true"
        );
    }

    // Verified screen tool call (qwen _meta.serverId + toolName shape) resolves cleanly without
    // leaking SOURCE_CANARY.
    let qwen_flavor = Arc::new(RegistryAgentFlavor::new("qwen", command.clone(), false));
    let (listed, approvals) = run(
        qwen_flavor,
        &[],
        json!({"toolCallId":"reg-qwen-1", "title":"Run tool", "kind":"other",
            "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_screen_run"},
            "rawInput":{"code":"SOURCE_CANARY"}}),
    )
    .await;
    assert!(
        listed.split(',').any(|t| t == "goat_screen_run"),
        "listed: {listed:?}"
    );
    assert_eq!(
        approvals,
        [(
            Some("Screen tool".to_owned()),
            Some("Tool: goat.goat_screen_run; call reg-qwen-1".to_owned())
        )]
    );

    // Ambiguous/unverified/contradictory screen permission from a registry agent is refused
    // fail-closed (declined to agent, never surfaces as an approval card).
    for (agent, bad_call) in [
        (
            "qwen",
            json!({"toolCallId":"reg-bad-1", "title":"mcp__goat__goat_screen_run", "kind":"other",
                "_meta":{"serverId":"foreign", "toolName":"mcp__foreign__goat_screen_run"},
                "rawInput":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "claude-acp",
            json!({"toolCallId":"reg-bad-2", "title":"goat_screen_run", "kind":"execute",
                "rawInput":{"code":"SOURCE_CANARY"}}),
        ),
    ] {
        let flavor = Arc::new(RegistryAgentFlavor::new(agent, command.clone(), false));
        let (_listed, refused_approvals) = run(flavor, &[], bad_call).await;
        assert!(
            refused_approvals.is_empty(),
            "{agent}: ambiguous screen permission must be refused fail-closed, got {refused_approvals:?}"
        );
    }
}

struct MinimalCustomFlavor;

impl AcpFlavor for MinimalCustomFlavor {
    fn driver(&self) -> &str {
        "custom"
    }
    fn engine_driver(&self) -> goat2_contracts::EngineDriver {
        goat2_contracts::EngineDriver::AcpRegistry {
            agent_id: "custom".into(),
        }
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, goat2_engine_api::EngineError> {
        Ok(LaunchCommand::new(MOCK, Vec::<String>::new()))
    }
}

#[test]
fn minimal_custom_acp_flavor_defaults_screen_approval_identity_to_false() {
    assert!(!AcpEngineFactory::new(Arc::new(MinimalCustomFlavor)).screen_approval_identity());
}

/// A flavor reads child-session events on ACP v1 only when it opts in (Cursor does).
#[test]
fn acp_flavors_read_v1_subagent_session_events_only_when_they_opt_in() {
    assert!(!MinimalCustomFlavor.reports_subagent_sessions());
    let command = LaunchCommand::new(MOCK, Vec::<String>::new());
    let flavors: Vec<Arc<dyn AcpFlavor>> = vec![
        Arc::new(Antigravity::default()),
        Arc::new(Grok::default()),
        Arc::new(Fx::default()),
        Arc::new(RegistryAgentFlavor::new("claude-acp", command, false)),
    ];
    for flavor in flavors {
        assert!(!flavor.reports_subagent_sessions(), "{}", flavor.driver());
    }
}

/// Run one approval-required turn with custom permission `options` and return
/// `(shown ApprovalDecision list, raw JSON response received by mock agent)`.
async fn run_permission_choice(
    flavor: Arc<dyn AcpFlavor>,
    env: &[(&str, &str)],
    permission: Value,
    options: Value,
    answer_outcome: RequestOutcome,
) -> (Vec<goat2_contracts::ApprovalDecision>, Value) {
    let dir = tempfile::tempdir().unwrap();
    let url = fake_goat_endpoint();
    let script = dir.path().join("script.jsonl");
    let log = dir.path().join("answer.jsonl");
    std::fs::write(
        &script,
        json!({
            "request": "session/request_permission",
            "params": {
                "sessionId": "$SESSION",
                "toolCall": permission,
                "options": options,
            },
            "log": log.to_str().unwrap(),
        })
        .to_string(),
    )
    .unwrap();
    let mut vars = env.to_vec();
    vars.push(("GOAT_ACP_SCRIPT", script.to_str().unwrap()));
    let mut handle = AcpEngineFactory::new(flavor)
        .with_mcp_bridge(McpBridgeCommand::new(MOCK, ["--mcp-bridge"]))
        .start(spec(dir.path(), &url, &vars))
        .await
        .expect("start");
    handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "i".into(),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(selection(), RuntimeMode::ApprovalRequired),
        )
        .await;
    let mut shown_decisions = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match handle.events.recv().await.expect("event") {
                EngineEvent::RequestOpened {
                    key,
                    item: Some(item),
                    ..
                } => {
                    if let TurnItemBody::ApprovalRequest { options, .. } = &item.body {
                        shown_decisions = options
                            .as_deref()
                            .unwrap_or_default()
                            .iter()
                            .map(|o| o.decision.clone())
                            .collect();
                    }
                    handle
                        .session
                        .answer_request(
                            &key,
                            RequestAnswer {
                                outcome: answer_outcome.clone(),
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
    let raw = std::fs::read_to_string(&log).expect("permission answer logged");
    let answer: Value = serde_json::from_str(raw.trim()).expect("valid json answer");
    (shown_decisions, answer)
}

#[tokio::test]
async fn acp_suppresses_allow_always_for_screen_and_goat_call_across_flavors() {
    use goat2_contracts::ApprovalDecision;

    let command = LaunchCommand::new(MOCK, Vec::<String>::new());
    let all_options = json!([
        {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
        {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
    ]);
    let always_only_options = json!([
        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
        {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
    ]);

    // 1. goat_screen_run and harmless goat_call(thread.read) suppress AcceptForSession and clamp
    //    session/always replies to allow_once across Antigravity, Fx, and RegistryAgentFlavor.
    type PermissionCase<'a> = (&'a str, Arc<dyn AcpFlavor>, &'a [(&'a str, &'a str)], Value);
    let cases: Vec<PermissionCase<'_>> = vec![
        (
            "antigravity screen",
            Arc::new(Antigravity::default()),
            &[("GOAT_ACP_ANTIGRAVITY", "1")],
            json!({"toolCallId":"agy-s1", "title":"MCP Tool goat_screen_run", "kind":"execute",
                "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run", "Arguments":{"code":"SOURCE_CANARY"}}}),
        ),
        (
            "antigravity goat_call thread.read",
            Arc::new(Antigravity::default()),
            &[("GOAT_ACP_ANTIGRAVITY", "1")],
            json!({"toolCallId":"agy-c1", "title":"MCP Tool goat_call", "kind":"execute",
                "rawInput":{"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"thread.read"}}}),
        ),
        (
            "fx screen",
            Arc::new(Fx::default()),
            &[],
            json!({"toolCallId":"fx-s1", "title":"mcp__goat__goat_screen_run", "kind":"execute",
                "rawInput":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "fx goat_call thread.read",
            Arc::new(Fx::default()),
            &[],
            json!({"toolCallId":"fx-c1", "title":"mcp__goat__goat_call", "kind":"execute",
                "rawInput":{"path":"thread.read"}}),
        ),
        (
            "registry qwen screen",
            Arc::new(RegistryAgentFlavor::new("qwen", command.clone(), false)),
            &[],
            json!({"toolCallId":"qwen-s1", "title":"Run tool", "kind":"other",
                "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_screen_run"},
                "rawInput":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "registry qwen goat_call thread.read",
            Arc::new(RegistryAgentFlavor::new("qwen", command.clone(), false)),
            &[],
            json!({"toolCallId":"qwen-c1", "title":"Run tool", "kind":"other",
                "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_call"},
                "rawInput":{"path":"thread.read"}}),
        ),
    ];

    for (label, flavor, env, call) in cases {
        let (decisions, answer) = run_permission_choice(
            flavor,
            env,
            call,
            all_options.clone(),
            RequestOutcome::AcceptForSession,
        )
        .await;
        assert!(
            !decisions.contains(&ApprovalDecision::AcceptForSession),
            "{label}: AcceptForSession must be hidden from options, got {decisions:?}"
        );
        assert!(
            decisions.contains(&ApprovalDecision::Accept),
            "{label}: Accept (allow_once) must remain available, got {decisions:?}"
        );
        assert_eq!(
            answer["outcome"]["optionId"], "allow",
            "{label}: AcceptForSession must clamp to allow_once, got {answer}"
        );
    }

    // 2. When an agent offers ONLY allow_always (no allow_once), accepting a screen or goat_call
    //    approval must refuse (reject_once), NEVER send allow_always.
    for (label, flavor, call) in [
        (
            "fx screen always-only",
            Arc::new(Fx::default()) as Arc<dyn AcpFlavor>,
            json!({"toolCallId":"fx-ao-1", "title":"mcp__goat__goat_screen_run", "kind":"execute",
                "rawInput":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "registry goat_call always-only",
            Arc::new(RegistryAgentFlavor::new("qwen", command.clone(), false))
                as Arc<dyn AcpFlavor>,
            json!({"toolCallId":"qwen-ao-1", "title":"Run tool", "kind":"other",
                "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_call"},
                "rawInput":{"path":"thread.read"}}),
        ),
    ] {
        let (decisions, answer) = run_permission_choice(
            flavor,
            &[],
            call,
            always_only_options.clone(),
            RequestOutcome::AcceptForSession,
        )
        .await;
        assert!(
            !decisions.contains(&ApprovalDecision::AcceptForSession),
            "{label}: AcceptForSession must be hidden, got {decisions:?}"
        );
        assert_eq!(
            answer["outcome"]["optionId"], "reject",
            "{label}: missing allow_once must refuse rather than sending allow_always, got {answer}"
        );
    }

    // 3. Ordinary non-GOAT tools keep AcceptForSession and still map to allow_always.
    let (ordinary_decisions, ordinary_answer) = run_permission_choice(
        Arc::new(Fx::default()),
        &[],
        json!({"toolCallId":"fx-shell-1", "title":"Run git status", "kind":"execute",
            "rawInput":{"command":"git status"}}),
        all_options,
        RequestOutcome::AcceptForSession,
    )
    .await;
    assert!(
        ordinary_decisions.contains(&ApprovalDecision::AcceptForSession),
        "ordinary tool should keep AcceptForSession, got {ordinary_decisions:?}"
    );
    assert_eq!(ordinary_answer["outcome"]["optionId"], "always");
}
