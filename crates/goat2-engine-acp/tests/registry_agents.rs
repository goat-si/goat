//! Integration tests for registry ACP agents through [AcpEngineFactory] and the mock agent.

#[path = "support/scripted_agent.rs"]
mod sa;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, ProviderInstanceId, ProviderOptionSelection,
    ProviderOptionSelectionValue as OptVal, RuntimeMode as Mode, ThreadId, TurnItem, TurnItemBody,
    TurnItemStatus as Status,
};
#[cfg(unix)]
use goat2_contracts::{RequestKind, RequestOutcome};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AcpTimeouts, LaunchCommand, McpBridgeCommand};
#[cfg(unix)]
use goat2_engine_api::RequestAnswer;
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind, McpEndpoint,
    SessionSpec, TurnOutcome as Outcome, TurnSettings,
};
use serde_json::{Value, json};

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";
const SET_MODE: &str = "session/set_mode";
const SET_OPT: &str = "session/set_config_option";

fn command(env: &[(&str, &str)]) -> LaunchCommand {
    env.iter().fold(
        LaunchCommand::new(sa::MOCK, Vec::<String>::new()),
        |c, (k, v)| c.env(*k, *v),
    )
}

fn script(dir: &Path, steps: &[Value]) -> PathBuf {
    let path = dir.join("script.jsonl");
    let body: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&path, body.join("\n")).unwrap();
    path
}

fn omp_program(dir: &Path) -> PathBuf {
    let bin = dir.join(format!("omp{}", std::env::consts::EXE_SUFFIX));
    #[cfg(not(unix))]
    std::fs::copy(sa::MOCK, &bin).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(sa::MOCK, &bin).unwrap();
    bin
}

fn selection(model: &str, options: Option<Vec<ProviderOptionSelection>>) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("registry"),
        model: model.into(),
        options,
    }
}

fn text_opt(id: &str, value: &str) -> ProviderOptionSelection {
    ProviderOptionSelection {
        id: id.into(),
        value: OptVal::Text(value.into()),
    }
}

fn spec_with(cwd: &Path, mode: Mode, model: &str) -> SessionSpec {
    SessionSpec::new(
        ThreadId::new("thread-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("registry"),
            model_selection: selection(model, None),
            runtime_mode: mode,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
    )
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

async fn start(flavor: RegistryAgentFlavor, dir: &Path, mode: Mode) -> EngineHandle {
    factory(flavor)
        .start(spec_with(dir, mode, "mock-default"))
        .await
        .expect("start")
}

async fn start_scripted(
    agent: &str,
    dir: &Path,
    steps: &[Value],
    extra: &[(&str, &str)],
) -> EngineHandle {
    let script_path = script(dir, steps);
    let mut env = vec![("GOAT_ACP_SCRIPT", script_path.to_str().unwrap())];
    env.extend_from_slice(extra);
    start(
        RegistryAgentFlavor::new(agent, command(&env), false),
        dir,
        Mode::FullAccess,
    )
    .await
}

async fn run_scripted(
    agent: &str,
    steps: &[Value],
    extra: &[(&str, &str)],
) -> (Vec<EngineEvent>, Outcome, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut env = extra.to_vec();
    env.push(("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()));
    let mut handle = start_scripted(agent, dir.path(), steps, &env).await;
    let (events, outcome) = turn(&mut handle, Mode::FullAccess).await;
    handle.session.shutdown().await;
    (events, outcome, read_log(&log))
}

fn prompt_input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: InputId::new("in-1"),
        text: text.into(),
        attachments: vec![],
    }]
}

async fn turn(handle: &mut EngineHandle, mode: Mode) -> (Vec<EngineEvent>, Outcome) {
    turn_with(handle, mode, selection("mock-default", None)).await
}

async fn turn_with(
    handle: &mut EngineHandle,
    mode: Mode,
    sel: ModelSelection,
) -> (Vec<EngineEvent>, Outcome) {
    handle
        .session
        .start_turn(prompt_input("go"), &TurnSettings::new(sel, mode))
        .await;
    sa::rest(handle).await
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
        .filter_map(|i| match i.body {
            TurnItemBody::AssistantMessage { text, .. } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn subagent_updates(events: &[EngineEvent]) -> Vec<(String, Status, Option<String>)> {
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
        .find(
            |i| matches!(&i.body, TurnItemBody::Subagent { subagent_id, .. } if subagent_id == id),
        )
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

fn init_meta(log: &[Value]) -> &Value {
    &logged(log, "initialize")[0]["params"]["clientCapabilities"]["_meta"]
}

fn config_writes(log: &Path) -> Vec<(String, Value)> {
    logged(&read_log(log), SET_OPT)
        .iter()
        .map(|r| {
            (
                r["params"]["configId"].as_str().unwrap().to_owned(),
                r["params"]["value"].clone(),
            )
        })
        .collect()
}

async fn option_writes(
    omp: bool,
    env: &[(&str, &str)],
    start_model: &str,
    model: &str,
    options: &[(&str, OptVal)],
) -> Vec<(String, Value)> {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let mut cmd = command(env).env("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap());
    if omp {
        cmd.program = omp_program(dir.path());
    }
    // Program name (not agent id) identifies an OMP agent.
    let flavor = RegistryAgentFlavor::new(if omp { "local" } else { "omp" }, cmd, omp);
    let mut handle = factory(flavor)
        .start(spec_with(dir.path(), Mode::ApprovalRequired, start_model))
        .await
        .expect("start");
    let opts = options
        .iter()
        .map(|(id, v)| ProviderOptionSelection {
            id: (*id).into(),
            value: v.clone(),
        })
        .collect();
    let sel = selection(model, Some(opts));
    assert_eq!(
        turn_with(&mut handle, Mode::ApprovalRequired, sel).await.1,
        Outcome::Done
    );
    handle.session.shutdown().await;
    config_writes(&log)
}

#[tokio::test]
async fn picked_options_reach_only_an_agent_that_offers_them() {
    let offered = [
        ("GOAT_ACP_OMP_THINKING", "1"),
        ("GOAT_ACP_MODE_OPTION", "1"),
    ];
    let flag = OptVal::Flag(true);
    let text = |v: &str| OptVal::Text(v.into());
    for omp in [true, false] {
        for (env, thinking, expected) in [
            (&[][..], flag.clone(), vec![]),
            (&[][..], text("high"), vec![]),
            (&offered[..], flag.clone(), vec![]),
            (&offered[..], text("unlisted"), vec![]),
            (
                &offered[..],
                text("high"),
                vec![("thinking".into(), json!("high"))],
            ),
        ] {
            let opts = [
                ("thinking", thinking.clone()),
                ("permission_mode", text("code")),
            ];
            let writes = option_writes(omp, env, "mock-default", "mock-default", &opts).await;
            assert_eq!(writes, expected, "omp={omp} {env:?} {thinking:?}");
        }
    }
}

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
    let opts = [("permission_mode", OptVal::Text("yolo".into()))];
    for omp in [true, false] {
        let writes = option_writes(omp, &env, "claude", "gpt", &opts).await;
        assert_eq!(writes, [("model".into(), json!("gpt"))], "omp={omp}");
    }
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
    let mut handle = factory(RegistryAgentFlavor::new("local", cmd, true))
        .start(spec_with(dir.path(), Mode::ApprovalRequired, "claude"))
        .await
        .expect("start");
    let turns = [
        ("gpt", "xhigh"),
        ("claude", "claude-only"),
        ("gpt", "claude-only"),
        ("gpt", "high"),
        ("claude", "claude-only"),
    ];
    for (model, thinking) in turns {
        let opts = vec![
            text_opt("thinking", thinking),
            text_opt("permission_mode", "code"),
        ];
        let (_, outcome) = turn_with(
            &mut handle,
            Mode::ApprovalRequired,
            selection(model, Some(opts)),
        )
        .await;
        assert_eq!(outcome, Outcome::Done);
    }
    handle.session.shutdown().await;
    let want = [
        ("model", "gpt"),
        ("thinking", "xhigh"),
        ("model", "claude"),
        ("thinking", "claude-only"),
        ("model", "gpt"),
        ("thinking", "high"),
        ("model", "claude"),
        ("thinking", "claude-only"),
    ];
    let expected: Vec<(String, Value)> = want
        .into_iter()
        .map(|(k, v)| (k.into(), json!(v)))
        .collect();
    assert_eq!(config_writes(&log), expected);
}

async fn exited_reason(handle: &mut EngineHandle) -> String {
    sa::until(handle, |e| match e {
        EngineEvent::Exited { reason } => Some(reason.clone()),
        _ => None,
    })
    .await
}

async fn try_start(
    agent: &str,
    env: &[(&str, &str)],
    model: &str,
    auth: Option<&str>,
    custom: &[&str],
) -> (Result<(), String>, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut full = env.to_vec();
    full.push(("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()));
    let mut flavor = RegistryAgentFlavor::new(agent, command(&full), false)
        .with_auth_method_id(auth.map(str::to_owned));
    if !custom.is_empty() {
        flavor = flavor.with_custom_models(custom.iter().map(|s| (*s).to_owned()).collect());
    }
    let res = match factory(flavor)
        .start(spec_with(dir.path(), Mode::FullAccess, model))
        .await
    {
        Ok(h) => {
            h.session.shutdown().await;
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    };
    (res, read_log(&log))
}

async fn offered_versions(agent_id: &str, env: &[(&str, &str)]) -> (Vec<Value>, bool) {
    let (res, log) = try_start(agent_id, env, "mock-default", None, &[]).await;
    let versions = logged(&log, "initialize")
        .iter()
        .map(|m| m["params"]["protocolVersion"].clone())
        .collect();
    (versions, res.is_ok())
}

#[tokio::test]
async fn protocol_version_negotiation_and_v1_fallback() {
    fn r(m: &str) -> [(&'static str, &str); 1] {
        [("GOAT_ACP_REFUSE_V2", m)]
    }
    assert_eq!(
        offered_versions("devin", &r("missing field `info`")).await,
        (vec![json!(1)], true)
    );
    for agent in ["claude-acp", "opencode", "some-agent"] {
        assert_eq!(
            offered_versions(agent, &[]).await,
            (vec![json!(2)], true),
            "{agent}"
        );
    }
    for msg in [
        "Invalid params: missing field `info`",
        "missing field \"protocolVersion\"",
    ] {
        assert_eq!(
            offered_versions("some-agent", &r(msg)).await,
            (vec![json!(2), json!(1)], true),
            "{msg}"
        );
    }
    let (versions, ok) =
        offered_versions("some-agent", &r("Invalid params: missing field `cwd`")).await;
    assert!(!ok && versions.iter().all(|v| *v == 2), "{versions:?}");
}

#[tokio::test]
async fn devin_child_session_updates_reach_the_subagent() {
    let steps = [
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
    ];
    let (events, outcome, log) = run_scripted("devin", &steps, &[]).await;
    assert_eq!(outcome, Outcome::Done);
    let updates = subagent_updates(&events);
    for text in ["child says hi", "grep"] {
        assert!(
            updates.contains(&("child-1".into(), Status::Running, Some(text.into()))),
            "{updates:?}"
        );
    }
    let item = subagent_item(&events, "child-1");
    assert_eq!(item.status, Status::Completed);
    assert_eq!(item.title.as_deref(), Some("Explorer"));
    let TurnItemBody::Subagent {
        prompt,
        result,
        progress,
        driver,
        provider_instance_id,
        ..
    } = item.body
    else {
        panic!("expected subagent item");
    };
    assert_eq!(prompt, "look around");
    assert_eq!(result.as_deref(), Some("done looking"));
    assert_eq!(progress.as_deref(), Some("child says hi"));
    assert_eq!(driver, "acpRegistry");
    assert_eq!(provider_instance_id, "registry");
    let all = items(&events);
    assert!(!all.iter().any(|i| i.id.as_str().ends_with(":tool:spawn-1")));
    assert!(all.iter().any(|i| i.title.as_deref() == Some("read_file")));
    assert_eq!(answer_text(&events), "hello from mock");
    let meta = init_meta(&log);
    assert_eq!(meta["cognition.ai/subagentSupport"], true);
    assert_eq!(meta["cognition.ai/messageGrouping"], true);
}

fn copilot_event(kind: &str, agent: Option<&str>, data: Value) -> Value {
    let mut params = json!({"sessionId": "$SESSION", "type": kind, "data": data});
    if let Some(a) = agent {
        params["agentId"] = json!(a);
    }
    json!({"notify": "github.com/copilot/sessionEvent", "params": params})
}

#[tokio::test]
async fn copilot_background_agent_is_routed_and_finished_by_the_raw_feed() {
    let steps = [
        copilot_event(
            "subagent.started",
            Some("a1"),
            json!({"toolCallId": "task-1"}),
        ),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Map", "kind": "other", "status": "in_progress",
            "rawInput": {"agent_type": "explore", "prompt": "map the repo", "description": "Map", "mode": "background"}}}),
        copilot_event(
            "assistant.message_delta",
            Some("a1"),
            json!({"deltaContent": "scanning"}),
        ),
        json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "scanning"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "task-1", "status": "completed", "rawOutput": {"content": "started"}}}),
        copilot_event(
            "subagent.completed",
            Some("a1"),
            json!({"toolCallId": "task-1"}),
        ),
    ];
    let (events, outcome, log) = run_scripted("github-copilot-cli", &steps, &[]).await;
    assert_eq!(outcome, Outcome::Done);
    let updates = subagent_updates(&events);
    assert!(
        updates.contains(&("task-1".into(), Status::Running, Some("scanning".into()))),
        "{updates:?}"
    );
    // Settling the launch tool leaves a background agent running until the raw feed finishes it.
    let first_terminal = updates
        .iter()
        .position(|u| u.1 == Status::Completed)
        .unwrap();
    assert_eq!(updates[first_terminal - 1].1, Status::Running);
    let item = subagent_item(&events, "task-1");
    assert_eq!(item.status, Status::Completed);
    let TurnItemBody::Subagent { prompt, result, .. } = item.body else {
        panic!("expected subagent item");
    };
    assert_eq!(prompt, "map the repo");
    assert_eq!(result.as_deref(), Some("scanning"));
    assert_eq!(answer_text(&events), "hello from mock");
    let evs = &init_meta(&log)["github.com/copilot"]["events"];
    assert!(evs.as_array().unwrap().contains(&json!("assistant.idle")));
}

#[tokio::test]
async fn copilot_idle_after_turn_start_completes_a_held_prompt() {
    let steps = [
        copilot_event("assistant.idle", None, json!({})),
        copilot_event("assistant.turn_start", None, json!({})),
        json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "working"}}}),
        copilot_event("assistant.idle", None, json!({})),
        json!({"hang": true}),
    ];
    let (events, outcome, _) = run_scripted("github-copilot-cli", &steps, &[]).await;
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(answer_text(&events), "working");
}

#[tokio::test]
async fn copilot_lost_session_restarts_while_other_prompt_errors_keep_agent() {
    let dir = tempfile::tempdir().unwrap();
    let lost = json!({"error": {"code": -32603, "message": "session event delivery failed: session not found: s1"}});
    let mut handle = start_scripted("github-copilot-cli", dir.path(), &[lost], &[]).await;
    assert!(matches!(
        turn(&mut handle, Mode::FullAccess).await.1,
        Outcome::Failed { .. }
    ));
    let reason = exited_reason(&mut handle).await;
    assert!(reason.contains("prompt error"), "{reason}");

    let dir2 = tempfile::tempdir().unwrap();
    let overloaded = json!({"error": {"code": -32603, "message": "model overloaded"}});
    let mut handle = start_scripted("github-copilot-cli", dir2.path(), &[overloaded], &[]).await;
    for _ in 0..2 {
        assert!(matches!(
            turn(&mut handle, Mode::FullAccess).await.1,
            Outcome::Failed { .. }
        ));
    }
    handle.session.shutdown().await;
}

#[tokio::test]
async fn claude_acp_v1_keeps_agent_calls_as_tools_and_v2_follows_child_sessions() {
    let steps = [
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "title": "Agent", "kind": "other", "status": "pending"}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "in_progress", "rawInput": {"prompt": "find bugs", "description": "Bug hunt"}}}),
        json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "$SESSION", "content": [{"type": "text", "text": "find bugs"}]}}),
        json!({"sessionId": "child-s", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "found 2 bugs"}}}),
        json!({"update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "completed"}}),
    ];
    let dir = tempfile::tempdir().unwrap();
    let path = script(dir.path(), &steps);
    let flavor = RegistryAgentFlavor::new(
        "claude-acp",
        command(&[("GOAT_ACP_SCRIPT", path.to_str().unwrap())]),
        false,
    );
    let launch = flavor
        .launch(&spec_with(dir.path(), Mode::FullAccess, "mock-default"))
        .unwrap();
    if std::env::var_os("CLAUDE_AGENT_ACP_EXPERIMENTAL_V2").is_none() {
        assert!(
            launch
                .env
                .contains(&("CLAUDE_AGENT_ACP_EXPERIMENTAL_V2".into(), "1".into()))
        );
    }
    let mut handle = start(flavor, dir.path(), Mode::FullAccess).await;
    let (events, outcome) = turn(&mut handle, Mode::FullAccess).await;
    assert_eq!(outcome, Outcome::Done);
    assert!(subagent_updates(&events).is_empty());
    assert!(
        items(&events)
            .iter()
            .any(|i| i.id.as_str().ends_with(":tool:toolu_1"))
    );
    handle.session.shutdown().await;

    let (events, outcome, log) =
        run_scripted("claude-acp", &steps, &[("GOAT_ACP_PROTOCOL_VERSION", "2")]).await;
    assert_eq!(outcome, Outcome::Done);
    assert!(!subagent_updates(&events).is_empty(), "{events:?}");
    assert_eq!(
        logged(&log, "initialize")[0]["params"]["protocolVersion"],
        2
    );
}

#[cfg(unix)]
#[tokio::test]
async fn agent_question_forms_round_trip() {
    let cases = [
        (
            "factory-droid",
            json!({"type": "object", "properties": {"question_1": {"type": "string", "title": "Color", "description": "Pick a color", "oneOf": [{"const": "option_1", "title": "Red"}, {"const": "other", "title": "Other"}]}, "question_1_other": {"type": "string"}}, "required": ["question_1"]}),
            json!({"question_1": "green"}),
            json!({"question_1": "other", "question_1_other": "green"}),
            "Color",
        ),
        (
            "omp-local",
            json!({"properties": {"q1": {"type": "string", "title": "Which file?", "description": "Scope", "oneOf": [{"const": "a", "title": "A"}]}, "q1__other": {"type": "string", "title": "Other (type your own)"}}}),
            json!({"q1": "b.rs"}),
            json!({"q1__other": "b.rs"}),
            "Scope",
        ),
        (
            "opencode",
            json!({"properties": {"q1": {"type": "string", "title": "Pick", "description": "Which one?", "oneOf": [{"const": "a", "title": "A"}]}, "q1_custom": {"type": "string", "description": "Type your own answer"}}}),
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
            &[json!({
                "request": "elicitation/create", "log": answer_log.to_str().unwrap(),
                "params": {"sessionId": "$SESSION", "mode": "form", "message": "Question", "requestedSchema": schema}
            })],
        );
        let env = [("GOAT_ACP_SCRIPT", steps.to_str().unwrap())];
        let flavor = if agent == "omp-local" {
            let mut cmd = command(&env);
            cmd.program = omp_program(dir.path());
            RegistryAgentFlavor::new("", cmd, true)
        } else {
            RegistryAgentFlavor::new(agent, command(&env), false)
        };
        let mut handle = start(flavor, dir.path(), Mode::ApprovalRequired).await;
        let settings = TurnSettings::new(selection("mock-default", None), Mode::ApprovalRequired);
        handle
            .session
            .start_turn(prompt_input("ask"), &settings)
            .await;
        let key = sa::until(&mut handle, |e| match e {
            EngineEvent::RequestOpened {
                key, kind, item, ..
            } => {
                assert_eq!(*kind, RequestKind::Question);
                match item.as_ref().map(|i| &i.body) {
                    Some(TurnItemBody::UserInputRequest { questions, .. }) => {
                        assert_eq!(questions.len(), 1, "{agent}: companion hidden");
                        assert_eq!(questions[0].header, header, "{agent}");
                    }
                    other => panic!("{agent}: {other:?}"),
                }
                Some(key.clone())
            }
            _ => None,
        })
        .await;
        let answer = RequestAnswer {
            outcome: RequestOutcome::Answered,
            text: None,
            answers: answers.as_object().cloned(),
        };
        handle.session.answer_request(&key, answer).await.unwrap();
        assert_eq!(sa::rest(&mut handle).await.1, Outcome::Done, "{agent}");
        assert_eq!(
            read_log(&answer_log),
            vec![json!({"action": "accept", "content": content})],
            "{agent}"
        );
        handle.session.shutdown().await;
    }
}

#[cfg(unix)]
async fn start_kimi(dir: &Path, wire_lines: Value) -> EngineHandle {
    let home = dir.join("kimi-home");
    let main = home.join("sessions/ws1/mock-session-1/agents/main");
    std::fs::create_dir_all(&main).unwrap();
    let wire = main.join("wire.jsonl");
    start_scripted(
        "kimi-code",
        dir,
        &[json!({"appendFile": wire.to_str().unwrap(), "lines": wire_lines})],
        &[("KIMI_CODE_HOME", home.to_str().unwrap())],
    )
    .await
}

#[cfg(unix)]
#[tokio::test]
async fn kimi_wire_log_determines_turn_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let mut handle = start_kimi(dir.path(), json!([
        {"type": "turn.prompt", "agentId": "main", "turnId": 1},
        {"type": "turn.ended", "agentId": "main", "turnId": 1, "reason": "failed",
         "error": {"code": "provider.rate_limit", "message": "Kimi hit a rate limit", "retryable": true}}
    ])).await;
    let (events, outcome) = turn(&mut handle, Mode::FullAccess).await;
    assert_eq!(
        outcome,
        Outcome::Failed {
            reason: "Kimi hit a rate limit".into()
        }
    );
    assert_eq!(answer_text(&events), "hello from mock");
    let reason = exited_reason(&mut handle).await;
    assert!(reason.contains("prompt outcome"), "{reason}");

    let dir2 = tempfile::tempdir().unwrap();
    let mut handle = start_kimi(
        dir2.path(),
        json!([
            {"type": "turn.prompt", "agentId": "main", "turnId": 1},
            {"type": "turn.ended", "agentId": "main", "turnId": 1, "reason": "completed"}
        ]),
    )
    .await;
    assert_eq!(turn(&mut handle, Mode::FullAccess).await.1, Outcome::Done);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn generic_agent_auth_method_custom_models_and_command_code_mcp() {
    let (s, env) = ("some-agent", [("GOAT_ACP_AUTH_METHOD_ID", "agent-login")]);
    let (res, _) = try_start(s, &env, "mock-default", Some("other"), &[]).await;
    assert!(res.unwrap_err().contains("authenticate other"));

    let (res, reqs) = try_start(s, &env, "my-custom", Some(" agent-login "), &["my-custom"]).await;
    res.expect("custom model starts");
    assert_eq!(
        logged(&reqs, "authenticate")[0]["params"]["methodId"],
        "agent-login"
    );
    assert!(
        logged(&reqs, SET_OPT)
            .iter()
            .any(|r| r["params"]["value"] == "my-custom")
    );
    assert!(try_start(s, &env, "my-custom", None, &[]).await.0.is_err());

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("http.jsonl");
    let mut cc = command(&[
        ("GOAT_ACP_MCP_HTTP", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ]);
    cc.args = vec!["/opt/node_modules/command-code/dist/cli.mjs".into()];
    let handle = start(
        RegistryAgentFlavor::new("", cc, true),
        dir.path(),
        Mode::FullAccess,
    )
    .await;
    assert_eq!(
        logged(&read_log(&log), "session/new")[0]["params"]["mcpServers"][0]["type"],
        "http"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn configured_auth_method_must_be_in_an_advertised_list() {
    let s = "some-agent";
    let listed = [
        (
            "GOAT_ACP_AUTH_METHODS",
            r#"[{"id": "agent-login", "name": "Agent"}]"#,
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
    ];
    let (res, reqs) = try_start(s, &listed, "mock-default", Some("other"), &[]).await;
    assert!(
        res.unwrap_err()
            .contains(r#"did not advertise configured authentication method "other""#)
    );
    assert!(logged(&reqs, "authenticate").is_empty());

    let unlisted = [
        ("GOAT_ACP_AUTH_METHODS", "null"),
        ("GOAT_ACP_AUTH_METHOD_ID", "agent-login"),
    ];
    let (res, reqs) = try_start(s, &unlisted, "mock-default", Some("agent-login"), &[]).await;
    res.expect("unlisted auth starts");
    assert_eq!(
        logged(&reqs, "authenticate")[0]["params"]["methodId"],
        "agent-login"
    );
}

const YOLO: &str = r#"[{"id":"default","name":"Default"},{"id":"auto-edit","name":"Auto Edit"},{"id":"yolo","name":"YOLO"},{"id":"plan","name":"Plan"}]"#;
const BYPASS: &str = r#"[{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"},{"id":"plan","name":"Plan"},{"id":"bypassPermissions","name":"Bypass Permissions"}]"#;
const EDITS: &str =
    r#"[{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"}]"#;

const fn m(v: &str) -> (&str, &str) {
    (SET_MODE, v)
}
const fn o(v: &str) -> (&str, &str) {
    (SET_OPT, v)
}

fn mode_writes(log: &Path) -> Vec<(String, String)> {
    read_log(log)
        .iter()
        .filter_map(|msg| {
            let method = msg.get("method").and_then(Value::as_str)?;
            let p = &msg["params"];
            match method {
                SET_MODE => Some((method.into(), p["modeId"].as_str()?.into())),
                SET_OPT if p["configId"] == "permission_mode" => {
                    Some((method.into(), p["value"].as_str()?.into()))
                }
                _ => None,
            }
        })
        .collect()
}

fn modes_env<'a>(modes: Option<&'a str>, opt: bool, log: &'a str) -> Vec<(&'static str, &'a str)> {
    let mut env = vec![("GOAT_ACP_REQUEST_LOG_PATH", log)];
    if let Some(m) = modes {
        env.push(("GOAT_ACP_MODES", m));
    }
    if opt {
        env.push(("GOAT_ACP_MODE_OPTION", "1"));
    }
    env
}

fn want_writes(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect()
}

#[tokio::test]
async fn full_access_mode_selection_at_start() {
    use Mode::{ApprovalRequired as Ask, FullAccess as Full};
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("modes.jsonl");
    let yf = r#"[{"id":"yolo","name":"YOLO"},{"id":"plan","name":"Plan"},{"id":"default","name":"Default"}]"#;
    let af = r#"[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"},{"id":"default","name":"Default"},{"id":"yolo","name":"YOLO"}]"#;
    let unk = Mode::Unknown("future-mode".into());
    type StartCase<'a> = (
        &'a str,
        Option<&'a str>,
        bool,
        Mode,
        &'a [(&'a str, &'a str)],
    );
    let cases: [StartCase<'_>; 8] = [
        ("yolo/full", Some(YOLO), false, Full, &[m("yolo")]),
        ("yolo/ask", Some(YOLO), false, Ask, &[]),
        (
            "bypass",
            Some(BYPASS),
            true,
            Full,
            &[o("bypassPermissions")],
        ),
        ("closest", Some(EDITS), false, Full, &[m("acceptEdits")]),
        ("default", None, false, Full, &[]),
        ("leave-yolo", Some(yf), false, Ask, &[m("default")]),
        ("unknown", Some(af), false, unk, &[m("default")]),
        ("keep-auto", Some(af), false, Ask, &[]),
    ];
    for (label, modes, opt, mode, want) in cases {
        let _ = std::fs::remove_file(&log);
        let env = modes_env(modes, opt, log.to_str().unwrap());
        let f = RegistryAgentFlavor::new("some-agent", command(&env), false);
        start(f, dir.path(), mode).await.session.shutdown().await;
        assert_eq!(mode_writes(&log), want_writes(want), "{label}");
    }
}

#[tokio::test]
async fn leaving_full_access_restores_or_clamps_mode() {
    use Mode::{ApprovalRequired as Ask, Auto, AutoAcceptEdits as Accept, FullAccess as Full};
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("modes.jsonl");
    let auto = r#"[{"id":"default","name":"Default"},{"id":"auto","name":"Auto"}]"#;
    let wide = r#"[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"},{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"},{"id":"yolo","name":"YOLO"}]"#;
    type ModeWrite = (&'static str, &'static str);
    let cases: [(&str, &str, bool, Mode, &[ModeWrite]); 8] = [
        (
            "e->ask",
            EDITS,
            false,
            Ask,
            &[m("acceptEdits"), m("default")],
        ),
        (
            "e->acc",
            EDITS,
            false,
            Accept,
            &[m("acceptEdits"), m("default")],
        ),
        ("a->ask", auto, false, Ask, &[m("auto"), m("default")]),
        ("a->acc", auto, false, Accept, &[m("auto"), m("default")]),
        (
            "o->ask",
            EDITS,
            true,
            Ask,
            &[o("acceptEdits"), o("default")],
        ),
        ("w->ask", wide, false, Ask, &[m("yolo"), m("default")]),
        (
            "w->acc",
            wide,
            false,
            Accept,
            &[m("yolo"), m("acceptEdits")],
        ),
        ("w->auto", wide, false, Auto, &[m("yolo"), m("auto")]),
    ];
    for (label, modes, opt, second, want) in cases {
        let _ = std::fs::remove_file(&log);
        let env = modes_env(Some(modes), opt, log.to_str().unwrap());
        let f = RegistryAgentFlavor::new("some-agent", command(&env), false);
        let mut h = start(f, dir.path(), Full).await;
        assert_eq!(turn(&mut h, Full).await.1, Outcome::Done, "{label}");
        assert_eq!(turn(&mut h, second).await.1, Outcome::Done, "{label}");
        h.session.shutdown().await;
        assert_eq!(mode_writes(&log), want_writes(want), "{label}");
    }
}
