//! Shared ACP behavior against a live agent process: additional workspace folders, permissions of
//! a background subagent between turns, which messages count as slash commands, and account
//! signals of a failure the stop reason hid.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, ModelSelection, ProviderInstanceId, RequestKind,
    RequestOutcome, RuntimeMode, ThreadId, TurnItemBody, TurnItemStatus,
};
use goat2_engine_acp::flavor::{AgentEnv, PromptError, PromptOutcomeCheck, SubagentUpdate};
use goat2_engine_acp::items::ToolState;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    AccountErrorCode, EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput,
    EngineInputKind, Instructions, McpEndpoint, RequestAnswer, SessionSpec, TurnOutcome,
    TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};

#[path = "support/script.rs"]
mod script;
use script::write_script;

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

/// The mock agent, or any program, with the hooks these tests need.
#[derive(Default)]
struct TestFlavor {
    program: Option<PathBuf>,
    env: Vec<(String, String)>,
    /// What the outcome watch reports for a prompt answered `end_turn`.
    hidden_failure: Option<String>,
    /// [AcpFlavor::is_prompt_auth_error] reads "please sign in" as a refused sign-in.
    reads_sign_in: bool,
    /// [AcpFlavor::reads_account_failures].
    reads_failures: bool,
}

struct Reported(String);

impl PromptOutcomeCheck for Reported {
    fn check(self: Box<Self>, _response: &Value) -> Option<String> {
        Some(self.0)
    }
}

impl AcpFlavor for TestFlavor {
    fn driver(&self) -> &str {
        "acpRegistry"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::AcpRegistry {
            agent_id: "mock".into(),
        }
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let program = self.program.clone().unwrap_or_else(|| MOCK.into());
        let mut command = LaunchCommand::new(program, Vec::<String>::new());
        command.env = self.env.clone();
        Ok(command)
    }
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        let child = tool.raw_input.as_ref()?.get("child")?.as_str()?.to_owned();
        Some(SubagentUpdate {
            native_task_id: tool.tool_call_id.clone(),
            child_session_id: Some(child),
            prompt: "look around".into(),
            title: Some("scout".into()),
            model: None,
            status: match tool.status.as_deref() {
                Some("completed") => TurnItemStatus::Completed,
                _ => TurnItemStatus::Running,
            },
            result: None,
        })
    }
    fn watch_prompt_outcome(
        &self,
        _session_id: &str,
        _env: &AgentEnv,
    ) -> Option<Box<dyn PromptOutcomeCheck>> {
        let message = self.hidden_failure.clone()?;
        Some(Box::new(Reported(message)))
    }
    fn is_prompt_auth_error(&self, error: &PromptError) -> Option<String> {
        (self.reads_sign_in && error.message.contains("please sign in"))
            .then(|| "Sign in to Mock to continue.".to_owned())
    }
    fn reads_account_failures(&self) -> bool {
        self.reads_failures
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "mock-default".into(),
        options: None,
    }
}

fn spec(cwd: &Path, mode: RuntimeMode, roots: &[&Path]) -> SessionSpec {
    SessionSpec::new(
        ThreadId::new("thread-1"),
        EngineConfig {
            additional_workspace_roots: (!roots.is_empty())
                .then(|| roots.iter().map(|r| r.display().to_string()).collect()),
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("mock"),
            model_selection: selection(),
            runtime_mode: mode,
            cwd: cwd.display().to_string(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
    )
}

async fn try_start(flavor: TestFlavor, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
    AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .start(spec)
        .await
}

async fn send(handle: &EngineHandle, text: &str, mode: RuntimeMode) {
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "in-1".into(),
        text: text.into(),
        attachments: vec![],
    };
    let started = handle
        .session
        .start_turn(vec![input], &TurnSettings::new(selection(), mode))
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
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
            return (events, outcome);
        }
        events.push(event);
    }
}

fn lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

async fn wait_for_line(path: &Path) -> Value {
    let logged = async {
        loop {
            if let Some(line) = lines(path).pop() {
                return line;
            }
            // discipline-allow: test-fixed-sleep bounded poll for the agent's log line, not a fixed wait
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), logged)
        .await
        .expect("the answer is logged")
}

/// An agent that logs every line it reads and opens sessions, with these session capabilities.
fn logging_agent(dir: &Path, session_capabilities: &str) -> (PathBuf, PathBuf) {
    let log = dir.join("requests.jsonl");
    let program = dir.join("agent");
    write_script(
        &program,
        &format!(
            r#"#!/bin/sh
while IFS= read -r line; do
    printf '%s\n' "$line" >> '{log}'
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
    case "$line" in
        *'"initialize"'*) answer='{{"protocolVersion":1,"agentCapabilities":{{"loadSession":LOAD,"sessionCapabilities":{session_capabilities}}}}}' ;;
        *'"session/new"'*) answer='{{"sessionId":"s-1","modes":{{"currentModeId":"ask","availableModes":[{{"id":"ask","name":"Ask"}}]}}}}' ;;
        *) answer='{{}}' ;;
    esac
    printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$answer"
done
"#,
            log = log.display(),
        )
        .replace(
            "LOAD",
            if session_capabilities.contains("resume") {
                "false"
            } else {
                "true"
            },
        ),
    );
    (program, log)
}

/// Additional workspace folders reach the agent on every way a session opens.
#[tokio::test]
async fn additional_folders_are_sent_on_new_load_and_resume() {
    for (method, capabilities, resume) in [
        ("session/new", r#"{"additionalDirectories":{}}"#, false),
        ("session/load", r#"{"additionalDirectories":{}}"#, true),
        (
            "session/resume",
            r#"{"additionalDirectories":{},"resume":{}}"#,
            true,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let extra = dir.path().join("extra");
        std::fs::create_dir(&extra).unwrap();
        let (program, log) = logging_agent(dir.path(), capabilities);
        let mut spec = spec(dir.path(), RuntimeMode::FullAccess, &[&extra]);
        spec.resume = resume.then(|| EngineRef {
            driver: EngineDriver::AcpRegistry {
                agent_id: "mock".into(),
            },
            id: "s-0".into(),
        });
        let flavor = TestFlavor {
            program: Some(program),
            ..Default::default()
        };
        let handle = try_start(flavor, spec).await.expect("start");
        handle.session.shutdown().await;
        let opened = lines(&log)
            .into_iter()
            .find(|line| line["method"] == method)
            .unwrap_or_else(|| panic!("no {method}"));
        assert_eq!(
            opened["params"]["additionalDirectories"],
            json!([extra.display().to_string()]),
            "{method}"
        );
    }
}

/// An agent that does not advertise them must not open a session that silently lacks the folders.
#[tokio::test]
async fn additional_folders_are_refused_when_the_agent_does_not_take_them() {
    for capabilities in ["{}", r#"{"additionalDirectories":null}"#] {
        let dir = tempfile::tempdir().unwrap();
        let extra = dir.path().join("extra");
        std::fs::create_dir(&extra).unwrap();
        let (program, log) = logging_agent(dir.path(), capabilities);
        let start = |roots: &[&Path]| {
            let flavor = TestFlavor {
                program: Some(program.clone()),
                ..Default::default()
            };
            try_start(flavor, spec(dir.path(), RuntimeMode::FullAccess, roots))
        };
        let error = match start(&[&extra]).await {
            Ok(_) => panic!("the session must not open"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("additional workspace folders"), "{error}");
        assert!(
            !lines(&log).iter().any(|l| l["method"] == "session/new"),
            "no session is opened"
        );
        // Without extra folders the same agent works, and is sent no empty list.
        let handle = start(&[]).await.expect("start");
        handle.session.shutdown().await;
        let opened = lines(&log)
            .into_iter()
            .find(|line| line["method"] == "session/new")
            .unwrap();
        assert!(opened["params"].get("additionalDirectories").is_none());
    }
}

/// Auto-accept edits covers the additional folders, and nothing a link inside them leads to.
#[tokio::test]
async fn auto_accept_edits_covers_additional_folders_but_not_links_out_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let [cwd, extra, outside] = ["cwd", "extra", "outside"].map(|name| {
        let path = dir.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    });
    // The folder is granted through a link, and holds a link that leads out of it.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&extra, &link).unwrap();
    std::os::unix::fs::symlink(&outside, extra.join("escape")).unwrap();
    let edit = |id: &str, path: PathBuf| {
        json!({"request": "session/request_permission", "params": {
        "sessionId": "$SESSION",
        "toolCall": {"toolCallId": id, "title": "Edit", "kind": "edit",
            "locations": [{"path": path.display().to_string()}]},
        "options": [
            {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"}
        ]}})
    };
    let steps = dir.path().join("steps.jsonl");
    std::fs::write(
        &steps,
        [
            edit("in", extra.join("a.rs")),
            edit("out", extra.join("escape/b.rs")),
        ]
        .map(|step| step.to_string())
        .join("\n"),
    )
    .unwrap();
    let flavor = TestFlavor {
        program: Some(advertising_agent(dir.path())),
        env: vec![("GOAT_ACP_SCRIPT".into(), steps.display().to_string())],
        ..Default::default()
    };
    let mode = RuntimeMode::AutoAcceptEdits;
    let mut handle = try_start(flavor, spec(&cwd, mode.clone(), &[&link]))
        .await
        .expect("start");
    send(&handle, "go", mode).await;
    let mut asked = Vec::new();
    loop {
        match next(&mut handle).await {
            EngineEvent::RequestOpened { key, item, .. } => {
                asked.push(item);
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
    handle.session.shutdown().await;
    assert_eq!(asked.len(), 1, "only the edit that leaves the folder asks");
    assert!(format!("{asked:?}").contains("escape"), "{asked:?}");
}

/// A granted folder that is replaced by a link while the session runs does not take the grant along.
#[tokio::test]
async fn auto_accept_edits_ends_for_a_folder_replaced_by_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let [cwd, extra, outside] = ["cwd", "extra", "outside"].map(|name| {
        let path = root.join(name);
        std::fs::create_dir(&path).unwrap();
        path
    });
    let go = root.join("go");
    let edit = |id: &str| {
        json!({"request": "session/request_permission", "params": {
        "sessionId": "$SESSION",
        "toolCall": {"toolCallId": id, "title": id, "kind": "edit",
            "locations": [{"path": extra.join("a.rs").display().to_string()}]},
        "options": [
            {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"}
        ]}})
    };
    let steps = root.join("steps.jsonl");
    let body = [
        edit("before"),
        json!({"waitFor": go.display().to_string()}),
        edit("after"),
    ];
    std::fs::write(&steps, body.map(|step| step.to_string()).join("\n")).unwrap();
    let flavor = TestFlavor {
        program: Some(advertising_agent(&root)),
        env: vec![("GOAT_ACP_SCRIPT".into(), steps.display().to_string())],
        ..Default::default()
    };
    let mode = RuntimeMode::AutoAcceptEdits;
    let mut handle = try_start(flavor, spec(&cwd, mode.clone(), &[&extra]))
        .await
        .expect("start");
    send(&handle, "go", mode).await;
    // The first edit is answered without asking, and the mock echoes that answer.
    loop {
        match next(&mut handle).await {
            EngineEvent::TextDelta { text, .. } if text.contains("\"yes\"") => break,
            EngineEvent::RequestOpened { .. } => panic!("an edit in the folder asks"),
            _ => {}
        }
    }
    std::fs::remove_dir(&extra).unwrap();
    std::os::unix::fs::symlink(&outside, &extra).unwrap();
    std::fs::write(&go, "").unwrap();
    loop {
        match next(&mut handle).await {
            EngineEvent::RequestOpened { .. } => break,
            EngineEvent::TurnFinished { .. } => panic!("the edit through the link did not ask"),
            _ => {}
        }
    }
    handle.session.shutdown().await;
}

/// The mock agent, advertising that it takes additional folders.
fn advertising_agent(dir: &Path) -> PathBuf {
    let wrapper = dir.join("agent");
    write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\n'{MOCK}' | while IFS= read -r line; do printf '%s\\n' \"$line\" | sed 's/\"sessionCapabilities\":{{/\"sessionCapabilities\":{{\"additionalDirectories\":{{}}/'; done\n"
        ),
    );
    wrapper
}

/// Plays a turn that starts a background subagent and ends, then a permission request from
/// `from` while no turn runs. Returns the session, and where the agent logs the answer.
async fn ask_between_turns(dir: &Path, from: &str, subagent_ends: bool) -> (EngineHandle, PathBuf) {
    let answer = dir.join("answer.jsonl");
    let go = dir.join("go");
    let mut steps = vec![json!({"update": {
        "sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Task", "kind": "other",
        "status": "in_progress", "rawInput": {"child": "child-1"}
    }})];
    if subagent_ends {
        steps.push(json!({"update": {
            "sessionUpdate": "tool_call_update", "toolCallId": "task-1", "status": "completed"
        }}));
    }
    steps.extend([
        json!({"update": {"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "Started it."}}}),
        json!({"respond": {"stopReason": "end_turn"}}),
        json!({"waitFor": go.display().to_string()}),
        json!({"request": "session/request_permission", "silent": true,
        "log": answer.display().to_string(),
        "params": {
            "sessionId": from,
            "toolCall": {"toolCallId": "c-1", "title": "Run tests", "kind": "execute",
                "rawInput": {"command": "make test"}},
            "options": [
                {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject", "kind": "reject_once"}
            ]
        }}),
    ]);
    let script = dir.join("steps.jsonl");
    let body: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&script, body.join("\n")).unwrap();
    let flavor = TestFlavor {
        env: vec![("GOAT_ACP_SCRIPT".into(), script.display().to_string())],
        ..Default::default()
    };
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = try_start(flavor, spec(dir, mode.clone(), &[]))
        .await
        .expect("start");
    send(&handle, "go", mode).await;
    let (_, outcome) = until_finished(&mut handle).await;
    assert_eq!(outcome, TurnOutcome::Done);
    std::fs::write(&go, "").unwrap();
    (handle, answer)
}

/// A subagent that outlives its turn may ask while no turn runs: the person gets the request.
#[tokio::test]
async fn a_background_subagent_asks_the_person_between_turns() {
    for (outcome, option) in [
        (RequestOutcome::Accept, "yes"),
        (RequestOutcome::Decline, "no"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut handle, answer) = ask_between_turns(dir.path(), "child-1", false).await;
        let key = loop {
            match next(&mut handle).await {
                EngineEvent::SessionRequestOpened {
                    key,
                    kind,
                    summary,
                    item,
                    ..
                } => {
                    assert_eq!(kind, RequestKind::Approval);
                    assert!(summary.contains("make test"), "{summary}");
                    let item = item.expect("the card");
                    assert_eq!(item.status, TurnItemStatus::Waiting);
                    let TurnItemBody::ApprovalRequest { options, .. } = item.body else {
                        panic!("an approval card");
                    };
                    assert!(options.is_some_and(|options| !options.is_empty()));
                    break key;
                }
                EngineEvent::RequestOpened { .. } => panic!("no turn runs"),
                _ => {}
            }
        };
        assert!(lines(&answer).is_empty(), "nothing is answered for them");
        assert!(handle.session.has_pending_background_work());
        handle
            .session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        let logged = wait_for_line(&answer).await;
        assert!(
            logged
                .to_string()
                .contains(&format!("\"optionId\":\"{option}\"")),
            "{logged}"
        );
        handle.session.shutdown().await;
    }
}

/// Only a subagent known to be running may ask then; everything else is still cancelled.
#[tokio::test]
async fn other_requests_between_turns_are_still_cancelled() {
    for (from, subagent_ends) in [("$SESSION", false), ("stranger", false), ("child-1", true)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut handle, answer) = ask_between_turns(dir.path(), from, subagent_ends).await;
        let logged = wait_for_line(&answer).await;
        assert!(logged.to_string().contains("cancelled"), "{from}: {logged}");
        handle.session.shutdown().await;
        while let Ok(event) = handle.events.try_recv() {
            assert!(
                !matches!(event, EngineEvent::SessionRequestOpened { .. }),
                "{from}: {event:?}"
            );
        }
    }
}

/// The texts of each prompt the agent got, when the session has a preamble.
async fn prompts(messages: &[&str], env: Vec<(String, String)>) -> Vec<Vec<String>> {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut flavor = TestFlavor {
        env,
        ..Default::default()
    };
    flavor.env.push((
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        log.display().to_string(),
    ));
    let mut spec = spec(dir.path(), RuntimeMode::FullAccess, &[]);
    spec.instructions = Some(Instructions {
        append_system_prompt: None,
        first_message_preamble: Some("BRIEF".into()),
    });
    let mut handle = try_start(flavor, spec).await.expect("start");
    for message in messages {
        send(&handle, message, RuntimeMode::FullAccess).await;
        until_finished(&mut handle).await;
    }
    handle.session.shutdown().await;
    lines(&log)
        .iter()
        .filter(|line| line["method"] == "session/prompt")
        .map(|line| {
            line["params"]["prompt"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| block["text"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .collect()
}

/// Only `/name` is a command. A path or other text that starts with a slash gets the session's
/// instructions like any message.
#[tokio::test]
async fn a_leading_path_is_a_message_and_gets_the_instructions() {
    let section = "<goat_session_instructions>\nBRIEF\n</goat_session_instructions>";
    for message in [
        "/Users/sam/project/src/lib.rs fails to build",
        "/etc/hosts",
        "/ is full",
        "/2 of the tests fail",
        "/lib.rs: what is in it?",
        "//comment",
        " /review is what I ran",
    ] {
        let sent = prompts(&[message], vec![]).await;
        assert_eq!(sent, [vec![section.to_owned(), message.to_owned()]]);
    }
    for command in ["/review", "/plugin:cmd arg", "/goal\nship it", "/a_b-c"] {
        let sent = prompts(&[command, "hello"], vec![]).await;
        assert_eq!(
            sent,
            [
                vec![command.to_owned()],
                vec![section.to_owned(), "hello".to_owned()]
            ]
        );
    }
}

/// A skill the agent lists as a tagged command is shown as `$name`, and still runs as `/name`.
#[tokio::test]
async fn a_picked_tagged_skill_is_sent_as_the_agents_command() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("steps.jsonl");
    let commands = json!({"update": {"sessionUpdate": "available_commands_update", "availableCommands": [
        {"name": "deploy", "description": "Ship it (project skill)"},
        {"name": "$native", "description": "Own spelling"},
        {"name": "review", "description": "Review"}
    ]}});
    std::fs::write(&script, commands.to_string()).unwrap();
    let env = vec![("GOAT_ACP_SCRIPT".to_owned(), script.display().to_string())];
    let sent = prompts(
        &[
            "hello",
            "$deploy now",
            "$native x",
            "$review x",
            "$deployment x",
        ],
        env,
    )
    .await;
    let texts: Vec<&str> = sent.iter().map(|p| p.last().unwrap().as_str()).collect();
    assert_eq!(
        texts,
        [
            "hello",
            "/deploy now",
            "$native x",
            "$review x",
            "$deployment x"
        ]
    );
}

async fn hidden_failure(flavor: TestFlavor) -> (Vec<EngineEvent>, TurnOutcome) {
    let dir = tempfile::tempdir().unwrap();
    let mode = RuntimeMode::FullAccess;
    let mut handle = try_start(flavor, spec(dir.path(), mode.clone(), &[]))
        .await
        .expect("start");
    send(&handle, "go", mode).await;
    let result = until_finished(&mut handle).await;
    handle.session.shutdown().await;
    result
}

/// What the mock agent calls itself: its own words, which no message about the account repeats.
const AGENT_NAME: &str = "agent-named-by-itself";

fn named_agent() -> Vec<(String, String)> {
    vec![("GOAT_ACP_AGENT_NAME".into(), AGENT_NAME.into())]
}

fn account_codes(events: &[EngineEvent]) -> Vec<(Option<u16>, Option<AccountErrorCode>)> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::AccountSignal { signal } => Some((signal.http_status, signal.code)),
            _ => None,
        })
        .collect()
}

/// A used-up quota the agent answered `end_turn` for is a usage limit like any other.
#[tokio::test]
async fn a_hidden_quota_failure_reports_the_usage_limit() {
    let (events, outcome) = hidden_failure(TestFlavor {
        hidden_failure: Some("Quota exceeded, resets at 2030-01-02T03:04:05Z.".into()),
        env: named_agent(),
        ..Default::default()
    })
    .await;
    assert!(!format!("{events:?}").contains(AGENT_NAME), "{events:?}");
    assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
    let limits: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::UsageLimited { reset_at, .. } => Some(reset_at.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(limits, [Some("2030-01-02T03:04:05Z")]);
    assert_eq!(account_codes(&events).len(), 1, "{events:?}");
    assert!(account_codes(&events)[0].1.is_some());
}

/// A refused sign-in it answered `end_turn` for asks the person to sign in, whether the flavor
/// reads it or the text itself says nothing else.
#[tokio::test]
async fn a_hidden_sign_in_failure_asks_for_the_sign_in() {
    for (text, reads_sign_in) in [("please sign in again", true), ("Not logged in.", false)] {
        let (events, outcome) = hidden_failure(TestFlavor {
            hidden_failure: Some(text.into()),
            reads_sign_in,
            env: named_agent(),
            ..Default::default()
        })
        .await;
        assert!(!format!("{events:?}").contains(AGENT_NAME), "{events:?}");
        assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, EngineEvent::AuthRequired { .. }))
                .count(),
            1,
            "{text}: {events:?}"
        );
    }
}

/// What the agent wrote about a failure is cleaned like any other prompt error before it is shown.
#[tokio::test]
async fn a_hidden_failure_has_no_session_secrets() {
    let (events, outcome) = hidden_failure(TestFlavor {
        hidden_failure: Some("The model stopped, key test-token was refused.".into()),
        ..Default::default()
    })
    .await;
    let shown = format!("{outcome:?} {events:?}");
    assert!(
        shown.contains("The model stopped, key [redacted]"),
        "{shown}"
    );
    assert!(!shown.contains("test-token"), "{shown}");
}

/// Any other failure stays a failed turn and says nothing about the account, also when it only
/// quotes a refusal some tool met.
#[tokio::test]
async fn other_hidden_failures_say_nothing_about_the_account() {
    for text in [
        "The model stopped early.",
        "tool web_fetch failed: HTTP 401 Unauthorized",
    ] {
        let (events, outcome) = hidden_failure(TestFlavor {
            hidden_failure: Some(text.into()),
            ..Default::default()
        })
        .await;
        assert_eq!(
            outcome,
            TurnOutcome::Failed {
                reason: text.into()
            }
        );
        assert!(
            !events.iter().any(|event| matches!(
                event,
                EngineEvent::AuthRequired { .. }
                    | EngineEvent::UsageLimited { .. }
                    | EngineEvent::AccountSignal { .. }
            )),
            "{text}: {events:?}"
        );
    }
}

/// A turn whose `session/prompt` the agent answers with this error.
async fn prompt_error(mut flavor: TestFlavor, error: Value) -> (Vec<EngineEvent>, TurnOutcome) {
    let dir = tempfile::tempdir().unwrap();
    let steps = dir.path().join("steps.jsonl");
    std::fs::write(&steps, json!({ "error": error }).to_string()).unwrap();
    flavor.env = named_agent();
    flavor
        .env
        .push(("GOAT_ACP_SCRIPT".into(), steps.display().to_string()));
    hidden_failure(flavor).await
}

fn sign_ins(events: &[EngineEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::AuthRequired { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

fn usage_limits(events: &[EngineEvent]) -> Vec<(&str, Option<&str>)> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::UsageLimited {
                message, reset_at, ..
            } => Some((message.as_str(), reset_at.as_deref())),
            _ => None,
        })
        .collect()
}

/// A prompt an agent without its own reading refuses for the sign-in asks the person to sign in, and
/// the turn fails with the agent's own words.
#[tokio::test]
async fn a_prompt_refused_for_the_sign_in_asks_for_it() {
    for (code, message) in [
        (-32000, "Authentication required"),
        (-32000, "Authentication required: invalid_grant"),
        (401, "The request was refused"),
        (-32603, "Not logged in. Run the login command."),
        (-32603, "Not logged in. Verify your account."),
        (401, "Unauthorized: check your plan limit"),
        (-32603, "Could not refresh the session: invalid_grant"),
    ] {
        let error = json!({"code": code, "message": message});
        let (events, outcome) = prompt_error(TestFlavor::default(), error).await;
        assert_eq!(
            sign_ins(&events),
            ["Sign in to the agent to continue."],
            "{code} {message}: {events:?}"
        );
        assert!(usage_limits(&events).is_empty(), "{events:?}");
        assert_eq!(account_codes(&events).len(), 1, "{events:?}");
        assert!(!format!("{events:?}").contains(AGENT_NAME), "{events:?}");
        match outcome {
            TurnOutcome::Failed { reason } => assert!(reason.contains(message), "{reason}"),
            other => panic!("{other:?}"),
        }
    }
}

/// HTTP 429 and quota words of such an agent are a usage limit, with the reset it named. The words
/// win over ACP's sign-in code, which other servers use for any error.
#[tokio::test]
async fn a_prompt_refused_for_the_quota_reports_the_usage_limit() {
    let reset = "2030-01-02T03:04:05Z";
    for (error, reset_at) in [
        (json!({"code": 429, "message": "slow down"}), None),
        (
            json!({"code": -32603, "message": "Internal error",
                "data": {"details": format!("429 Too Many Requests, resets at {reset}")}}),
            Some(reset),
        ),
        (
            json!({"code": -32603, "message": "You exceeded your quota", "data": {"reason": "QUOTA_EXHAUSTED"}}),
            None,
        ),
        (
            json!({"code": -32000, "message": "Rate limit exceeded"}),
            None,
        ),
    ] {
        let (events, outcome) = prompt_error(TestFlavor::default(), error.clone()).await;
        let limits = usage_limits(&events);
        assert_eq!(limits.len(), 1, "{error}: {events:?}");
        assert!(
            limits[0].0.starts_with("ACP agent usage limit reached"),
            "{limits:?}"
        );
        assert_eq!(limits[0].1, reset_at, "{error}");
        assert!(sign_ins(&events).is_empty(), "{error}: {events:?}");
        assert_eq!(account_codes(&events).len(), 1, "{events:?}");
        assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
    }
}

/// A hint in the error's data does not hide what its message says.
#[tokio::test]
async fn a_hint_beside_a_refused_sign_in_does_not_hide_it() {
    let error = json!({"code": -32603, "message": "Not logged in.", "data": {"hint": "Sign in with the CLI tool"}});
    let (events, _) = prompt_error(TestFlavor::default(), error).await;
    assert_eq!(sign_ins(&events).len(), 1, "{events:?}");
}

/// Another failure, or one that repeats what a tool or an MCP server met, asks for nothing and says
/// nothing about the account, which the host would otherwise stop using.
#[tokio::test]
async fn other_prompt_errors_say_nothing_about_the_account() {
    for error in [
        json!({"code": -32603, "message": "The model stopped early."}),
        json!({"code": -32603, "message": "tool web_fetch failed: HTTP 429 Too Many Requests"}),
        json!({"code": -32603, "message": "MCP server github: invalid_grant"}),
        json!({"code": -32603, "message": "Internal error", "data": {"details": "the search tool answered: quota exceeded"}}),
        json!({"code": -32603, "message": "Internal error",
            "data": {"error": {"cause": "the search tool answered: HTTP 429 Too Many Requests"}}}),
    ] {
        let (events, outcome) = prompt_error(TestFlavor::default(), error.clone()).await;
        assert!(sign_ins(&events).is_empty(), "{error}: {events:?}");
        assert!(usage_limits(&events).is_empty(), "{error}: {events:?}");
        assert!(account_codes(&events).is_empty(), "{error}: {events:?}");
        assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
    }
    // A bare status in the data can be that of any request: it asks for no sign-in.
    let error =
        json!({"code": -32603, "message": "Internal error", "data": {"response": {"status": 401}}});
    let (events, _) = prompt_error(TestFlavor::default(), error).await;
    assert!(sign_ins(&events).is_empty(), "{events:?}");
    // Nor does a failure the stop reason hid.
    let (events, _) = hidden_failure(TestFlavor {
        hidden_failure: Some("MCP server github: invalid_grant".into()),
        ..Default::default()
    })
    .await;
    assert!(sign_ins(&events).is_empty(), "{events:?}");
    assert!(account_codes(&events).is_empty(), "{events:?}");
}

/// A flavor that knows its agent's errors is not second-guessed, for an error or a hidden failure.
#[tokio::test]
async fn a_flavor_that_reads_its_failures_has_the_last_word() {
    let flavor = || TestFlavor {
        reads_failures: true,
        ..Default::default()
    };
    for (code, message) in [
        (-32000, "Authentication required"),
        (429, "Quota exceeded"),
        (-32603, "Not logged in"),
    ] {
        let error = json!({"code": code, "message": message});
        let (events, _) = prompt_error(flavor(), error).await;
        assert!(sign_ins(&events).is_empty(), "{message}: {events:?}");
        assert!(usage_limits(&events).is_empty(), "{message}: {events:?}");
    }
    let (events, _) = hidden_failure(TestFlavor {
        hidden_failure: Some("Quota exceeded".into()),
        ..flavor()
    })
    .await;
    assert!(usage_limits(&events).is_empty(), "{events:?}");
}

/// Grok and Antigravity read their own errors: a full model or a passing 401 of Antigravity must not
/// pause the account or ask for a sign-in.
#[test]
fn grok_and_antigravity_read_their_own_failures() {
    use goat2_engine_acp::agents::{antigravity::Antigravity, grok::Grok};
    assert!(Antigravity::default().reads_account_failures());
    assert!(Grok::default().reads_account_failures());
    assert!(!TestFlavor::default().reads_account_failures());
}
