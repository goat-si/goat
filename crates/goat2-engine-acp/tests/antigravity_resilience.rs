//! Antigravity run resilience against the offline ACP mock (`GOAT_ACP_ANTIGRAVITY=1`): native
//! background commands that outlive their run, a follow-up that ends a run held only for them,
//! a stopped subagent whose record is cut off mid-line, and a fork from one turn at the agent's
//! step message. (A held run kept alive by its subagents' growing records is tested against the
//! engine's state in `src/engine/outliving_tests.rs`, where every look is deterministic.)
use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, ModelSelection, NativeRefStrength,
    RuntimeMode, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::{
    AcpEngineFactory, IdleTurnSettlement, McpBridgeCommand, SubagentIdleWatch,
    TranscriptSettlementPolicy,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint,
    NativeForkSpec, ProviderTarget, SessionSpec, SteerResult, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";
const SESSION_ID: &str = "5d2c7b1a-3e4f-4a6b-9c8d-1e2f3a4b5c6d";
const CHILD: &str = "c3d4e5f6-a7b8-4c9d-8e0f-2a3b4c5d6e7f";

fn low() -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: "gemini-test-low".into(),
        options: None,
    }
}

fn engine_config(cwd: &Path) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "agent".into(),
        model_selection: low(),
        runtime_mode: RuntimeMode::FullAccess,
        cwd: cwd.to_string_lossy().into_owned(),
    }
}

/// The mock as the instance's program, with `env` and the request log.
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
        instance_id: goat2_contracts::ProviderInstanceId::new("test"),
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

fn spec(cwd: &Path, target: &ProviderTarget) -> SessionSpec {
    SessionSpec {
        instance: Some(target.clone()),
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

fn write_script(dir: &Path, steps: &[Value]) -> PathBuf {
    let path = dir.join("script.jsonl");
    let body = steps
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, body).unwrap();
    path
}

/// Antigravity whose managed profile is `profile` (where agy keeps its records).
fn with_profile(profile: &Path) -> Antigravity {
    Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into(),
                harness_path: None,
                version: Some("1.5.28".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(profile, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(std::collections::HashMap::new()),
        }),
        ..Default::default()
    }
}

fn factory(flavor: Antigravity) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()))
}

fn brain(profile: &Path, session: &str) -> PathBuf {
    profile
        .join("antigravity-acp/brain")
        .join(session)
        .join(".system_generated")
}

fn append_raw(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
}

fn completed(events: &[EngineEvent]) -> Vec<TurnItem> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some((**item).clone()),
            _ => None,
        })
        .collect()
}

fn notices(events: &[EngineEvent]) -> Vec<String> {
    completed(events)
        .into_iter()
        .filter_map(|item| match item.body {
            TurnItemBody::SystemNotice { message, .. } => Some(message),
            _ => None,
        })
        .collect()
}

fn read_log(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn forks(log: &Path) -> Vec<Value> {
    read_log(log)
        .into_iter()
        .filter(|m| m["method"] == "session/fork")
        .map(|m| m["params"].clone())
        .collect()
}

async fn accepted(handle: &EngineHandle, text: &str) -> String {
    match handle
        .session
        .start_turn(
            input(text),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected an accepted turn: {other:?}"),
    }
}

/// Every event until the turn finishes (bounded), with its outcome.
async fn until_finished(
    handle: &mut EngineHandle,
    events: &mut Vec<EngineEvent>,
    within: Duration,
    what: &str,
) -> TurnOutcome {
    tokio::time::timeout(within, async {
        loop {
            let event = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                let outcome = outcome.clone();
                events.push(event);
                return outcome;
            }
            events.push(event);
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}: {events:#?}"))
}

/// Wait (bounded) until the fake agent wrote `marker`: it ran its script that far.
async fn until_written(marker: &Path, handle: &mut EngineHandle, events: &mut Vec<EngineEvent>) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !marker.exists() {
            while let Ok(event) = handle.events.try_recv() {
                events.push(event);
            }
            // discipline-allow: test-fixed-sleep poll step of a wait bounded by the timeout above
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the fake agent reached its marker");
}

fn background_command(ack: &str) -> Value {
    json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Run run_command",
        "kind": "execute", "status": "completed",
        "rawInput": {"CommandLine": "cargo test", "WaitMsBeforeAsync": 10000},
        "rawOutput": ack}})
}

/// A command the agent named no task for can never be matched to its report, so its run ends
/// at `end_turn`; the command still runs in the agent, so the session keeps reporting
/// process-bound work (the host's idle reclaim must not stop the agent under it) until the
/// background command hold has passed.
#[tokio::test]
async fn a_background_command_that_outlives_its_run_keeps_the_agent_process() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let script = write_script(
        dir.path(),
        &[
            background_command("Command is still running in the background."),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Started the checks."}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let target = target(
        &dir.path().join("log.jsonl"),
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
    );
    let mut handle = factory(Antigravity::default())
        .with_background_command_hold(Duration::from_secs(3))
        .start(spec(&cwd, &target))
        .await
        .expect("start");
    accepted(&handle, "run the checks").await;
    let mut events = Vec::new();
    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(20),
        "the run ends at end_turn",
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        handle.session.has_pending_background_work(),
        "a command still running after its run keeps the agent process"
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        while handle.session.has_pending_background_work() {
            // discipline-allow: test-fixed-sleep poll step of a wait bounded by the timeout above
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("an unreported command stops keeping the process after the hold");
    handle.session.shutdown().await;
}

/// A finished run stays open until its native background command reports. A follow-up during
/// that hold used to wait behind it (up to the 30-minute hold): now it ends the run at
/// once with its reply and a notice, the follow-up is declined so the host starts it as the next
/// run, the command keeps the process until its report arrives, and the report clears it.
#[tokio::test]
async fn a_follow_up_ends_a_run_held_only_for_its_background_command() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let responded = dir.path().join("responded");
    let release = dir.path().join("release");
    let script = write_script(
        dir.path(),
        &[
            background_command(
                "Command is still running in the background as task conv-1/task-60.",
            ),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "I'll wait for the checks."}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
            json!({"appendFile": responded.to_str().unwrap(), "lines": [1]}),
            json!({"waitFor": release.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text",
                "text": "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."}}}),
        ],
    );
    let target = target(
        &dir.path().join("log.jsonl"),
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
    );
    let mut handle = factory(Antigravity::default())
        .start(spec(&cwd, &target))
        .await
        .expect("start");
    let turn_id = accepted(&handle, "check and commit").await;
    let mut events = Vec::new();
    until_written(&responded, &mut handle, &mut events).await;
    let held = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if matches!(
                handle.events.recv().await.expect("event"),
                EngineEvent::TurnFinished { .. }
            ) {
                return;
            }
        }
    })
    .await;
    assert!(held.is_err(), "the run is held for its background command");

    let steered = handle
        .session
        .steer(&turn_id, input("also update the docs"))
        .await;
    assert!(
        matches!(steered, SteerResult::Declined { .. }),
        "the follow-up is left to the host as the next run: {steered:?}"
    );
    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(10),
        "the follow-up ends the held run at once",
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        notices(&events)
            .iter()
            .any(|n| n.contains("background command") && n.contains("still running")),
        "the run says its command keeps running: {events:#?}"
    );
    assert!(
        handle.session.has_pending_background_work(),
        "the detached command keeps the agent process"
    );

    std::fs::write(&release, "go").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while handle.session.has_pending_background_work() {
            // discipline-allow: test-fixed-sleep poll step of a wait bounded by the timeout above
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the command's report releases the process");
    handle.session.shutdown().await;
}

/// A child its parent stopped (`manage_subagents` kill) only has agy's record of it marked
/// `SUBAGENT_STATE_KILLED`; its own transcript can end in a line the stop cut off mid-write. The
/// cut-off record alone never ends the child nor fails it; once the record says killed, the child
/// ends as stopped (not failed) and stops holding the parent, whose open prompt then settles from
/// the parent's transcript.
#[tokio::test]
async fn a_stopped_subagent_with_a_cut_off_record_releases_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    append_raw(
        &brain(&profile, CHILD).join("logs/transcript.jsonl"),
        concat!(
            "{\"step_index\":0,\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"content\":\"Audit the diff\"}\n",
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"content\":\"Reading files.\",\"tool_calls\":[{\"name\":\"view_file\",\"args\":{}}]}\n",
            "{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"ERR"
        )
        .as_bytes(),
    );
    let root_record = brain(&profile, SESSION_ID).join("logs/transcript.jsonl");
    std::fs::create_dir_all(root_record.parent().unwrap()).unwrap();
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "auditor", "Prompt": "Audit the diff"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv", "status": "completed",
                "rawOutput": format!("Created the following subagent:\n{{\"conversationId\": \"{CHILD}\"}}")}}),
            json!({"appendFile": root_record.to_str().unwrap(), "lines": [
                {"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "audit"},
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Stopped the auditor; done.", "tool_calls": []}
            ]}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Stopped the auditor; done."}}}),
            json!({"hang": true}),
        ],
    );
    let target = target(
        &dir.path().join("log.jsonl"),
        &[
            ("GOAT_ACP_SESSION_ID", SESSION_ID),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
    );
    let mut handle = factory(with_profile(&profile))
        .with_idle_turn_settlement(Some(IdleTurnSettlement {
            after_schedule: Duration::from_secs(600),
            after_silence: Duration::from_secs(600),
        }))
        .with_transcript_settlement(Some(TranscriptSettlementPolicy {
            settle_delay: Duration::from_millis(50),
            poll_interval: Duration::from_millis(100),
            ceiling: Duration::from_secs(10),
        }))
        .with_subagent_idle_watch(Some(SubagentIdleWatch {
            poll_interval: Duration::from_millis(100),
            quiet: Duration::from_millis(50),
        }))
        .start(spec(&cwd, &target))
        .await
        .expect("start");
    accepted(&handle, "audit").await;
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = handle.events.recv().await.expect("event");
            let text = matches!(&event, EngineEvent::TextDelta { .. });
            events.push(event);
            if text {
                return;
            }
        }
    })
    .await
    .expect("the parent's text arrived");

    let subagent_ends = |events: &[EngineEvent]| -> Vec<TurnItemStatus> {
        completed(events)
            .into_iter()
            .filter(|item| matches!(item.body, TurnItemBody::Subagent { .. }))
            .map(|item| item.status)
            .collect()
    };
    // Many idle looks read the cut-off record: the child keeps running and holds the parent.
    let ended = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            let event = handle.events.recv().await.expect("event");
            let ends = matches!(&event, EngineEvent::TurnFinished { .. })
                || matches!(&event, EngineEvent::ItemCompleted { item, .. }
                    if matches!(item.body, TurnItemBody::Subagent { .. }));
            events.push(event);
            if ends {
                return;
            }
        }
    })
    .await;
    assert!(
        ended.is_err()
            && subagent_ends(&events).is_empty()
            && !events
                .iter()
                .any(|e| matches!(e, EngineEvent::TurnFinished { .. })),
        "a cut-off record neither ended nor failed the child: {events:#?}"
    );

    // The parent stops the child: agy marks its record (written whole, as a rename).
    let records = brain(&profile, SESSION_ID).join("subagents");
    std::fs::create_dir_all(&records).unwrap();
    let staged = records.join("staged.tmp");
    std::fs::write(
        &staged,
        json!({"conversationId": CHILD, "state": "SUBAGENT_STATE_KILLED", "subagentDescriptor": {"role": "auditor"}}).to_string(),
    )
    .unwrap();
    std::fs::rename(&staged, records.join(format!("{CHILD}.json"))).unwrap();

    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(15),
        "the stopped child releases the parent",
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(
        subagent_ends(&events).first(),
        Some(&TurnItemStatus::Cancelled),
        "the stopped child ends as stopped, never failed: {events:#?}"
    );
    handle.session.shutdown().await;
}

fn fork_spec(cwd: &Path, target: &ProviderTarget, turn: Option<&str>) -> NativeForkSpec {
    NativeForkSpec {
        request_id: "fork-1".into(),
        source: EngineRef {
            driver: EngineDriver::Antigravity,
            id: SESSION_ID.into(),
        },
        source_turn: turn.map(|id| EngineTurnRef {
            driver: EngineDriver::Antigravity,
            id: id.into(),
        }),
        target_thread_id: ThreadId::new("goat-fork-target"),
        target_engine: engine_config(cwd),
        target_instance: target.clone(),
    }
}

/// Run one turn whose agent tags its chunks with step messages; the factory and the turn id.
async fn forkable_turn(dir: &Path, version: &str) -> (AcpEngineFactory, String, PathBuf) {
    let cwd = dir.join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.join("log.jsonl");
    let script = write_script(
        dir,
        &[
            json!({"update": {"sessionUpdate": "agent_thought_chunk", "messageId": "step-1", "content": {"type": "text", "text": "Thinking."}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "messageId": "step-2", "content": {"type": "text", "text": "Done."}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let target = target(
        &log,
        &[
            ("GOAT_ACP_SESSION_ID", SESSION_ID),
            ("GOAT_ACP_SESSION_FORK", "1"),
            ("GOAT_ACP_AGENT_VERSION", version),
            ("GOAT_ACP_FORK_KNOWN_MESSAGES", "step-2"),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
    );
    let factory = factory(Antigravity::default());
    let mut handle = factory.start(spec(&cwd, &target)).await.expect("start");
    let turn_id = accepted(&handle, "answer").await;
    let mut events = Vec::new();
    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(20),
        "the turn ends",
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    handle.session.shutdown().await;
    (factory, turn_id, log)
}

/// agy 1.5.28 tags message and thought chunks with a step `messageId` and forks a session at one
/// (`session/fork` with `_meta.jetbrains.air.fork.messageId`). GOAT offers a fork from a turn and
/// forks it at the last step message of that turn; a turn this process did not see is Unsupported
/// with nothing written; an agent answering invalid params (-32602) did not fork, so that is
/// Unsupported too (the host's portable fork runs); a whole-session fork names no message.
#[tokio::test]
async fn a_turn_forks_at_its_last_step_message() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, turn_id, log) = forkable_turn(dir.path(), "1.5.28").await;
    let caps = factory.capabilities();
    assert!(caps.threads.can_fork_thread);
    assert!(caps.threads.can_fork_from_turn, "{caps:?}");
    assert_eq!(caps.identity.native_turn_ids, NativeRefStrength::Strong);
    let cwd = dir.path().join("w");
    let fork_target = |known: &str| {
        target(
            &log,
            &[
                ("GOAT_ACP_SESSION_FORK", "1"),
                ("GOAT_ACP_AGENT_VERSION", "1.5.28"),
                ("GOAT_ACP_FORK_KNOWN_MESSAGES", known),
            ],
        )
    };

    let forked = factory
        .fork(fork_spec(&cwd, &fork_target("step-2"), Some(&turn_id)))
        .await
        .expect("a fork from the turn");
    assert_eq!(forked.id, format!("fork-of-{SESSION_ID}"));
    let sent = forks(&log);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["sessionId"], SESSION_ID);
    assert_eq!(
        sent[0].pointer("/_meta/jetbrains/air/fork/messageId"),
        Some(&json!("step-2"))
    );

    let unknown = factory
        .fork(fork_spec(
            &cwd,
            &fork_target("step-2"),
            Some("turn-not-seen"),
        ))
        .await;
    assert!(
        matches!(unknown, Err(EngineError::Unsupported(_))),
        "{unknown:?}"
    );
    assert_eq!(forks(&log).len(), 1, "an unknown turn writes no fork");

    let refused = factory
        .fork(fork_spec(
            &cwd,
            &fork_target("another-step"),
            Some(&turn_id),
        ))
        .await;
    assert!(
        matches!(refused, Err(EngineError::Unsupported(_))),
        "-32602 on a turn's message is a fork that did not happen: {refused:?}"
    );
    assert_eq!(forks(&log).len(), 2);

    let whole = factory
        .fork(fork_spec(&cwd, &fork_target("step-2"), None))
        .await
        .expect("a whole-session fork");
    assert_eq!(whole.id, format!("fork-of-{SESSION_ID}"));
    let sent = forks(&log);
    assert_eq!(sent.len(), 3);
    assert!(
        sent[2].pointer("/_meta/jetbrains/air/fork").is_none(),
        "a whole-session fork names no message: {:?}",
        sent[2]
    );
}

/// An agy before 1.5.28 forks whole sessions only: no fork from a turn is offered, and one asked
/// for anyway is Unsupported before anything is written.
#[tokio::test]
async fn an_older_agent_forks_whole_sessions_only() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, turn_id, log) = forkable_turn(dir.path(), "1.5.27").await;
    let caps = factory.capabilities();
    assert!(caps.threads.can_fork_thread);
    assert!(!caps.threads.can_fork_from_turn);
    let target = target(
        &log,
        &[
            ("GOAT_ACP_SESSION_FORK", "1"),
            ("GOAT_ACP_AGENT_VERSION", "1.5.27"),
        ],
    );
    let refused = factory
        .fork(fork_spec(&dir.path().join("w"), &target, Some(&turn_id)))
        .await;
    assert!(
        matches!(refused, Err(EngineError::Unsupported(_))),
        "{refused:?}"
    );
    assert!(forks(&log).is_empty());
}

#[tokio::test]
async fn corrupted_thinking_signature_retires_session_and_opens_fresh_session_on_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let fail_script = write_script(
        dir.path(),
        &[json!({
            "error": {
                "code": -32603,
                "message": "Invalid thought signature in conversation history (thinking signature mismatch)"
            }
        })],
    );
    let factory = factory(Antigravity::default());
    let target1 = target(
        &log,
        &[
            ("GOAT_ACP_SESSION_ID", SESSION_ID),
            ("GOAT_ACP_SCRIPT", fail_script.to_str().unwrap()),
        ],
    );
    let mut handle = factory.start(spec(&cwd, &target1)).await.expect("start 1");
    let _turn_id = accepted(&handle, "continue").await;
    let mut events = Vec::new();
    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(20),
        "corrupted signature fails turn",
    )
    .await;
    assert!(
        matches!(outcome, TurnOutcome::Failed { ref reason } if reason.contains("corrupted thinking signature")),
        "{outcome:?}"
    );
    // Process exits cleanly after retiring the poisoned session.
    let exited = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match handle.events.recv().await {
                Some(EngineEvent::Exited { .. }) => return true,
                Some(_) => {}
                None => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(
        exited,
        "poisoned process should exit after corrupted thinking signature"
    );

    // Next start passes `spec.resume = Some(SESSION_ID)`, but because SESSION_ID was retired,
    // the driver must skip `session/resume` and open a fresh `session/new`.
    let log2 = dir.path().join("log2.jsonl");
    let ok_script = write_script(
        dir.path(),
        &[json!({"respond": {"stopReason": "end_turn"}})],
    );
    let target2 = target(
        &log2,
        &[
            ("GOAT_ACP_SESSION_ID", "fresh-session-2"),
            ("GOAT_ACP_SCRIPT", ok_script.to_str().unwrap()),
        ],
    );
    let mut resume_spec = spec(&cwd, &target2);
    resume_spec.resume = Some(EngineRef {
        driver: EngineDriver::Antigravity,
        id: SESSION_ID.into(),
    });
    let handle2 = factory
        .start(resume_spec)
        .await
        .expect("fresh start after retired session");
    assert_eq!(handle2.engine_ref.id, "fresh-session-2");
    let raw_log2 = std::fs::read_to_string(&log2).unwrap_or_default();
    assert!(
        raw_log2.contains("\"session/new\""),
        "retired session must open session/new: {raw_log2}"
    );
    assert!(
        !raw_log2.contains("\"session/resume\"") && !raw_log2.contains("\"session/load\""),
        "retired session must never attempt session/resume or session/load: {raw_log2}"
    );
    handle2.session.shutdown().await;
}

#[tokio::test]
async fn quota_exhausted_emits_usage_limited_without_restarting_process() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let script = write_script(
        dir.path(),
        &[json!({
            "error": {
                "code": -32603,
                "message": "RESOURCE_EXHAUSTED: model quota reached",
                "data": {
                    "details": [{ "quotaResetTimeStamp": "2026-12-13T08:00:00Z" }]
                }
            }
        })],
    );
    let factory = factory(Antigravity::default());
    let t = target(
        &log,
        &[
            ("GOAT_ACP_SESSION_ID", SESSION_ID),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
    );
    let mut handle = factory.start(spec(&cwd, &t)).await.expect("start");
    let _turn_id = accepted(&handle, "run").await;
    let mut events = Vec::new();
    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(20),
        "quota error fails turn",
    )
    .await;
    assert!(
        matches!(outcome, TurnOutcome::Failed { ref reason } if reason.contains("2026-12-13T08:00:00Z")),
        "{outcome:?}"
    );
    let usage_limited = events.iter().find_map(|e| match e {
        EngineEvent::UsageLimited {
            message, reset_at, ..
        } => Some((message.clone(), reset_at.clone())),
        _ => None,
    });
    assert!(
        matches!(
            usage_limited,
            Some((ref msg, Some(ref ts))) if msg.contains("quota") && ts == "2026-12-13T08:00:00Z"
        ),
        "expected UsageLimited with reset_at, got {events:#?}"
    );
    // Process must stay alive (no restart thrash on quota exhaustion).
    let exited_soon = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            match handle.events.recv().await {
                Some(EngineEvent::Exited { .. }) => return true,
                Some(_) => {}
                None => return true,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(
        !exited_soon,
        "quota exhaustion must not terminate/thrash the ACP process"
    );
    handle.session.shutdown().await;
}

/// What agy 1.6.4 answers when the account's quota ends (#7517).
const QUOTA_NOTICE: &str = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h53m16s.";

/// The text of an error step: agy 1.6.4 sends each one as a message of its own, a line of its own.
fn error_step(notice: &str) -> String {
    format!("\n{notice}\n")
}

fn said(message_id: &str, text: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "messageId": message_id, "content": {"type": "text", "text": text}}})
}

/// The end of a prompt that sends `updates` and then answers with `end_turn`.
async fn ended_normally(updates: &[Value]) -> (TurnOutcome, Vec<EngineEvent>) {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let mut steps = updates.to_vec();
    steps.push(json!({"respond": {"stopReason": "end_turn"}}));
    let script = write_script(dir.path(), &steps);
    let t = target(
        &dir.path().join("log.jsonl"),
        &[
            ("GOAT_ACP_SESSION_ID", SESSION_ID),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
    );
    let mut handle = factory(Antigravity::default())
        .start(spec(&cwd, &t))
        .await
        .expect("start");
    accepted(&handle, "run").await;
    let mut events = Vec::new();
    let outcome = until_finished(
        &mut handle,
        &mut events,
        Duration::from_secs(20),
        "the prompt ends",
    )
    .await;
    handle.session.shutdown().await;
    (outcome, events)
}

#[tokio::test]
async fn a_quota_notice_as_the_answer_is_a_usage_limit_with_its_reset() {
    let tool = json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_1", "title": "ls", "kind": "execute", "status": "completed"}});
    for updates in [
        vec![said("step-1", &error_step(QUOTA_NOTICE))],
        // The notice can arrive in pieces, after work, or right after other text.
        vec![
            said("step-1", "I will look at the files."),
            tool,
            said(
                "step-2",
                "\n⚠ Individual quota reached. Please upgrade your ",
            ),
            said(
                "step-2",
                "subscription to increase your limits. Resets in 2h53m16s.\n",
            ),
        ],
        vec![
            said("step-1", "I will look at the files."),
            said("step-2", &error_step(QUOTA_NOTICE)),
        ],
        // The limits of the other models and of the short window.
        vec![said(
            "step-1",
            &error_step("⚠ Third-party quota reached. Resets in 2h53m16s."),
        )],
        vec![said(
            "step-1",
            &error_step("⚠ 5-hour usage limit reached. Resets in 2h53m16s."),
        )],
        // An account with an API key gets the API's error, as agy 1.6.4 wrote it.
        vec![said(
            "step-1",
            &error_step(
                "⚠ agent executor error: generating and executing: Error 429, Message: Individual quota reached. Resets in 2h53m16s., Status: RESOURCE_EXHAUSTED, Details: []",
            ),
        )],
    ] {
        let wait = 1000 * (2 * 3600 + 53 * 60 + 16);
        let earliest = goat2_engine_api::now_ms() + wait;
        let (outcome, events) = ended_normally(&updates).await;
        let latest = goat2_engine_api::now_ms() + wait;
        assert!(
            matches!(&outcome, TurnOutcome::Failed { reason } if reason.contains("quota")),
            "{updates:?}: {outcome:?}"
        );
        // The host drops a limit that comes after the end of its turn.
        let at = |wanted: fn(&EngineEvent) -> bool| events.iter().position(wanted);
        assert!(
            at(|e| matches!(e, EngineEvent::UsageLimited { .. }))
                < at(|e| matches!(e, EngineEvent::TurnFinished { .. })),
            "{events:#?}"
        );
        let limits: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::UsageLimited { reset_at, .. } => Some(reset_at.clone()),
                _ => None,
            })
            .collect();
        let [Some(reset_at)] = limits.as_slice() else {
            panic!("one limit with a reset: {events:#?}");
        };
        let reset_ms = goat2_engine_api::parse_rfc3339_ms(reset_at).unwrap();
        assert!((earliest..=latest).contains(&reset_ms), "{reset_at}");
        let signals: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::AccountSignal { signal } => Some((signal.code, signal.reset_at_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(
            signals,
            [(
                Some(goat2_engine_api::AccountErrorCode::UsageLimit),
                Some(reset_ms)
            )]
        );
    }
}

#[tokio::test]
async fn an_answer_that_quotes_the_quota_notice_stays_completed() {
    for text in [
        format!("The log ends with this line:\n\n{QUOTA_NOTICE}"),
        format!("{QUOTA_NOTICE}\n\nThat is the message agy shows when the quota ends."),
        format!("`{QUOTA_NOTICE}`"),
        "Individual quota reached. is the text to search for.".to_owned(),
        // Asked to repeat the notice, the model writes it without the lines around an error step.
        QUOTA_NOTICE.to_owned(),
        "⚠ agent executor error: Error 429, Message: Quota reached., Status: RESOURCE_EXHAUSTED"
            .to_owned(),
        // An error step that is no limit.
        error_step("⚠ Agent execution terminated due to error."),
    ] {
        let (outcome, events) = ended_normally(&[said("step-1", &text)]).await;
        assert_eq!(outcome, TurnOutcome::Done, "{text}");
        assert!(
            !events.iter().any(|e| matches!(
                e,
                EngineEvent::UsageLimited { .. } | EngineEvent::AccountSignal { .. }
            )),
            "{text}: {events:#?}"
        );
    }
}
