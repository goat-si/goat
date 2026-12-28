//! Access modes, additional folders, provider retries and child sessions as a live agent process sees
//! them, against the fake agent (`src/bin/acp_mock_agent.rs`). No real agent, login or network.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderFailureClass, RuntimeMode, ThreadId, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use goat2_engine_acp::agents::{fx::Fx, grok::Grok};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind,
    LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec, TurnOutcome, TurnSettings,
};
use serde_json::{Value, json};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
const TOKEN: &str = "goat-session-token-0123456789";

fn registry(agent_id: &str) -> Arc<dyn AcpFlavor> {
    let command = LaunchCommand::new(MOCK, Vec::<String>::new());
    Arc::new(RegistryAgentFlavor::new(agent_id, command, false))
}

fn grok() -> Arc<dyn AcpFlavor> {
    Arc::new(Grok {
        binary_path: Some(MOCK.into()),
        ..Grok::default()
    })
}

fn fx() -> Arc<dyn AcpFlavor> {
    Arc::new(Fx {
        binary_path: Some(MOCK.into()),
        ..Fx::default()
    })
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: "default".into(),
        options: None,
    }
}

async fn start(
    flavor: Arc<dyn AcpFlavor>,
    dir: &Path,
    mode: RuntimeMode,
    env: &[(&str, &str)],
    roots: &[&Path],
) -> Result<EngineHandle, EngineError> {
    let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string()));
    let spec = SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: "agent".into(),
            launch: Some(LaunchSpec {
                binary: None,
                args: vec![],
                env: env.collect(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            ThreadId::new("thread"),
            EngineConfig {
                additional_workspace_roots: (!roots.is_empty())
                    .then(|| roots.iter().map(|r| r.display().to_string()).collect()),
                interaction_mode: None,
                provider_instance_id: "agent".into(),
                model_selection: selection(),
                runtime_mode: mode,
                cwd: dir.display().to_string(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: TOKEN.into(),
            },
        )
    };
    AcpEngineFactory::new(flavor)
        .with_mcp_bridge(McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .start(spec)
        .await
}

/// One turn that plays `steps`, and everything the engine reported in it.
async fn play(agent_id: &str, version: &str, steps: &[Value]) -> (Vec<EngineEvent>, TurnOutcome) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&script, lines.join("\n")).unwrap();
    let env = [
        ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ("GOAT_ACP_PROTOCOL_VERSION", version),
    ];
    let mode = RuntimeMode::FullAccess;
    let mut handle = start(registry(agent_id), dir.path(), mode.clone(), &env, &[])
        .await
        .unwrap();
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "in-1".into(),
        text: "go".into(),
        attachments: vec![],
    };
    let settings = TurnSettings::new(selection(), mode);
    handle.session.start_turn(vec![input], &settings).await;
    let mut events = Vec::new();
    let outcome = loop {
        let event = tokio::time::timeout(Duration::from_secs(20), handle.events.recv())
            .await
            .expect("event in time")
            .expect("event");
        if let EngineEvent::TurnFinished { outcome, .. } = &event {
            break outcome.clone();
        }
        events.push(event);
    };
    handle.session.shutdown().await;
    (events, outcome)
}

/// Whether the started agent says its session can change its access mode.
async fn switches(flavor: Arc<dyn AcpFlavor>, modes: &str) -> bool {
    let dir = tempfile::tempdir().unwrap();
    let env = [("GOAT_ACP_MODES", modes)];
    let handle = start(flavor, dir.path(), RuntimeMode::ApprovalRequired, &env, &[])
        .await
        .unwrap();
    let caps = handle.session.live_capabilities().expect("negotiated");
    handle.session.shutdown().await;
    caps.sessions.supports_runtime_mode_switch_in_session
}

#[tokio::test]
async fn a_session_switches_modes_when_goat_writes_them_and_the_agent_offers_a_choice() {
    let two = r#"[{"id":"default","name":"Default"},{"id":"yolo","name":"YOLO"}]"#;
    let one = r#"[{"id":"default","name":"Default"}]"#;
    assert!(switches(registry("some-agent"), two).await);
    assert!(!switches(registry("some-agent"), one).await);
    assert!(!switches(registry("some-agent"), "[]").await);
    // Nothing here asks and works: from full access there is no way back in this session.
    let no_way_back = r#"[{"id":"plan","name":"Plan"},{"id":"yolo","name":"YOLO"}]"#;
    assert!(!switches(registry("some-agent"), no_way_back).await);
    // Grok's access mode is a launch flag, whatever modes its session lists.
    assert!(!switches(grok(), two).await);
    let asks = r#"[{"id":"ask","name":"Ask"},{"id":"code","name":"Code"}]"#;
    assert!(switches(fx(), asks).await);
}

/// Grok's `agent stdio` works only in its cwd: a chat is refused instead of silently lacking its folders.
#[tokio::test]
async fn grok_refuses_additional_folders() {
    let dir = tempfile::tempdir().unwrap();
    let extra = dir.path().join("extra");
    std::fs::create_dir(&extra).unwrap();
    let mode = RuntimeMode::FullAccess;
    let refused = start(grok(), dir.path(), mode, &[], &[&extra]).await;
    let error = refused.expect_err("refused").to_string();
    assert!(error.contains("additional workspace folders"), "{error}");
}

fn retry(session: &str, category: &str, detail: &str) -> Value {
    json!({"notify": "_session/retrying", "params": {
        "sessionId": session, "category": category, "detail": detail
    }})
}

#[tokio::test]
async fn a_provider_retry_is_live_counted_and_without_secrets() {
    let steps = [
        retry(
            "$SESSION",
            "rate_limited",
            &format!("Rate limited, key {TOKEN}"),
        ),
        retry("another-session", "server_error", "not ours"),
        retry("$SESSION", "connection", "Connection lost"),
    ];
    let (events, outcome) = play("mistral-vibe", "1", &steps).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let retries: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ProviderRetry { failure, retry, .. } => Some((failure, retry)),
            _ => None,
        })
        .collect();
    assert_eq!(retries.len(), 2, "{events:?}");
    let seen: Vec<_> = retries
        .iter()
        .map(|(failure, retry)| (&failure.class, failure.code.as_deref(), retry.attempt))
        .collect();
    assert_eq!(
        seen,
        [
            // A rate limit that passes is no spent usage limit.
            (
                &ProviderFailureClass::ProviderError,
                Some("rate_limited"),
                1
            ),
            (&ProviderFailureClass::TransportError, Some("connection"), 2),
        ]
    );
    let first = &retries[0].0;
    assert!(first.message.starts_with("Rate limited"), "{first:?}");
    assert!(!first.message.contains(TOKEN), "{first:?}");
    assert_eq!(first.retryable, Some(true));
    let notice = |event: &EngineEvent| matches!(event, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::SystemNotice { .. }));
    assert!(!events.iter().any(notice), "shown as a retry only");
}

fn child(update: Value) -> Value {
    json!({"notify": "session/update", "params": {"sessionId": "child-1", "update": update}})
}

/// A child session named only by the protocol's own frames: its task, its reply and its end.
fn child_steps() -> Vec<Value> {
    vec![
        child(
            json!({"sessionUpdate": "session_message", "messageId": "m-1",
            "senderSessionId": "$SESSION", "content": [{"type": "text", "text": "find the bug"}]}),
        ),
        json!({"notify": "session/update", "params": {"sessionId": "$SESSION", "update": {
            "sessionUpdate": "subagent_update", "sessionId": "child-1", "title": "Bug hunt",
            "state": {"state": "running"}}}}),
        child(json!({"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "found it"}})),
        json!({"notify": "session/update", "params": {"sessionId": "$SESSION", "update": {
            "sessionUpdate": "subagent_update", "sessionId": "child-1",
            "state": {"state": "idle", "stopReason": "end_turn"}}}}),
    ]
}

fn subagents(events: &[EngineEvent]) -> Vec<TurnItem> {
    let items = events.iter().filter_map(|event| match event {
        EngineEvent::ItemCompleted { item, .. } => Some((**item).clone()),
        _ => None,
    });
    items
        .filter(|item| matches!(item.body, TurnItemBody::Subagent { .. }))
        .collect()
}

#[tokio::test]
async fn any_v2_agents_child_session_is_a_subagent() {
    let (events, outcome) = play("some-agent", "2", &child_steps()).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let started = |event: &EngineEvent| matches!(event, EngineEvent::ItemStarted { item, .. } if matches!(item.body, TurnItemBody::Subagent { .. }));
    assert!(
        events.iter().any(started),
        "shown while it runs: {events:?}"
    );
    let written = subagents(&events);
    assert_eq!(written.len(), 1, "{events:?}");
    assert_eq!(written[0].status, TurnItemStatus::Completed);
    let TurnItemBody::Subagent {
        prompt,
        result,
        child_session_id,
        ..
    } = &written[0].body
    else {
        unreachable!()
    };
    assert_eq!(prompt, "find the bug");
    assert_eq!(result.as_deref(), Some("found it"));
    assert_eq!(child_session_id.as_deref(), Some("child-1"));
    assert_eq!(written[0].title.as_deref(), Some("Bug hunt"));

    // The frames belong to version 2 of the protocol.
    let (events, outcome) = play("some-agent", "1", &child_steps()).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(subagents(&events).is_empty(), "{events:?}");
}

/// The child's own `state_update` ends it too, and a second message to it opens no second row.
#[tokio::test]
async fn a_v2_childs_own_state_ends_it_and_a_second_message_adds_no_row() {
    let mut steps = child_steps();
    steps.truncate(3);
    steps.push(child(
        json!({"sessionUpdate": "session_message", "messageId": "m-2",
        "senderSessionId": "$SESSION", "content": [{"type": "text", "text": "and the test"}]}),
    ));
    steps.push(child(
        json!({"sessionUpdate": "state_update", "state": "idle",
        "stopReason": "error", "error": {"message": "gave up"}}),
    ));
    let (events, outcome) = play("some-agent", "2", &steps).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let written = subagents(&events);
    assert_eq!(written.len(), 1, "{events:?}");
    assert_eq!(written[0].status, TurnItemStatus::Failed);
    let TurnItemBody::Subagent { prompt, .. } = &written[0].body else {
        unreachable!()
    };
    assert_eq!(prompt, "find the bug");
}

/// The protocol's own child frames read the same whichever registry agent sent them.
#[tokio::test]
async fn copilot_child_sessions_on_v2_are_subagents_too() {
    let (events, outcome) = play("github-copilot-cli", "2", &child_steps()).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let written = subagents(&events);
    assert_eq!(written.len(), 1, "{events:?}");
    assert_eq!(written[0].title.as_deref(), Some("Bug hunt"));
    assert_eq!(written[0].status, TurnItemStatus::Completed);
}

/// A provider that packs its call id and item id into one id with a newline between them is read by the
/// call id alone, so an update that names only the call reaches the same row.
#[tokio::test]
async fn newline_packed_tool_call_ids_name_one_call() {
    let root = |update: Value| json!({"update": update});
    let steps = [
        root(
            json!({"sessionUpdate": "tool_call", "toolCallId": "call_1\nfc_9", "title": "Read it",
            "kind": "read", "status": "in_progress"}),
        ),
        root(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "call_1", "status": "completed"}),
        ),
    ];
    let (events, outcome) = play("some-agent", "1", &steps).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let rows: Vec<TurnItem> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str().contains(":tool:") => {
                Some((**item).clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 1, "{events:?}");
    assert!(
        rows[0].id.as_str().ends_with(":tool:call_1"),
        "{:?}",
        rows[0].id
    );
    assert_eq!(rows[0].status, TurnItemStatus::Completed);
}
