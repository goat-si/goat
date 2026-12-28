//! Registry agents (v1 `packages/provider-acp-registry/src/server/*Acp.ts@916b5ccc1b2`) through the
//! real [AcpEngineFactory] and the fake agent (`src/bin/acp_mock_agent.rs`, `GOAT_ACP_SCRIPT` steps
//! shaped like the traffic in v1's per-agent tests). No real agent, login or network.

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderInstanceId, ProviderOptionSelection,
    ProviderOptionSelectionValue, RuntimeMode, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
#[cfg(unix)]
use goat2_contracts::{RequestKind, RequestOutcome};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AcpTimeouts, LaunchCommand, McpBridgeCommand};
#[cfg(unix)]
use goat2_engine_api::RequestAnswer;
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, SessionSpec, TurnOutcome,
    TurnSettings,
};
use serde_json::{Value, json};
use std::sync::Arc;

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";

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

fn script(dir: &Path, steps: &[Value]) -> PathBuf {
    let path = dir.join("script.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&path, lines.join("\n")).unwrap();
    path
}

fn selection(model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("registry"),
        model: model.into(),
        options: None,
    }
}

/// The options written to a registry agent in one turn asked for in approval-required mode.
async fn option_writes(
    omp: bool,
    env: &[(&str, &str)],
    start_model: &str,
    model: &str,
    options: &[(&str, ProviderOptionSelectionValue)],
) -> Vec<(String, Value)> {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let mut cmd = command(env).env("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap());
    if omp {
        cmd.program = omp_program(dir.path());
    }
    // The id alone does not make an agent OMP: its program does.
    let flavor = RegistryAgentFlavor::new(if omp { "local" } else { "omp" }, cmd, omp);
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = factory(flavor)
        .start(spec_with(dir.path(), mode.clone(), start_model))
        .await
        .expect("start");
    let mut selected = selection(model);
    selected.options = Some(
        options
            .iter()
            .map(|(id, value)| ProviderOptionSelection {
                id: (*id).into(),
                value: value.clone(),
            })
            .collect(),
    );
    let (_, outcome) = turn_with_selection(&mut handle, mode, selected).await;
    assert_eq!(outcome, TurnOutcome::Done);
    handle.session.shutdown().await;
    logged(&read_log(&log), "session/set_config_option")
        .iter()
        .map(|r| {
            let params = &r["params"];
            (
                params["configId"].as_str().unwrap().to_owned(),
                params["value"].clone(),
            )
        })
        .collect()
}

/// v1 adapter.ts:6076-6113: a picked option is written when the session offers it and lists the
/// value. The mode option stays with the runtime mode.
#[tokio::test]
async fn picked_options_reach_only_an_agent_that_offers_them() {
    let offered = [
        ("GOAT_ACP_OMP_THINKING", "1"),
        ("GOAT_ACP_MODE_OPTION", "1"),
    ];
    let flag = ProviderOptionSelectionValue::Flag(true);
    let text = |value: &str| ProviderOptionSelectionValue::Text(value.into());
    for omp in [true, false] {
        for (env, thinking, expected) in [
            (&[][..], flag.clone(), vec![]),
            (&[][..], text("high"), vec![]),
            (&offered[..], flag.clone(), vec![]),
            (&offered[..], text("unlisted"), vec![]),
            (
                &offered[..],
                text("high"),
                vec![("thinking".to_owned(), json!("high"))],
            ),
        ] {
            let options = [
                ("thinking", thinking.clone()),
                ("permission_mode", text("code")),
            ];
            let writes = option_writes(omp, env, "mock-default", "mock-default", &options).await;
            assert_eq!(writes, expected, "omp={omp} {env:?} {thinking:?}");
        }
    }
}

/// The runtime mode is written before the model, so a picked mode must not follow it when the
/// agent offers its mode option only once the model has changed.
#[tokio::test]
async fn a_mode_option_that_appears_with_the_model_stays_with_the_runtime_mode() {
    let env = [
        ("GOAT_ACP_MODEL_VALUES", "claude,gpt"),
        ("GOAT_ACP_MODE_OPTION_MODEL", "gpt"),
        (
            "GOAT_ACP_MODES",
            r#"[{"id":"ask","name":"Ask"},{"id":"yolo","name":"Yolo"}]"#,
        ),
    ];
    let options = [(
        "permission_mode",
        ProviderOptionSelectionValue::Text("yolo".into()),
    )];
    for omp in [true, false] {
        let writes = option_writes(omp, &env, "claude", "gpt", &options).await;
        assert_eq!(writes, [("model".to_owned(), json!("gpt"))], "omp={omp}");
    }
}

/// The mock agent under the program name that makes an agent OMP.
fn omp_program(dir: &Path) -> PathBuf {
    let bin = dir.join(format!("omp{}", std::env::consts::EXE_SUFFIX));
    #[cfg(not(unix))]
    std::fs::copy(env!("CARGO_BIN_EXE_goat2-acp-mock-agent"), &bin).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_goat2-acp-mock-agent"), &bin).unwrap();
    bin
}

#[tokio::test]
async fn omp_thinking_follows_live_model_switches() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let mut cmd = command(&[
        ("GOAT_ACP_MODEL_VALUES", "claude,gpt"),
        ("GOAT_ACP_OMP_THINKING", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        ("GOAT_ACP_MODE_OPTION", "1"),
    ]);
    cmd.program = omp_program(dir.path());
    let flavor = RegistryAgentFlavor::new("local", cmd, true);
    let mut handle = factory(flavor)
        .start(spec_with(
            dir.path(),
            RuntimeMode::ApprovalRequired,
            "claude",
        ))
        .await
        .expect("start");
    for (model, thinking) in [
        ("gpt", "xhigh"),
        ("claude", "claude-only"),
        ("gpt", "claude-only"),
        ("gpt", "high"),
        ("claude", "claude-only"),
    ] {
        let mut selected = selection(model);
        selected.options = Some(vec![
            ProviderOptionSelection {
                id: "thinking".into(),
                value: ProviderOptionSelectionValue::Text(thinking.into()),
            },
            ProviderOptionSelection {
                id: "permission_mode".into(),
                value: ProviderOptionSelectionValue::Text("code".into()),
            },
        ]);
        assert_eq!(
            turn_with_selection(&mut handle, RuntimeMode::ApprovalRequired, selected)
                .await
                .1,
            TurnOutcome::Done
        );
    }
    handle.session.shutdown().await;
    let writes: Vec<(String, String)> = logged(&read_log(&log), "session/set_config_option")
        .iter()
        .map(|r| {
            (
                r["params"]["configId"].as_str().unwrap().to_owned(),
                r["params"]["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        writes,
        [
            ("model".into(), "gpt".into()),
            ("thinking".into(), "xhigh".into()),
            ("model".into(), "claude".into()),
            ("thinking".into(), "claude-only".into()),
            ("model".into(), "gpt".into()),
            ("thinking".into(), "high".into()),
            ("model".into(), "claude".into()),
            ("thinking".into(), "claude-only".into())
        ]
    );
}

fn spec_with(cwd: &Path, mode: RuntimeMode, model: &str) -> SessionSpec {
    SessionSpec::new(
        ThreadId::new("thread-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("registry"),
            model_selection: selection(model),
            runtime_mode: mode,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
    )
}

fn spec(cwd: &Path, mode: RuntimeMode) -> SessionSpec {
    spec_with(cwd, mode, "mock-default")
}

fn factory(flavor: RegistryAgentFlavor) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()))
        .with_timeouts(AcpTimeouts {
            request: Duration::from_secs(10),
            session_load: Duration::from_secs(10),
            cancel: Duration::from_secs(2),
        })
}

async fn start(flavor: RegistryAgentFlavor, dir: &Path, mode: RuntimeMode) -> EngineHandle {
    factory(flavor).start(spec(dir, mode)).await.expect("start")
}

async fn next(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
        .await
        .expect("event in time")
        .expect("event")
}

async fn until_finished(handle: &mut EngineHandle) -> (Vec<EngineEvent>, TurnOutcome) {
    let mut events = Vec::new();
    loop {
        let event = next(handle).await;
        if let EngineEvent::TurnFinished { outcome, .. } = &event {
            let outcome = outcome.clone();
            events.push(event);
            return (events, outcome);
        }
        events.push(event);
    }
}

async fn turn(handle: &mut EngineHandle, mode: RuntimeMode) -> (Vec<EngineEvent>, TurnOutcome) {
    turn_with_selection(handle, mode, selection("mock-default")).await
}

async fn turn_with_selection(
    handle: &mut EngineHandle,
    mode: RuntimeMode,
    selected: ModelSelection,
) -> (Vec<EngineEvent>, TurnOutcome) {
    handle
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
            &TurnSettings::new(selected, mode),
        )
        .await;
    until_finished(handle).await
}

fn items(events: &[EngineEvent]) -> Vec<TurnItem> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some((**item).clone()),
            _ => None,
        })
        .collect()
}

fn answer_text(events: &[EngineEvent]) -> String {
    items(events)
        .into_iter()
        .filter_map(|item| match item.body {
            TurnItemBody::AssistantMessage { text, .. } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// (subagent id, status, progress) of every SubagentUpdate.
fn subagent_updates(events: &[EngineEvent]) -> Vec<(String, TurnItemStatus, Option<String>)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                progress,
                ..
            } => Some((subagent_id.clone(), status.clone(), progress.clone())),
            _ => None,
        })
        .collect()
}

fn subagent_item(events: &[EngineEvent], id: &str) -> TurnItem {
    items(events)
        .into_iter()
        .find(|item| matches!(&item.body, TurnItemBody::Subagent { subagent_id, .. } if subagent_id == id))
        .unwrap_or_else(|| panic!("no subagent item {id}: {events:#?}"))
}

fn read_log(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn logged<'a>(log: &'a [Value], method: &str) -> Vec<&'a Value> {
    log.iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some(method))
        .collect()
}

/// The versions the agent was offered, in order, and whether its session started.
async fn offered_versions(agent_id: &str, env: &[(&str, &str)]) -> (Vec<Value>, bool) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut env = env.to_vec();
    env.push(("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()));
    let flavor = RegistryAgentFlavor::new(agent_id, command(&env), false);
    let started = factory(flavor)
        .start(spec(dir.path(), RuntimeMode::FullAccess))
        .await;
    let ok = started.is_ok();
    if let Ok(handle) = started {
        handle.session.shutdown().await;
    }
    let versions = logged(&read_log(&log), "initialize")
        .iter()
        .map(|m| m["params"]["protocolVersion"].clone())
        .collect();
    (versions, ok)
}

/// Devin reads version 2 in another shape, so it is offered 1. No other agent's offer changes.
#[tokio::test]
async fn only_devin_is_offered_protocol_version_one() {
    let refuse = ("GOAT_ACP_REFUSE_V2", "missing field `info`");
    assert_eq!(
        offered_versions("devin", &[refuse]).await,
        (vec![json!(1)], true)
    );
    for agent in ["claude-acp", "opencode", "some-agent"] {
        assert_eq!(
            offered_versions(agent, &[]).await,
            (vec![json!(2)], true),
            "{agent}"
        );
    }
}

/// An agent that cannot read a version 2 `initialize` is asked once more with version 1. Other
/// refusals keep their error, however often the start itself is tried again.
#[tokio::test]
async fn a_refused_version_two_offer_is_retried_once_with_version_one() {
    for message in [
        "Invalid params: missing field `info`",
        "missing field \"protocolVersion\"",
    ] {
        assert_eq!(
            offered_versions("some-agent", &[("GOAT_ACP_REFUSE_V2", message)]).await,
            (vec![json!(2), json!(1)], true),
            "{message}"
        );
    }
    let (versions, ok) = offered_versions(
        "some-agent",
        &[("GOAT_ACP_REFUSE_V2", "Invalid params: missing field `cwd`")],
    )
    .await;
    assert!(!ok);
    assert!(versions.iter().all(|v| *v == 2), "{versions:?}");
}

/// v1 devinAcp.ts + adapter.ts:3817-3879: Devin's child updates reach the subagent instead of
/// being dropped, the launch tool is the subagent, and a generic tool title takes Devin's name.
#[tokio::test]
async fn devin_child_session_updates_reach_the_subagent() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let steps = script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Tool", "kind": "other", "status": "in_progress",
            "_meta": {"cognition.ai/subagent_started": {"agentId": "child-1", "task": "look around", "title": "Explorer", "model": "swe-1"}}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "child says hi"},
            "_meta": {"cognition.ai/subagent_context": {"parentAgentId": "child-1"}, "cognition.ai/streamingMessageId": "m1"}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "child-tool", "title": "grep", "kind": "search", "status": "completed",
            "_meta": {"cognition.ai/subagent_context": {"parentAgentId": "child-1"}}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "spawn-1", "status": "completed",
            "_meta": {"cognition.ai/subagent_completed": {"agentId": "child-1", "summary": "done looking"}}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "read-1", "title": "Tool", "kind": "read", "status": "completed",
            "_meta": {"cognition.ai/inferenceToolName": "read_file"}}}),
        ],
    );
    let flavor = RegistryAgentFlavor::new(
        "devin",
        command(&[
            ("GOAT_ACP_SCRIPT", steps.to_str().unwrap()),
            ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        ]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let updates = subagent_updates(&events);
    assert!(
        updates.contains(&(
            "child-1".into(),
            TurnItemStatus::Running,
            Some("child says hi".into())
        )),
        "{updates:?}"
    );
    assert!(
        updates.contains(&(
            "child-1".into(),
            TurnItemStatus::Running,
            Some("grep".into())
        )),
        "{updates:?}"
    );
    let item = subagent_item(&events, "child-1");
    assert_eq!(item.status, TurnItemStatus::Completed);
    assert_eq!(item.title.as_deref(), Some("Explorer"));
    match item.body {
        TurnItemBody::Subagent {
            prompt,
            result,
            progress,
            driver,
            provider_instance_id,
            ..
        } => {
            assert_eq!(prompt, "look around");
            assert_eq!(result.as_deref(), Some("done looking"));
            assert_eq!(progress.as_deref(), Some("child says hi"));
            assert_eq!(driver, "acpRegistry");
            assert_eq!(provider_instance_id, "registry");
        }
        other => panic!("{other:?}"),
    }
    let all = items(&events);
    assert!(
        !all.iter().any(|i| i.id.as_str().ends_with(":tool:spawn-1")),
        "the launch is the subagent"
    );
    assert!(all.iter().any(|i| i.title.as_deref() == Some("read_file")));
    // The child's chunk is not the root's answer.
    assert_eq!(answer_text(&events), "hello from mock");
    let init = read_log(&log);
    let meta = &logged(&init, "initialize")[0]["params"]["clientCapabilities"]["_meta"];
    assert_eq!(meta["cognition.ai/subagentSupport"], true);
    assert_eq!(meta["cognition.ai/messageGrouping"], true);
    handle.session.shutdown().await;
}

/// v1 copilotAcp.ts: a background task agent is attributed through the raw feed, its chunks go to
/// `copilot-task:<id>`, it stays running when its tool settles, and `subagent.completed` ends it.
#[tokio::test]
async fn copilot_background_agent_is_routed_and_finished_by_the_raw_feed() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let event = |kind: &str, agent: Option<&str>, data: Value| {
        let mut params = json!({"sessionId": "$SESSION", "type": kind, "data": data});
        if let Some(agent) = agent {
            params["agentId"] = json!(agent);
        }
        json!({"notify": "github.com/copilot/sessionEvent", "params": params})
    };
    let steps = script(
        dir.path(),
        &[
            event(
                "subagent.started",
                Some("a1"),
                json!({"toolCallId": "task-1"}),
            ),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Map", "kind": "other", "status": "in_progress",
            "rawInput": {"agent_type": "explore", "prompt": "map the repo", "description": "Map", "mode": "background"}}}),
            event(
                "assistant.message_delta",
                Some("a1"),
                json!({"deltaContent": "scanning"}),
            ),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "scanning"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "task-1", "status": "completed", "rawOutput": {"content": "started"}}}),
            event(
                "subagent.completed",
                Some("a1"),
                json!({"toolCallId": "task-1"}),
            ),
        ],
    );
    let flavor = RegistryAgentFlavor::new(
        "github-copilot-cli",
        command(&[
            ("GOAT_ACP_SCRIPT", steps.to_str().unwrap()),
            ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        ]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let updates = subagent_updates(&events);
    assert!(
        updates.contains(&(
            "task-1".into(),
            TurnItemStatus::Running,
            Some("scanning".into())
        )),
        "{updates:?}"
    );
    // The settled launch tool leaves a background agent running; only the raw feed finishes it.
    let first_terminal = updates
        .iter()
        .position(|u| u.1 == TurnItemStatus::Completed)
        .unwrap();
    assert_eq!(updates[first_terminal - 1].1, TurnItemStatus::Running);
    let item = subagent_item(&events, "task-1");
    assert_eq!(item.status, TurnItemStatus::Completed);
    match item.body {
        TurnItemBody::Subagent { prompt, result, .. } => {
            assert_eq!(prompt, "map the repo");
            assert_eq!(result.as_deref(), Some("scanning"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(answer_text(&events), "hello from mock");
    let init = read_log(&log);
    let events_meta = &logged(&init, "initialize")[0]["params"]["clientCapabilities"]["_meta"]["github.com/copilot"]
        ["events"];
    assert!(
        events_meta
            .as_array()
            .unwrap()
            .contains(&json!("assistant.idle"))
    );
    handle.session.shutdown().await;
}

/// v1 adapter.ts:5440-5478: Copilot holds session/prompt while an async shell runs; its idle after
/// a turn start settles the turn.
#[tokio::test]
async fn copilot_idle_after_turn_start_completes_a_held_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let event = |kind: &str| json!({"notify": "github.com/copilot/sessionEvent", "params": {"sessionId": "$SESSION", "type": kind, "data": {}}});
    let steps = script(
        dir.path(),
        &[
            event("assistant.idle"),
            event("assistant.turn_start"),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "working"}}}),
            event("assistant.idle"),
            json!({"hang": true}),
        ],
    );
    let flavor = RegistryAgentFlavor::new(
        "github-copilot-cli",
        command(&[("GOAT_ACP_SCRIPT", steps.to_str().unwrap())]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(answer_text(&events), "working");
    handle.session.shutdown().await;
}

/// v1 copilotAcp.ts:33-49 + adapter.ts:6982-6989: a lost Copilot session fails the turn and
/// replaces the process.
#[tokio::test]
async fn copilot_lost_session_restarts_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let steps = script(
        dir.path(),
        &[
            json!({"error": {"code": -32603, "message": "session event delivery failed: session not found: s1"}}),
        ],
    );
    let flavor = RegistryAgentFlavor::new(
        "github-copilot-cli",
        command(&[("GOAT_ACP_SCRIPT", steps.to_str().unwrap())]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (_, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
    loop {
        if let EngineEvent::Exited { reason } = next(&mut handle).await {
            assert!(reason.contains("prompt error"), "{reason}");
            break;
        }
    }
}

/// Other prompt errors keep the Copilot process.
#[tokio::test]
async fn copilot_other_prompt_errors_keep_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let steps = script(
        dir.path(),
        &[json!({"error": {"code": -32603, "message": "model overloaded"}})],
    );
    let flavor = RegistryAgentFlavor::new(
        "github-copilot-cli",
        command(&[("GOAT_ACP_SCRIPT", steps.to_str().unwrap())]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (_, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert!(matches!(outcome, TurnOutcome::Failed { .. }));
    // The same process takes the next turn.
    let (_, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert!(matches!(outcome, TurnOutcome::Failed { .. }));
    handle.session.shutdown().await;
}

fn claude_script(dir: &Path) -> PathBuf {
    script(
        dir,
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "title": "Agent", "kind": "other", "status": "pending"}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "in_progress", "rawInput": {"prompt": "find bugs", "description": "Bug hunt"}}}),
            json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "$SESSION", "content": [{"type": "text", "text": "find bugs"}]}}),
            json!({"sessionId": "child-s", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "found 2 bugs"}}}),
            json!({"update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "completed"}}),
        ],
    )
}

/// v1 adapter.ts:465-468: v1 follows Claude's child sessions only on negotiated ACP v2. An agent
/// that answers v1 keeps Claude's Agent call an ordinary tool; the claude-agent-acp v2 switch is
/// still set at launch (v1 sessionEnvironmentKey.ts:13-22).
#[tokio::test]
async fn claude_acp_v1_keeps_agent_calls_as_tools() {
    let dir = tempfile::tempdir().unwrap();
    let steps = claude_script(dir.path());
    let flavor = RegistryAgentFlavor::new(
        "claude-acp",
        command(&[("GOAT_ACP_SCRIPT", steps.to_str().unwrap())]),
        false,
    );
    let launch = flavor
        .launch(&spec(dir.path(), RuntimeMode::FullAccess))
        .unwrap();
    if std::env::var_os("CLAUDE_AGENT_ACP_EXPERIMENTAL_V2").is_none() {
        assert!(
            launch
                .env
                .contains(&("CLAUDE_AGENT_ACP_EXPERIMENTAL_V2".into(), "1".into()))
        );
    }
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(subagent_updates(&events).is_empty());
    assert!(
        items(&events)
            .iter()
            .any(|i| i.id.as_str().ends_with(":tool:toolu_1"))
    );
    handle.session.shutdown().await;
}

/// v1 droidAcp.ts / ompAcp.ts / opencodeAcp.ts: each agent's own question form is asked and
/// answered in its own shape.
// Unix only: symlinks and Kimi log identity (see provenance/reg-agents.md, round 7 part 7.3).
#[cfg(unix)]
#[tokio::test]
async fn agent_question_forms_round_trip() {
    let cases = [
        (
            "factory-droid",
            json!({"type": "object", "properties": {
                "question_1": {"type": "string", "title": "Color", "description": "Pick a color", "oneOf": [
                    {"const": "option_1", "title": "Red"}, {"const": "other", "title": "Other"}]},
                "question_1_other": {"type": "string"}}, "required": ["question_1"]}),
            json!({"question_1": "green"}),
            json!({"question_1": "other", "question_1_other": "green"}),
            "Color",
        ),
        (
            "omp-local",
            json!({"properties": {
                "q1": {"type": "string", "title": "Which file?", "description": "Scope", "oneOf": [{"const": "a", "title": "A"}]},
                "q1__other": {"type": "string", "title": "Other (type your own)"}}}),
            json!({"q1": "b.rs"}),
            json!({"q1__other": "b.rs"}),
            "Scope",
        ),
        (
            "opencode",
            json!({"properties": {
                "q1": {"type": "string", "title": "Pick", "description": "Which one?", "oneOf": [{"const": "a", "title": "A"}]},
                "q1_custom": {"type": "string", "description": "Type your own answer"}}}),
            json!({"q1": "a"}),
            json!({"q1": "a"}),
            "Pick",
        ),
    ];
    for (agent, schema, answers, content, header) in cases {
        let dir = tempfile::tempdir().unwrap();
        let answer_log = dir.path().join("answer.jsonl");
        let steps = script(
            dir.path(),
            &[
                json!({"request": "elicitation/create", "log": answer_log.to_str().unwrap(),
            "params": {"sessionId": "$SESSION", "mode": "form", "message": "Question", "requestedSchema": schema}}),
            ],
        );
        let env = [("GOAT_ACP_SCRIPT", steps.to_str().unwrap())];
        let flavor = if agent == "omp-local" {
            // omp is only a local preset (v1 localPresets.ts); name the executable `omp`.
            let bin = dir.path().join("omp");
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_goat2-acp-mock-agent"), &bin).unwrap();
            let mut command = command(&env);
            command.program = bin;
            RegistryAgentFlavor::new("", command, true)
        } else {
            RegistryAgentFlavor::new(agent, command(&env), false)
        };
        let mut handle = start(flavor, dir.path(), RuntimeMode::ApprovalRequired).await;
        handle
            .session
            .start_turn(
                vec![EngineInput {
                    authored_text: None,
                    authored_range: None,
                    source_range: None,
                    native_skills: None,
                    kind: goat2_engine_api::EngineInputKind::Prompt,
                    input_id: goat2_contracts::InputId::new("in-1"),
                    text: "ask".into(),
                    attachments: vec![],
                }],
                &TurnSettings::new(selection("mock-default"), RuntimeMode::ApprovalRequired),
            )
            .await;
        let key = loop {
            if let EngineEvent::RequestOpened {
                key, kind, item, ..
            } = next(&mut handle).await
            {
                assert_eq!(kind, RequestKind::Question);
                match item.map(|i| i.body) {
                    Some(TurnItemBody::UserInputRequest { questions, .. }) => {
                        assert_eq!(questions.len(), 1, "{agent}: companion hidden");
                        assert_eq!(questions[0].header, header, "{agent}");
                    }
                    other => panic!("{agent}: {other:?}"),
                }
                break key;
            }
        };
        handle
            .session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome: RequestOutcome::Answered,
                    text: None,
                    answers: answers.as_object().cloned(),
                },
            )
            .await
            .unwrap();
        let (_, outcome) = until_finished(&mut handle).await;
        assert_eq!(outcome, TurnOutcome::Done, "{agent}");
        assert_eq!(
            read_log(&answer_log),
            vec![json!({"action": "accept", "content": content})],
            "{agent}"
        );
        handle.session.shutdown().await;
    }
}

/// v1 kimiAcp.ts: an `end_turn` for a turn Kimi's log says failed fails the turn and restarts Kimi.
// Unix only: symlinks and Kimi log identity (see provenance/reg-agents.md, round 7 part 7.3).
#[cfg(unix)]
#[tokio::test]
async fn kimi_failed_turn_in_its_log_fails_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("kimi-home");
    let main = home
        .join("sessions")
        .join("ws1")
        .join("mock-session-1")
        .join("agents")
        .join("main");
    std::fs::create_dir_all(&main).unwrap();
    let wire = main.join("wire.jsonl");
    let steps = script(
        dir.path(),
        &[json!({"appendFile": wire.to_str().unwrap(), "lines": [
            {"type": "turn.prompt", "agentId": "main", "turnId": 1},
            {"type": "turn.ended", "agentId": "main", "turnId": 1, "reason": "failed", "error": {"code": "provider.rate_limit", "message": "Kimi hit a rate limit", "retryable": true}},
        ]})],
    );
    let flavor = RegistryAgentFlavor::new(
        "kimi-code",
        command(&[
            ("GOAT_ACP_SCRIPT", steps.to_str().unwrap()),
            ("KIMI_CODE_HOME", home.to_str().unwrap()),
        ]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(
        outcome,
        TurnOutcome::Failed {
            reason: "Kimi hit a rate limit".into()
        }
    );
    assert_eq!(answer_text(&events), "hello from mock");
    loop {
        if let EngineEvent::Exited { reason } = next(&mut handle).await {
            assert!(reason.contains("prompt outcome"), "{reason}");
            break;
        }
    }
}

/// A completed Kimi turn keeps its outcome and its process.
// Unix only: symlinks and Kimi log identity (see provenance/reg-agents.md, round 7 part 7.3).
#[cfg(unix)]
#[tokio::test]
async fn kimi_completed_turn_stays_done() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("kimi-home");
    let main = home
        .join("sessions")
        .join("ws1")
        .join("mock-session-1")
        .join("agents")
        .join("main");
    std::fs::create_dir_all(&main).unwrap();
    let wire = main.join("wire.jsonl");
    let steps = script(
        dir.path(),
        &[json!({"appendFile": wire.to_str().unwrap(), "lines": [
            {"type": "turn.prompt", "agentId": "main", "turnId": 1},
            {"type": "turn.ended", "agentId": "main", "turnId": 1, "reason": "completed"},
        ]})],
    );
    let flavor = RegistryAgentFlavor::new(
        "kimi-code",
        command(&[
            ("GOAT_ACP_SCRIPT", steps.to_str().unwrap()),
            ("KIMI_CODE_HOME", home.to_str().unwrap()),
        ]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (_, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    handle.session.shutdown().await;
}

/// Generic registry agents: the configured sign-in method (v1 settings `authMethodId`), custom
/// models written without the agent's list (v1 `customModels`), and Command Code's HTTP MCP.
#[tokio::test]
async fn generic_agent_auth_method_custom_models_and_command_code_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let env = [
        ("GOAT_ACP_AUTH_METHOD_ID", "agent-login"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ];
    // A configured method the agent's list does not name is refused (final review finding 11).
    let wrong = RegistryAgentFlavor::new("some-agent", command(&env), false)
        .with_auth_method_id(Some("other".into()));
    let error = factory(wrong)
        .start(spec(dir.path(), RuntimeMode::FullAccess))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("authenticate other"), "{error}");

    std::fs::remove_file(&log).unwrap();
    let flavor = RegistryAgentFlavor::new("some-agent", command(&env), false)
        .with_auth_method_id(Some(" agent-login ".into()))
        .with_custom_models(vec!["my-custom".into()]);
    let handle = factory(flavor)
        .start(spec_with(dir.path(), RuntimeMode::FullAccess, "my-custom"))
        .await
        .expect("custom model starts");
    let requests = read_log(&log);
    assert_eq!(
        logged(&requests, "authenticate")[0]["params"]["methodId"],
        "agent-login"
    );
    assert!(
        logged(&requests, "session/set_config_option")
            .iter()
            .any(|r| r["params"]["value"] == "my-custom")
    );
    handle.session.shutdown().await;

    // Without the custom model the unlisted id is refused, as v1 validateModelSelection does.
    let plain = RegistryAgentFlavor::new("some-agent", command(&env), false);
    assert!(
        factory(plain)
            .start(spec_with(dir.path(), RuntimeMode::FullAccess, "my-custom"))
            .await
            .is_err()
    );

    let http_log = dir.path().join("http.jsonl");
    let mut command_code = command(&[
        ("GOAT_ACP_MCP_HTTP", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", http_log.to_str().unwrap()),
    ]);
    command_code.args = vec!["/opt/node_modules/command-code/dist/cli.mjs".into()];
    let flavor = RegistryAgentFlavor::new("", command_code, true);
    let handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    assert_eq!(
        logged(&read_log(&http_log), "session/new")[0]["params"]["mcpServers"][0]["type"],
        "http"
    );
    handle.session.shutdown().await;
}

/// Final review finding 11 (v1 AcpSessionRuntime.ts:1514-1527): a configured sign-in method the
/// agent's advertised list does not name is refused without calling authenticate; without a list
/// the configured method is used.
#[tokio::test]
async fn configured_auth_method_must_be_in_an_advertised_list() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let listed = [
        (
            "GOAT_ACP_AUTH_METHODS",
            r#"[{"id": "agent-login", "name": "Agent"}]"#,
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ];
    let flavor = RegistryAgentFlavor::new("some-agent", command(&listed), false)
        .with_auth_method_id(Some("other".into()));
    let error = factory(flavor)
        .start(spec(dir.path(), RuntimeMode::FullAccess))
        .await
        .map(|_| ())
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains(r#"did not advertise configured authentication method "other""#),
        "{error}"
    );
    assert!(logged(&read_log(&log), "authenticate").is_empty());

    std::fs::remove_file(&log).unwrap();
    let unlisted = [
        ("GOAT_ACP_AUTH_METHODS", "null"),
        ("GOAT_ACP_AUTH_METHOD_ID", "agent-login"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ];
    let flavor = RegistryAgentFlavor::new("some-agent", command(&unlisted), false)
        .with_auth_method_id(Some("agent-login".into()));
    let handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    assert_eq!(
        logged(&read_log(&log), "authenticate")[0]["params"]["methodId"],
        "agent-login"
    );
    handle.session.shutdown().await;
}

// ---- full access: the agent's widest reported mode (owner decision; v1 has no registry table) ----

const YOLO_MODES: &str = r#"[{"id":"default","name":"Default"},{"id":"auto-edit","name":"Auto Edit"},{"id":"yolo","name":"YOLO"},{"id":"plan","name":"Plan"}]"#;
const BYPASS_MODES: &str = r#"[{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"},{"id":"plan","name":"Plan"},{"id":"bypassPermissions","name":"Bypass Permissions"}]"#;

/// The (method, mode) of every mode write the agent received.
fn mode_writes(log: &Path) -> Vec<(String, String)> {
    read_log(log)
        .iter()
        .filter_map(|m| {
            let method = m.get("method").and_then(Value::as_str)?;
            let params = &m["params"];
            match method {
                "session/set_mode" => {
                    Some((method.to_owned(), params["modeId"].as_str()?.to_owned()))
                }
                "session/set_config_option" if params["configId"] == "permission_mode" => {
                    Some((method.to_owned(), params["value"].as_str()?.to_owned()))
                }
                _ => None,
            }
        })
        .collect()
}

async fn mode_writes_at_start(
    dir: &Path,
    env: &[(&str, &str)],
    mode: RuntimeMode,
) -> Vec<(String, String)> {
    let log = dir.join("modes.jsonl");
    let _ = std::fs::remove_file(&log);
    let mut env = env.to_vec();
    env.push(("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()));
    let handle = start(
        RegistryAgentFlavor::new("some-agent", command(&env), false),
        dir,
        mode,
    )
    .await;
    handle.session.shutdown().await;
    mode_writes(&log)
}

/// A yolo-style mode in `modes` is written with `session/set_mode`; other runtime modes stay.
#[tokio::test]
async fn full_access_runs_a_yolo_style_mode() {
    let dir = tempfile::tempdir().unwrap();
    let env = [("GOAT_ACP_MODES", YOLO_MODES)];
    assert_eq!(
        mode_writes_at_start(dir.path(), &env, RuntimeMode::FullAccess).await,
        [("session/set_mode".to_owned(), "yolo".to_owned())]
    );
    assert_eq!(
        mode_writes_at_start(dir.path(), &env, RuntimeMode::ApprovalRequired).await,
        []
    );
}

/// A bypass-style value of a `category: "mode"` select is written as that option (v1 setMode).
#[tokio::test]
async fn full_access_writes_a_bypass_style_mode_option() {
    let dir = tempfile::tempdir().unwrap();
    let env = [
        ("GOAT_ACP_MODES", BYPASS_MODES),
        ("GOAT_ACP_MODE_OPTION", "1"),
    ];
    assert_eq!(
        mode_writes_at_start(dir.path(), &env, RuntimeMode::FullAccess).await,
        [(
            "session/set_config_option".to_owned(),
            "bypassPermissions".to_owned()
        )]
    );
}

/// Without a full-access mode the closest one is used; with nothing past asking the mode stays.
#[tokio::test]
async fn full_access_without_such_a_mode_uses_the_closest() {
    let dir = tempfile::tempdir().unwrap();
    let edits = r#"[{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"}]"#;
    assert_eq!(
        mode_writes_at_start(
            dir.path(),
            &[("GOAT_ACP_MODES", edits)],
            RuntimeMode::FullAccess
        )
        .await,
        [("session/set_mode".to_owned(), "acceptEdits".to_owned())]
    );
    // The mock's default modes: Ask, Architect, Code.
    assert_eq!(
        mode_writes_at_start(dir.path(), &[], RuntimeMode::FullAccess).await,
        []
    );
}

/// A resumed session the agent reports in its full-access mode leaves it for a mode that asks.
#[tokio::test]
async fn other_runtime_modes_leave_a_reported_full_access_mode() {
    let dir = tempfile::tempdir().unwrap();
    let modes = r#"[{"id":"yolo","name":"YOLO"},{"id":"plan","name":"Plan"},{"id":"default","name":"Default"}]"#;
    assert_eq!(
        mode_writes_at_start(
            dir.path(),
            &[("GOAT_ACP_MODES", modes)],
            RuntimeMode::ApprovalRequired
        )
        .await,
        [("session/set_mode".to_owned(), "default".to_owned())]
    );
}

/// A runtime mode this build does not know (lane C 3h-1) runs the most restrictive mode that still
/// works: an agent starting in an auto mode is moved to the first mode that asks, never to plan.
#[tokio::test]
async fn an_unknown_runtime_mode_runs_the_most_restrictive_mode() {
    let dir = tempfile::tempdir().unwrap();
    let modes = r#"[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"},{"id":"default","name":"Default"},{"id":"yolo","name":"YOLO"}]"#;
    assert_eq!(
        mode_writes_at_start(
            dir.path(),
            &[("GOAT_ACP_MODES", modes)],
            RuntimeMode::Unknown("future-mode".into())
        )
        .await,
        [("session/set_mode".to_owned(), "default".to_owned())]
    );
    // A known mode that asks leaves the agent's own auto mode alone, as v1 does.
    assert_eq!(
        mode_writes_at_start(
            dir.path(),
            &[("GOAT_ACP_MODES", modes)],
            RuntimeMode::ApprovalRequired
        )
        .await,
        []
    );
}

/// The mode writes over a full-access turn followed by a turn in `second`, both Done.
async fn mode_writes_after_full_access(
    dir: &Path,
    extra: &[(&str, &str)],
    second: RuntimeMode,
) -> Vec<(String, String)> {
    let log = dir.join("modes.jsonl");
    let _ = std::fs::remove_file(&log);
    let mut env = extra.to_vec();
    env.push(("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()));
    let mut handle = start(
        RegistryAgentFlavor::new("some-agent", command(&env), false),
        dir,
        RuntimeMode::FullAccess,
    )
    .await;
    let (_, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let (_, outcome) = turn(&mut handle, second).await;
    assert_eq!(outcome, TurnOutcome::Done);
    handle.session.shutdown().await;
    mode_writes(&log)
}

/// Leaving full access takes back the closest mode GOAT wrote for it (an agent without a true
/// full-access mode): the agent goes back to the mode it was in, so a thread that asks never runs
/// where edits or actions go through without asking.
#[tokio::test]
async fn leaving_full_access_restores_the_mode_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let edits = r#"[{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"}]"#;
    let auto = r#"[{"id":"default","name":"Default"},{"id":"auto","name":"Auto"}]"#;
    for (modes, written) in [(edits, "acceptEdits"), (auto, "auto")] {
        for second in [RuntimeMode::ApprovalRequired, RuntimeMode::AutoAcceptEdits] {
            assert_eq!(
                mode_writes_after_full_access(
                    dir.path(),
                    &[("GOAT_ACP_MODES", modes)],
                    second.clone()
                )
                .await,
                [
                    ("session/set_mode".to_owned(), written.to_owned()),
                    ("session/set_mode".to_owned(), "default".to_owned()),
                ],
                "{written} then {second:?}"
            );
        }
    }
    // The same through a `category: "mode"` select option.
    let option = [("GOAT_ACP_MODES", edits), ("GOAT_ACP_MODE_OPTION", "1")];
    assert_eq!(
        mode_writes_after_full_access(dir.path(), &option, RuntimeMode::ApprovalRequired).await,
        [
            (
                "session/set_config_option".to_owned(),
                "acceptEdits".to_owned()
            ),
            ("session/set_config_option".to_owned(), "default".to_owned()),
        ]
    );
}

/// When the mode before full access is wider than the new runtime mode allows (the agent started
/// in its own auto mode), leaving full access moves to the widest mode the runtime mode allows.
#[tokio::test]
async fn leaving_full_access_moves_to_the_widest_allowed_mode() {
    let dir = tempfile::tempdir().unwrap();
    let modes = r#"[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"},{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"},{"id":"yolo","name":"YOLO"}]"#;
    let cases = [
        (RuntimeMode::ApprovalRequired, "default"),
        (RuntimeMode::AutoAcceptEdits, "acceptEdits"),
        (RuntimeMode::Auto, "auto"),
    ];
    for (second, back) in cases {
        assert_eq!(
            mode_writes_after_full_access(dir.path(), &[("GOAT_ACP_MODES", modes)], second.clone())
                .await,
            [
                ("session/set_mode".to_owned(), "yolo".to_owned()),
                ("session/set_mode".to_owned(), back.to_owned()),
            ],
            "{second:?}"
        );
    }
}
/// v1 adapter.ts:499-502 (followsAgentWorkState): on negotiated ACP v2, Claude's child sessions are
/// subagents. GOAT offers v2 (AcpSessionRuntime.ts:1427) and claude-agent-acp answers 2 when its
/// v2 switch is set (sessionEnvironmentKey.ts:13-22).
#[tokio::test]
async fn claude_acp_v2_follows_child_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let steps = claude_script(dir.path());
    let log = dir.path().join("log.jsonl");
    let flavor = RegistryAgentFlavor::new(
        "claude-acp",
        command(&[
            ("GOAT_ACP_SCRIPT", steps.to_str().unwrap()),
            ("GOAT_ACP_PROTOCOL_VERSION", "2"),
            ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        ]),
        false,
    );
    let mut handle = start(flavor, dir.path(), RuntimeMode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!subagent_updates(&events).is_empty(), "{events:?}");
    handle.session.shutdown().await;
    let init = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|m| m["method"] == "initialize")
        .unwrap();
    assert_eq!(init["params"]["protocolVersion"], 2);
}
