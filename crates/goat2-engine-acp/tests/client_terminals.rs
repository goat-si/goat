//! ACP client terminals for Devin (v1 `packages/provider-acp/src/server/clientTerminals.ts` and
//! `packages/provider-acp-registry/src/server/adapter.ts:451-459` at 916b5ccc1b2) through the real
//! [AcpEngineFactory] and the mock agent's scripted requests (`GOAT_ACP_SCRIPT`). Waits are the
//! engine's own events; nothing sleeps.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderInstanceId, RequestOutcome, RuntimeMode, ThreadId,
};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, AcpTimeouts, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, RequestAnswer, SessionSpec,
    TurnOutcome, TurnSettings,
};
use serde_json::{Value, json};

fn command(env: &[(&str, &str)]) -> LaunchCommand {
    let mut command = LaunchCommand::new(
        env!("CARGO_BIN_EXE_goat2-acp-mock-agent"),
        Vec::<String>::new(),
    );
    for (name, value) in env {
        command = command.env(*name, *value);
    }
    command
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("registry"),
        model: "mock-default".into(),
        options: None,
    }
}

fn spec(cwd: &Path, mode: RuntimeMode) -> SessionSpec {
    SessionSpec::new(
        ThreadId::new("thread-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("registry"),
            model_selection: selection(),
            runtime_mode: mode,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
    )
}

struct Agent {
    handle: EngineHandle,
    log: PathBuf,
    _dir: tempfile::TempDir,
}

/// The agent `agent_id` playing `steps` on every prompt; `env` reaches its process.
async fn start(agent_id: &str, steps: &[Value], env: &[(&str, &str)], mode: RuntimeMode) -> Agent {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&script, lines.join("\n")).unwrap();
    let log = dir.path().join("log.jsonl");
    let mut vars = vec![
        ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ];
    vars.extend_from_slice(env);
    let flavor = RegistryAgentFlavor::new(agent_id, command(&vars), false);
    let handle = AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .with_timeouts(AcpTimeouts {
            request: Duration::from_secs(10),
            session_load: Duration::from_secs(10),
            cancel: Duration::from_secs(2),
        })
        .start(spec(dir.path(), mode))
        .await
        .expect("start");
    Agent {
        handle,
        log,
        _dir: dir,
    }
}

/// One turn; every approval it opens gets `answer`. Returns the events and the agent's text.
async fn turn(
    agent: &mut Agent,
    mode: RuntimeMode,
    answer: RequestOutcome,
) -> (Vec<EngineEvent>, String) {
    agent
        .handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: goat2_contracts::InputId::new("in-1"),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(selection(), mode),
        )
        .await;
    let mut events = Vec::new();
    let mut text = String::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), agent.handle.events.recv())
            .await
            .expect("event in time")
            .expect("event");
        match &event {
            EngineEvent::RequestOpened { key, .. } => {
                agent
                    .handle
                    .session
                    .answer_request(
                        key,
                        RequestAnswer {
                            outcome: answer.clone(),
                            text: None,
                            answers: None,
                        },
                    )
                    .await
                    .unwrap();
            }
            EngineEvent::ItemCompleted { item, .. } => {
                if let goat2_contracts::TurnItemBody::AssistantMessage { text: t, .. } = &item.body
                {
                    text.push_str(t);
                }
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                assert_eq!(*outcome, TurnOutcome::Done, "{text}");
                events.push(event);
                return (events, text);
            }
            _ => {}
        }
        events.push(event);
    }
}

/// What the mock printed for each scripted request, in order: `method: answer`.
fn replies(text: &str) -> Vec<(String, Value)> {
    text.lines()
        .filter_map(|line| {
            let (method, answer) = line.split_once(": ")?;
            method.starts_with("terminal/").then(|| {
                (
                    method.to_owned(),
                    serde_json::from_str(answer).unwrap_or(Value::Null),
                )
            })
        })
        .collect()
}

fn initialize(log: &Path) -> Value {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|m| m["method"] == "initialize")
        .map(|m| m["params"].clone())
        .expect("initialize logged")
}

fn request(method: &str, params: Value) -> Value {
    json!({"request": method, "params": params})
}

fn terminal(method: &str, id: &str) -> Value {
    request(method, json!({"sessionId": "$SESSION", "terminalId": id}))
}

/// v1 clientTerminals.ts:239-433 with Devin's shell source (adapter.ts:451-459): the command runs
/// with the agent's environment minus GOAT's MCP credentials, its stdout and stderr are the
/// output, the exit code comes back, an embedded terminal shows that output, and a released
/// terminal is gone.
#[tokio::test]
async fn devin_runs_shell_commands_in_client_terminals() {
    let shell = "printf out; printf ' err' >&2; printf '[%s][%s]' \"$GOAT_ACP_MCP_AUTHORIZATION\" \"$TERM_TEST_VAR\"; printf '<%s>' \"$XDG_DATA_HOME\"; exit 3";
    let steps = [
        request(
            "terminal/create",
            json!({"sessionId": "$SESSION", "command": shell, "env": [{"name": "TERM_TEST_VAR", "value": "set"}]}),
        ),
        terminal("terminal/wait_for_exit", "goat2-term-1"),
        terminal("terminal/output", "goat2-term-1"),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "run-1", "title": "Run", "kind": "execute", "status": "completed",
            "content": [{"type": "terminal", "terminalId": "goat2-term-1"}]}}),
        terminal("terminal/release", "goat2-term-1"),
        terminal("terminal/output", "goat2-term-1"),
    ];
    let mut agent = start(
        "devin",
        &steps,
        &[
            ("GOAT_ACP_MCP_AUTHORIZATION", "Bearer secret-token"),
            ("XDG_DATA_HOME", "/accounts/devin-b/data"),
        ],
        RuntimeMode::FullAccess,
    )
    .await;
    let (events, text) = turn(&mut agent, RuntimeMode::FullAccess, RequestOutcome::Accept).await;
    let got = replies(&text);
    assert_eq!(got.len(), 5, "{text}");
    assert_eq!(got[0].1, json!({"terminalId": "goat2-term-1"}), "{text}");
    assert_eq!(got[1].1, json!({"exitCode": 3, "signal": null}), "{text}");
    let output = got[2].1["output"].as_str().unwrap_or_default();
    assert!(output.contains("out") && output.contains(" err"), "{text}");
    assert!(
        output.contains("[][set]"),
        "GOAT's MCP credential reached the command: {text}"
    );
    assert!(
        output.contains('<') && !output.contains("devin-b"),
        "the folder of the account's sign-in reached the command: {text}"
    );
    assert_eq!(got[2].1["truncated"], false);
    assert_eq!(
        got[2].1["exitStatus"],
        json!({"exitCode": 3, "signal": null})
    );
    assert_eq!(got[3].1, json!({}), "{text}");
    assert!(
        got[4].1["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("unknown terminal ID 'goat2-term-1'")),
        "{text}"
    );
    let embedded = events.iter().any(|e| {
        matches!(e, EngineEvent::ItemCompleted { item, .. } if format!("{:?}", item.body).contains("[][set]"))
    });
    assert!(
        embedded,
        "the embedded terminal shows its output: {events:?}"
    );
    assert_eq!(
        initialize(&agent.log)["clientCapabilities"]["terminal"],
        true
    );
    agent.handle.session.shutdown().await;
}

/// Part 4 P4-D (v1 ProviderSessionManager.ts:1839 checks background work before an unload, which
/// would kill background terminals): a command still running in a client terminal after its turn
/// is background work, so the host's idle reclaim keeps the session; a turn whose command exited
/// and was released leaves none.
#[tokio::test]
async fn a_command_still_running_after_its_turn_is_background_work() {
    let steps = [request(
        "terminal/create",
        json!({"sessionId": "$SESSION", "command": "sleep", "args": ["30"]}),
    )];
    let mut agent = start("devin", &steps, &[], RuntimeMode::FullAccess).await;
    assert!(!agent.handle.session.has_pending_background_work());
    let (_, text) = turn(&mut agent, RuntimeMode::FullAccess, RequestOutcome::Accept).await;
    assert_eq!(
        replies(&text)[0].1,
        json!({"terminalId": "goat2-term-1"}),
        "{text}"
    );
    assert!(
        agent.handle.session.has_pending_background_work(),
        "the running command keeps the session"
    );
    agent.handle.session.shutdown().await;

    let steps = [
        request(
            "terminal/create",
            json!({"sessionId": "$SESSION", "command": "true", "args": []}),
        ),
        terminal("terminal/wait_for_exit", "goat2-term-1"),
        terminal("terminal/release", "goat2-term-1"),
    ];
    let mut agent = start("devin", &steps, &[], RuntimeMode::FullAccess).await;
    let (_, text) = turn(&mut agent, RuntimeMode::FullAccess, RequestOutcome::Accept).await;
    assert_eq!(replies(&text).len(), 3, "{text}");
    assert!(!agent.handle.session.has_pending_background_work());
    agent.handle.session.shutdown().await;
}

/// v1 clientTerminals.ts:413-417, 343-346: kill ends a running command (TERM), whose signal is its
/// exit status; executable plus args runs without a shell.
#[tokio::test]
async fn kill_ends_a_running_command() {
    let steps = [
        request(
            "terminal/create",
            json!({"sessionId": "$SESSION", "command": "sleep", "args": ["30"]}),
        ),
        terminal("terminal/kill", "goat2-term-1"),
        terminal("terminal/wait_for_exit", "goat2-term-1"),
        terminal("terminal/output", "goat2-term-1"),
        terminal("terminal/release", "goat2-term-1"),
    ];
    let mut agent = start("devin", &steps, &[], RuntimeMode::FullAccess).await;
    let (_, text) = turn(&mut agent, RuntimeMode::FullAccess, RequestOutcome::Accept).await;
    let got = replies(&text);
    assert_eq!(got.len(), 5, "{text}");
    assert_eq!(got[0].1, json!({"terminalId": "goat2-term-1"}), "{text}");
    assert_eq!(got[1].1, json!({}), "{text}");
    assert_eq!(
        got[2].1,
        json!({"exitCode": null, "signal": "SIGTERM"}),
        "{text}"
    );
    assert_eq!(got[3].1["exitStatus"]["signal"], "SIGTERM", "{text}");
    assert_eq!(got[4].1, json!({}), "{text}");
    agent.handle.session.shutdown().await;
}

/// v1 gives client terminals to Devin only (adapter.ts:451-459): another agent is not offered
/// them and its terminal requests are not served.
#[tokio::test]
async fn other_agents_get_no_client_terminals() {
    let steps = [request(
        "terminal/create",
        json!({"sessionId": "$SESSION", "command": "printf hi"}),
    )];
    let mut agent = start("example-agent", &steps, &[], RuntimeMode::FullAccess).await;
    let (_, text) = turn(&mut agent, RuntimeMode::FullAccess, RequestOutcome::Accept).await;
    let got = replies(&text);
    assert_eq!(got.len(), 1, "{text}");
    assert_eq!(got[0].1["error"]["code"], -32601, "{text}");
    assert_eq!(
        initialize(&agent.log)["clientCapabilities"]["terminal"],
        false
    );
    agent.handle.session.shutdown().await;
}

/// v1 guardClientTerminalCreate (adapter.ts:4937-4948) with makeAcpClientPolicyGrants
/// (clientPolicy.ts:357-373): under approval-required a terminal opens only after the person
/// accepted an execute permission in this turn.
#[tokio::test]
async fn an_asking_policy_opens_terminals_after_an_accepted_execute() {
    let create = request(
        "terminal/create",
        json!({"sessionId": "$SESSION", "command": "printf granted"}),
    );
    let steps = [
        create.clone(),
        request(
            "session/request_permission",
            json!({"sessionId": "$SESSION",
                "toolCall": {"toolCallId": "cmd-1", "title": "printf granted", "kind": "execute", "status": "pending", "rawInput": {"command": "printf granted"}},
                "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
                            {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"}]}),
        ),
        create,
        terminal("terminal/wait_for_exit", "goat2-term-1"),
    ];
    let mut agent = start("devin", &steps, &[], RuntimeMode::ApprovalRequired).await;
    let (_, text) = turn(
        &mut agent,
        RuntimeMode::ApprovalRequired,
        RequestOutcome::Accept,
    )
    .await;
    let got = replies(&text);
    assert_eq!(got.len(), 3, "{text}");
    assert!(
        got[0].1["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("requires approval for terminal/create")),
        "{text}"
    );
    assert_eq!(got[1].1, json!({"terminalId": "goat2-term-1"}), "{text}");
    assert_eq!(got[2].1, json!({"exitCode": 0, "signal": null}), "{text}");
    agent.handle.session.shutdown().await;

    // Declined: still refused.
    let steps = [
        request(
            "session/request_permission",
            json!({"sessionId": "$SESSION",
                "toolCall": {"toolCallId": "cmd-1", "title": "printf granted", "kind": "execute", "status": "pending", "rawInput": {"command": "printf granted"}},
                "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
                            {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"}]}),
        ),
        request(
            "terminal/create",
            json!({"sessionId": "$SESSION", "command": "printf granted"}),
        ),
    ];
    let mut agent = start("devin", &steps, &[], RuntimeMode::ApprovalRequired).await;
    let (_, text) = turn(
        &mut agent,
        RuntimeMode::ApprovalRequired,
        RequestOutcome::Decline,
    )
    .await;
    let got = replies(&text);
    assert_eq!(got.len(), 1, "{text}");
    assert!(
        got[0].1["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("requires approval for terminal/create")),
        "{text}"
    );
    agent.handle.session.shutdown().await;
}
/// v1 adapter.ts:380-382: a terminal ends with its session, also when the agent exits on its own
/// (review P2): the agent dies while its command runs, and the command's group is ended.
#[tokio::test]
async fn an_agent_that_exits_takes_its_terminals_along() {
    let marks = tempfile::tempdir().unwrap();
    let pid_file = marks.path().join("pid");
    let never = marks.path().join("never");
    let shell = format!("echo $$ > '{}'; exec sleep 600", pid_file.display());
    let steps = [
        request(
            "terminal/create",
            json!({"sessionId": "$SESSION", "command": shell}),
        ),
        json!({"waitFor": never.to_string_lossy()}),
    ];
    let mut agent = start("devin", &steps, &[], RuntimeMode::FullAccess).await;
    agent
        .handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: goat2_contracts::InputId::new("in-1"),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    // The command proves it started (bounded), then the agent's whole group is killed.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            break pid;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the command never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let agent_group = agent
        .handle
        .session
        .process_group_id()
        .expect("agent group");
    // SAFETY: signals the mock agent's own process group, which this test started.
    assert_eq!(unsafe { libc::kill(-agent_group, libc::SIGKILL) }, 0);
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), agent.handle.events.recv())
            .await
            .expect("event in time")
            .expect("event");
        if let EngineEvent::TurnFinished { outcome, .. } = event {
            assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
            break;
        }
    }
    // The command (its own group) goes too: TERM now, KILL at the latest 5 s later.
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    // SAFETY: probes a pid this test's command reported; signal 0 sends nothing.
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the terminal's command outlived its agent"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
