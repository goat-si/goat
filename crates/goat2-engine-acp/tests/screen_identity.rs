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
        thread_id: "t".into(),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: "agent".into(),
            model_selection: selection(),
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: dir.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: url.into(),
            bearer_token: "screen-token".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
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
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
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
                input_id: "i".into(),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings {
                run_id: None,
                model_selection: selection(),
                runtime_mode: RuntimeMode::ApprovalRequired,
            },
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

#[test]
fn engines_without_recorded_identity_shapes_stay_off() {
    assert!(!AcpEngineFactory::new(Arc::new(Fx::default())).screen_approval_identity());
    let command = LaunchCommand::new(MOCK, Vec::<String>::new());
    for agent in [
        "claude-acp",
        "copilot",
        "devin",
        "droid",
        "kimi",
        "opencode",
    ] {
        let flavor = RegistryAgentFlavor::new(agent, command.clone(), false);
        assert!(
            !AcpEngineFactory::new(Arc::new(flavor)).screen_approval_identity(),
            "{agent}"
        );
    }
}
