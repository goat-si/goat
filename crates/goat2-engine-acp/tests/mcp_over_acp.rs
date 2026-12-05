//! MCP-over-ACP (v1 mcpOverAcpBridge.ts): an agent advertising `mcpCapabilities.acp` reaches GOAT's MCP
//! endpoint through the ACP connection. The endpoint is a fake HTTP MCP server inside the test.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode,
    TurnItemBody,
};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineInput, McpEndpoint, SessionSpec, TurnOutcome,
    TurnSettings,
};
use serde_json::{Value, json};

struct Mock(Vec<(String, String)>);

impl AcpFlavor for Mock {
    fn driver(&self) -> &str {
        "acpRegistry"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::AcpRegistry {
            agent_id: "mock".into(),
        }
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mut command = LaunchCommand::new(
            env!("CARGO_BIN_EXE_goat2-acp-mock-agent"),
            Vec::<String>::new(),
        );
        command.env = self.0.clone();
        Ok(command)
    }
}

/// What the fake endpoint saw: (method or "DELETE", authorization, mcp-session-id).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

/// Stops the fake endpoint when dropped: a wake-up connection ends its accept loop, the
/// connections it held are closed, and its thread is joined, so nothing outlives the test.
struct Stop {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn fake_mcp_endpoint() -> (String, Seen, Stop) {
    fake_mcp_endpoint_with(None, 0)
}

/// The fake endpoint; with `hold`, a tools/call is never answered and the sender is told it came.
/// `failing_deletes` DELETEs are answered 500 before the endpoint accepts one.
fn fake_mcp_endpoint_with(
    hold: Option<std::sync::mpsc::Sender<()>>,
    failing_deletes: usize,
) -> (String, Seen, Stop) {
    let mut failing_deletes = failing_deletes;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/mcp");
    let seen: Seen = Arc::default();
    let log = Arc::clone(&seen);
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                continue;
            }
            let (mut length, mut auth, mut session) = (0usize, String::new(), String::new());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim_end().to_owned();
                if line.is_empty() {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => length = value.trim().parse().unwrap(),
                    "authorization" => auth = value.trim().to_owned(),
                    "mcp-session-id" => session = value.trim().to_owned(),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            if request_line.starts_with("DELETE") {
                log.lock().unwrap().push(("DELETE".into(), auth, session));
                let status = if failing_deletes > 0 {
                    failing_deletes -= 1;
                    "500 Internal Server Error"
                } else {
                    "200 OK"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                continue;
            }
            let message: Value = serde_json::from_slice(&body).unwrap();
            let method = message["method"].as_str().unwrap_or_default().to_owned();
            log.lock().unwrap().push((method.clone(), auth, session));
            if method == "tools/call"
                && let Some(hold) = &hold
            {
                let _ = hold.send(());
                // Keep the connection open without answering, as a long-running tool would.
                held.push(stream);
                continue;
            }
            let reply = match method.as_str() {
                "initialize" => {
                    json!({"jsonrpc": "2.0", "id": message["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "goat", "version": "0"}}})
                }
                "tools/list" => {
                    json!({"jsonrpc": "2.0", "id": message["id"], "result": {"tools": [{"name": "goat_call", "inputSchema": {"type": "object"}}]}})
                }
                _ => Value::Null,
            };
            let body = if reply.is_null() {
                String::new()
            } else {
                reply.to_string()
            };
            let status = if reply.is_null() {
                "202 Accepted"
            } else {
                "200 OK"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nmcp-session-id: s-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (
        url,
        seen,
        Stop {
            addr,
            stop,
            thread: Some(thread),
        },
    )
}

#[tokio::test]
async fn agent_reaches_goat_mcp_over_acp() {
    let dir = tempfile::tempdir().unwrap();
    let (url, seen, _endpoint) = fake_mcp_endpoint();
    let factory = AcpEngineFactory::new(Arc::new(Mock(vec![
        ("GOAT_ACP_MCP_ACP".into(), "1".into()),
        ("GOAT_ACP_EMIT_MCP_OVER_ACP".into(), "1".into()),
    ])))
    // No stdio bridge: the ACP route must not need one.
    .without_mcp_bridge();
    let selection = ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "default".into(),
        options: None,
    };
    let mut handle = factory
        .start(SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: "t".into(),
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("mock"),
                model_selection: selection.clone(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: McpEndpoint {
                url,
                bearer_token: "secret".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        })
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
                input_id: InputId::new("i"),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                run_id: None,
                model_selection: selection,
                runtime_mode: RuntimeMode::FullAccess,
            },
        )
        .await;
    let mut text = String::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match handle.events.recv().await.expect("event") {
                EngineEvent::ItemCompleted { item, .. } => {
                    if let TurnItemBody::AssistantMessage { text: t, .. } = item.body {
                        text.push_str(&t);
                    }
                }
                EngineEvent::TurnFinished { outcome, .. } => break outcome,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    handle.session.shutdown().await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(text.contains("mcp tools: goat_call"), "{text}");
    let seen = seen.lock().unwrap().clone();
    let methods: Vec<&str> = seen.iter().map(|(m, _, _)| m.as_str()).collect();
    assert_eq!(methods, ["initialize", "tools/list", "DELETE"]);
    assert!(seen.iter().all(|(_, auth, _)| auth == "Bearer secret"));
    // The session id from initialize is sent on later requests.
    assert_eq!(seen[1].2, "s-1");
    assert_eq!(seen[2].2, "s-1");
}

/// v1 stopCalls (mcpOverAcpBridge.ts:158-165, adapter.ts:4459-4466): interrupting the turn fails a
/// tool call still waiting on GOAT's endpoint instead of leaving it running (review 1 finding 2).
#[tokio::test]
async fn interrupt_stops_mcp_calls_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let result = dir.path().join("call.json");
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (url, _seen, _endpoint) = fake_mcp_endpoint_with(Some(held_tx), 0);
    let factory = AcpEngineFactory::new(Arc::new(Mock(vec![
        ("GOAT_ACP_MCP_ACP".into(), "1".into()),
        ("GOAT_ACP_EMIT_MCP_OVER_ACP".into(), "1".into()),
        (
            "GOAT_ACP_MCP_CALL_RESULT_PATH".into(),
            result.to_string_lossy().into_owned(),
        ),
    ])))
    .without_mcp_bridge();
    let selection = ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "default".into(),
        options: None,
    };
    let mut handle = factory
        .start(SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: "t".into(),
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("mock"),
                model_selection: selection.clone(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: McpEndpoint {
                url,
                bearer_token: "secret".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        })
        .await
        .expect("start");
    let turn_id = match handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::new("i"),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                run_id: None,
                model_selection: selection,
                runtime_mode: RuntimeMode::FullAccess,
            },
        )
        .await
    {
        goat2_engine_api::TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("{other:?}"),
    };
    // The tool call reached the endpoint and is waiting there.
    tokio::task::spawn_blocking(move || held_rx.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    handle.session.interrupt(&turn_id).await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                handle.events.recv().await.expect("event")
            {
                break outcome;
            }
        }
    })
    .await
    .unwrap();
    handle.session.shutdown().await;
    assert_eq!(outcome, TurnOutcome::Interrupted);
    let answer = std::fs::read_to_string(&result).expect("the agent got an answer to its call");
    assert!(answer.contains("The MCP call was stopped."), "{answer}");
}

/// Run one turn of the fake agent against GOAT's endpoint at `url`; the assistant text and outcome.
async fn run_turn(url: String, env: &[(&str, &str)]) -> (String, TurnOutcome) {
    let dir = tempfile::tempdir().unwrap();
    let factory = AcpEngineFactory::new(Arc::new(Mock(
        env.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )))
    .without_mcp_bridge();
    let selection = ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "default".into(),
        options: None,
    };
    let mut handle = factory
        .start(SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: "t".into(),
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("mock"),
                model_selection: selection.clone(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: McpEndpoint {
                url,
                bearer_token: "secret".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        })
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
                input_id: InputId::new("i"),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                run_id: None,
                model_selection: selection,
                runtime_mode: RuntimeMode::FullAccess,
            },
        )
        .await;
    let mut text = String::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match handle.events.recv().await.expect("event") {
                EngineEvent::ItemCompleted { item, .. } => {
                    if let TurnItemBody::AssistantMessage { text: t, .. } = item.body {
                        text.push_str(&t);
                    }
                }
                EngineEvent::TurnFinished { outcome, .. } => break outcome,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    handle.session.shutdown().await;
    (text, outcome)
}

/// v1 disconnect (mcpOverAcpBridge.ts:168-221): a refused DELETE is an error and the connection
/// stays usable, so a retry ends it (final review finding 2).
#[tokio::test]
async fn failed_disconnect_keeps_the_connection_for_a_retry() {
    let (url, seen, _endpoint) = fake_mcp_endpoint_with(None, 1);
    let (text, outcome) = run_turn(
        url,
        &[
            ("GOAT_ACP_MCP_ACP", "1"),
            ("GOAT_ACP_EMIT_MCP_OVER_ACP", "1"),
            ("GOAT_ACP_MCP_DISCONNECT_TWICE", "1"),
        ],
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let line = text
        .lines()
        .find(|l| l.starts_with("mcp disconnect:"))
        .expect(&text)
        .to_owned();
    let parts: Vec<&str> = line
        .trim_start_matches("mcp disconnect: ")
        .split(" | ")
        .collect();
    assert!(
        parts[0].contains("rejected disconnect with HTTP 500"),
        "{line}"
    );
    assert_eq!(parts[1], "1", "the connection still lists tools: {line}");
    assert_eq!(parts[2], "{}", "{line}");
    let deletes = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _, _)| m == "DELETE")
        .count();
    assert_eq!(deletes, 2);
}
