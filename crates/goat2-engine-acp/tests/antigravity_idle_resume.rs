//! Antigravity planned idle-reclaim resume vs genuine crash/restart behavior against the offline
//! ACP mock (`GOAT_ACP_ANTIGRAVITY=1`).
use goat2_contracts::{EngineConfig, EngineRef, ModelSelection, RuntimeMode, TurnItemBody};
use goat2_engine_acp::agents::antigravity::Antigravity;
use goat2_engine_acp::{AcpEngineFactory, McpBridgeCommand};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint, ProviderTarget,
    SessionSpec, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";

fn low() -> ModelSelection {
    ModelSelection {
        instance_id: "antigravity".into(),
        model: "gemini-test-low".into(),
        options: None,
    }
}

fn engine_config(cwd: &Path) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "antigravity".into(),
        model_selection: low(),
        runtime_mode: RuntimeMode::FullAccess,
        cwd: cwd.to_string_lossy().into_owned(),
    }
}

fn target(log: &Path, env: &[(&str, &str)]) -> ProviderTarget {
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    vars.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
    vars.insert(
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        log.to_string_lossy().into_owned(),
    );
    ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into()),
            args: vec![],
            env: vars,
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn spec(cwd: &Path, target: &ProviderTarget, resume: Option<EngineRef>) -> SessionSpec {
    SessionSpec {
        instance: Some(target.clone()),
        resume,
        ..SessionSpec::new(
            "t".into(),
            engine_config(cwd),
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    }
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "i".into(),
        text: text.into(),
        attachments: vec![],
    }]
}

fn write_script(dir: &Path, name: &str, steps: &[Value]) -> PathBuf {
    let path = dir.join(name);
    let body = steps
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, body).unwrap();
    path
}

fn factory() -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(Antigravity::default()))
        .with_mcp_bridge(McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()))
}

fn settings() -> TurnSettings {
    TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: low(),
        runtime_mode: RuntimeMode::FullAccess,
    }
}

async fn run_turn(handle: &mut EngineHandle, text: &str) -> (TurnOutcome, Vec<EngineEvent>) {
    let started = handle.session.start_turn(input(text), &settings()).await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "expected Accepted, got {started:?}"
    );
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let event = handle.events.recv().await.expect("event stream closed");
            let done = match &event {
                EngineEvent::TurnFinished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            };
            events.push(event);
            if let Some(outcome) = done {
                return outcome;
            }
        }
    })
    .await
    .expect("turn finished in time");
    (outcome, events)
}

fn prompt_texts_from_log(log: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry.get("method").and_then(Value::as_str) == Some("session/prompt"))
        .map(|entry| {
            entry
                .pointer("/params/prompt")
                .and_then(Value::as_array)
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter_map(|b| b.get("text").and_then(Value::as_str).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

fn notices(events: &[EngineEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::SystemNotice { message, .. } => Some(message.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn background_command(output: &str) -> Value {
    json!({
        "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "cmd-bg-1",
            "kind": "execute",
            "title": "Run sleep 60",
            "status": "completed",
            "rawInput": {"CommandLine": "sleep 60"},
            "rawOutput": {"output": output}
        }
    })
}

#[tokio::test]
async fn planned_idle_reclaim_resume_clarifies_once_and_filters_false_restart_notice() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let factory = factory();

    let log1 = dir.path().join("log1.jsonl");
    let script1 = write_script(
        dir.path(),
        "s1.jsonl",
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "turn 1 ok"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t1 = target(&log1, &[("GOAT_ACP_SCRIPT", script1.to_str().unwrap())]);
    let mut h1 = factory.start(spec(&cwd, &t1, None)).await.expect("start 1");
    let (outcome, _) = run_turn(&mut h1, "hello").await;
    assert_eq!(outcome, TurnOutcome::Done);
    let engine_ref = h1.engine_ref.clone();
    h1.session.shutdown_for_idle_reclaim().await;

    let log2 = dir.path().join("log2.jsonl");
    let script2 = write_script(
        dir.path(),
        "s2.jsonl",
        &[
            json!({"update": {"sessionUpdate": "notice", "title": "[Notice] All your subagents and background tasks have been stopped due to server restart.", "severity": "warning"}}),
            json!({"update": {"sessionUpdate": "notice", "title": "Quota note: normal info", "severity": "info"}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "turn 2 ok"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t2 = target(&log2, &[("GOAT_ACP_SCRIPT", script2.to_str().unwrap())]);
    let mut h2 = factory
        .start(spec(&cwd, &t2, Some(engine_ref)))
        .await
        .expect("resume 2");
    let (outcome2, events2) = run_turn(&mut h2, "continue please").await;
    assert_eq!(outcome2, TurnOutcome::Done);
    let (outcome3, _) = run_turn(&mut h2, "third turn").await;
    assert_eq!(outcome3, TurnOutcome::Done);
    h2.session.shutdown().await;

    let prompts = prompt_texts_from_log(&log2);
    assert_eq!(prompts.len(), 2, "expected 2 resumed prompts: {prompts:?}");
    assert!(
        prompts[0]
            .iter()
            .any(|t| t.contains("did not restart") && t.contains("server restart")),
        "resumed turn 1 after planned idle reclaim must carry clarification: {:?}",
        prompts[0]
    );
    assert!(
        prompts[0].iter().any(|t| t == "continue please"),
        "user prompt text must be preserved: {:?}",
        prompts[0]
    );
    assert!(
        !prompts[1].iter().any(|t| t.contains("did not restart")),
        "clarification must be one-shot and never repeat on turn 2: {:?}",
        prompts[1]
    );
    let seen_notices = notices(&events2);
    assert!(
        !seen_notices
            .iter()
            .any(|n| n.contains("stopped due to server restart")),
        "false server restart wire notice must be filtered on planned idle-reclaim resume: {seen_notices:?}"
    );
    assert!(
        seen_notices
            .iter()
            .any(|n| n.contains("Quota note: normal info")),
        "unrelated notices must be preserved: {seen_notices:?}"
    );
}

#[tokio::test]
async fn non_idle_shutdown_and_real_host_restart_do_not_clarify_or_suppress_notice() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let f1 = factory();

    let log1 = dir.path().join("log1.jsonl");
    let script1 = write_script(
        dir.path(),
        "s1.jsonl",
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t1 = target(&log1, &[("GOAT_ACP_SCRIPT", script1.to_str().unwrap())]);
    let mut h1 = f1.start(spec(&cwd, &t1, None)).await.expect("start 1");
    let (outcome, _) = run_turn(&mut h1, "hello").await;
    assert_eq!(outcome, TurnOutcome::Done);
    let engine_ref = h1.engine_ref.clone();
    // Non-idle shutdown (simulates crash / error restart / explicit stop).
    h1.session.shutdown().await;

    let log2 = dir.path().join("log2.jsonl");
    let script2 = write_script(
        dir.path(),
        "s2.jsonl",
        &[
            json!({"update": {"sessionUpdate": "notice", "title": "[Notice] All your subagents and background tasks have been stopped due to server restart.", "severity": "warning"}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "resumed"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t2 = target(&log2, &[("GOAT_ACP_SCRIPT", script2.to_str().unwrap())]);
    let mut h2 = f1
        .start(spec(&cwd, &t2, Some(engine_ref.clone())))
        .await
        .expect("resume after non-idle stop");
    let (outcome2, events2) = run_turn(&mut h2, "are you there").await;
    assert_eq!(outcome2, TurnOutcome::Done);
    let prompts2 = prompt_texts_from_log(&log2);
    assert!(
        !prompts2[0].iter().any(|t| t.contains("did not restart")),
        "non-idle stop must NOT inject idle-reclaim clarification: {:?}",
        prompts2[0]
    );
    assert!(
        notices(&events2)
            .iter()
            .any(|n| n.contains("stopped due to server restart")),
        "non-idle stop must preserve genuine restart notice"
    );

    // Planned idle reclaim on factory 1, then simulate a real host restart (fresh factory 2).
    h2.session.shutdown_for_idle_reclaim().await;
    let f2 = factory();
    let log3 = dir.path().join("log3.jsonl");
    let t3 = target(&log3, &[("GOAT_ACP_SCRIPT", script2.to_str().unwrap())]);
    let mut h3 = f2
        .start(spec(&cwd, &t3, Some(engine_ref)))
        .await
        .expect("resume on fresh host factory");
    let (outcome3, events3) = run_turn(&mut h3, "after host restart").await;
    assert_eq!(outcome3, TurnOutcome::Done);
    h3.session.shutdown().await;
    let prompts3 = prompt_texts_from_log(&log3);
    assert!(
        !prompts3[0].iter().any(|t| t.contains("did not restart")),
        "fresh host factory after real host restart must NOT inject idle-reclaim clarification: {:?}",
        prompts3[0]
    );
    assert!(
        notices(&events3)
            .iter()
            .any(|n| n.contains("stopped due to server restart")),
        "fresh host factory must preserve genuine restart notice"
    );
}

#[tokio::test]
async fn expired_outliving_command_refuses_planned_idle_reclaim_marker() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let factory = factory().with_background_command_hold(Duration::from_millis(250));

    let log1 = dir.path().join("log1.jsonl");
    let script1 = write_script(
        dir.path(),
        "s1.jsonl",
        &[
            background_command("Command is still running in the background."),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "started"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t1 = target(&log1, &[("GOAT_ACP_SCRIPT", script1.to_str().unwrap())]);
    let mut h1 = factory.start(spec(&cwd, &t1, None)).await.expect("start 1");
    let (outcome1, _) = run_turn(&mut h1, "run bg").await;
    assert_eq!(outcome1, TurnOutcome::Done);
    assert!(h1.session.has_pending_background_work());
    tokio::time::timeout(Duration::from_secs(10), async {
        while h1.session.has_pending_background_work() {
            // discipline-allow: test-fixed-sleep polls background hold expiry bounded by 10 s timeout
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("outliving command hold expired");
    let engine_ref = h1.engine_ref.clone();
    h1.session.shutdown_for_idle_reclaim().await;

    let log2 = dir.path().join("log2.jsonl");
    let script2 = write_script(
        dir.path(),
        "s2.jsonl",
        &[
            json!({"update": {"sessionUpdate": "notice", "title": "[Notice] All your background tasks have been stopped due to server restart.", "severity": "warning"}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t2 = target(&log2, &[("GOAT_ACP_SCRIPT", script2.to_str().unwrap())]);
    let mut h2 = factory
        .start(spec(&cwd, &t2, Some(engine_ref)))
        .await
        .expect("resume 2");
    let (outcome2, events2) = run_turn(&mut h2, "check status").await;
    assert_eq!(outcome2, TurnOutcome::Done);
    h2.session.shutdown().await;

    let prompts2 = prompt_texts_from_log(&log2);
    assert!(
        !prompts2[0].iter().any(|t| t.contains("did not restart")),
        "expired unreported background command must NOT claim clean idle reclaim: {:?}",
        prompts2[0]
    );
    assert!(
        notices(&events2)
            .iter()
            .any(|n| n.contains("stopped due to server restart")),
        "expired unreported background command must not suppress restart notice"
    );
}

#[tokio::test]
async fn slash_command_defers_clarification_and_empty_turn_stays_declined() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let factory = factory();

    let log1 = dir.path().join("log1.jsonl");
    let script1 = write_script(
        dir.path(),
        "s1.jsonl",
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t1 = target(&log1, &[("GOAT_ACP_SCRIPT", script1.to_str().unwrap())]);
    let mut h1 = factory.start(spec(&cwd, &t1, None)).await.expect("start 1");
    let (outcome1, _) = run_turn(&mut h1, "hello").await;
    assert_eq!(outcome1, TurnOutcome::Done);
    let engine_ref = h1.engine_ref.clone();
    h1.session.shutdown_for_idle_reclaim().await;

    let log2 = dir.path().join("log2.jsonl");
    let script2 = write_script(
        dir.path(),
        "s2.jsonl",
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "slash ok"}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let t2 = target(&log2, &[("GOAT_ACP_SCRIPT", script2.to_str().unwrap())]);
    let mut h2 = factory
        .start(spec(&cwd, &t2, Some(engine_ref)))
        .await
        .expect("resume 2");

    // Empty turn must remain declined, never sending synthetic clarification alone.
    let empty = h2.session.start_turn(input(""), &settings()).await;
    assert!(
        matches!(empty, TurnStartResult::Declined { .. }),
        "empty prompt must be declined: {empty:?}"
    );

    // Slash command stays first without clarification and defers clarification to next prompt.
    let (o_slash, _) = run_turn(&mut h2, "/status").await;
    assert_eq!(o_slash, TurnOutcome::Done);
    let (o_next, _) = run_turn(&mut h2, "real prompt").await;
    assert_eq!(o_next, TurnOutcome::Done);
    h2.session.shutdown().await;

    let prompts = prompt_texts_from_log(&log2);
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert_eq!(
        prompts[0],
        vec!["/status".to_owned()],
        "slash command must stay first without clarification"
    );
    assert!(
        prompts[1]
            .iter()
            .any(|t| t.contains("did not restart") && t.contains("server restart")),
        "deferred clarification must be sent on the next non-slash turn: {:?}",
        prompts[1]
    );
    assert!(prompts[1].iter().any(|t| t == "real prompt"));
}
