//! The Cursor factory against the offline Cursor ACP fixture (`goat2-fake-cursor-acp`): the shared ACP
//! driver with the Cursor flavor, end to end over stdio.
use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, ModelSelection, RequestOutcome, RuntimeMode,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind,
    LaunchSpec, McpEndpoint, ProviderTarget, RequestAnswer, SessionSpec, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use goat2_engine_cursor::factory::CursorFactory;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

struct Run {
    handle: EngineHandle,
    log: PathBuf,
    settings: TurnSettings,
    _dir: tempfile::TempDir,
}

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "cursor".into(),
        model: "test-model".into(),
        options: None,
    }
}

fn spec(
    dir: &tempfile::TempDir,
    log: &std::path::Path,
    scenario: &str,
    mode: RuntimeMode,
    extra: &[(&str, &str)],
    home: Option<PathBuf>,
) -> SessionSpec {
    let mut env: BTreeMap<String, String> = extra
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.insert("FAKE_CURSOR_SCENARIO".into(), scenario.into());
    env.insert("FAKE_CURSOR_LOG".into(), log.to_string_lossy().into_owned());
    SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: "cursor".into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-cursor-acp").into()),
                args: vec![],
                env,
            }),
            home,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "cursor".into(),
                model_selection: model(),
                runtime_mode: mode,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    }
}

fn factory() -> CursorFactory {
    CursorFactory::new(None).with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
        "/goat2-test/bin/goat2-acp-mcp-bridge",
        Vec::<String>::new(),
    ))
}

async fn start_with(
    scenario: &str,
    mode: RuntimeMode,
    extra: &[(&str, &str)],
    with_home: bool,
    resume: Option<EngineRef>,
) -> Result<Run, EngineError> {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let home = with_home.then(|| dir.path().join("home"));
    let spec = spec(&dir, &log, scenario, mode.clone(), extra, home).with_resume(resume);
    let handle = factory().start(spec).await?;
    Ok(Run {
        handle,
        log,
        settings: TurnSettings::new(model(), mode),
        _dir: dir,
    })
}

async fn start(scenario: &str, mode: RuntimeMode) -> Run {
    start_with(scenario, mode, &[], false, None).await.unwrap()
}

async fn send(run: &Run, text: &str) -> String {
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "i".into(),
        text: text.into(),
        attachments: vec![],
    };
    match run
        .handle
        .session
        .start_turn(vec![input], &run.settings)
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("{other:?}"),
    }
}

async fn next(run: &mut Run) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(20), run.handle.events.recv())
        .await
        .expect("event in time")
        .expect("event")
}

/// Events until the turn finishes, answering each opened request with `answer`.
async fn until_finished(
    run: &mut Run,
    answer: impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)>,
) -> (Vec<EngineEvent>, TurnOutcome) {
    let mut events = Vec::new();
    loop {
        let event = next(run).await;
        if let Some((key, reply)) = answer(&event) {
            run.handle
                .session
                .answer_request(&key, reply)
                .await
                .unwrap();
        }
        if let EngineEvent::TurnFinished { outcome, .. } = &event {
            let outcome = outcome.clone();
            events.push(event);
            return (events, outcome);
        }
        events.push(event);
    }
}

fn never(_: &EngineEvent) -> Option<(String, RequestAnswer)> {
    None
}

fn logged(run: &Run) -> Vec<Value> {
    std::fs::read_to_string(&run.log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The client's reply to the fixture's own request (id 900).
fn reply_to_fixture(run: &Run) -> Value {
    logged(run)
        .into_iter()
        .find(|line| line.get("id") == Some(&json!(900)) && line.get("method").is_none())
        .and_then(|line| line.get("result").cloned())
        .unwrap_or(Value::Null)
}

fn answer(outcome: RequestOutcome, answers: Option<Value>) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: answers.and_then(|value| value.as_object().cloned()),
    }
}

#[tokio::test]
async fn streams_text_reasoning_and_tools_then_finishes() {
    let mut run = start("", RuntimeMode::FullAccess).await;
    send(&run, "hello").await;
    let (events, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(events.iter().any(
        |e| matches!(e, EngineEvent::TextDelta { text, .. } if text.contains("hello from Cursor"))
    ));
    assert!(
        events.iter().any(
            |e| matches!(e, EngineEvent::ContentDelta { text, .. } if text.contains("thinking"))
        )
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::ItemStarted { .. }))
    );
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::AssistantMessage { .. }))));
    let lines = logged(&run);
    let launch = lines.first().cloned().unwrap_or(Value::Null);
    assert_eq!(
        launch["argv"],
        json!(["--disable-auto-update", "--trust", "acp"])
    );
    assert_eq!(
        launch["configDir"],
        Value::Null,
        "the default instance keeps the person's config"
    );
    let init = lines
        .iter()
        .find(|l| l["method"] == "initialize")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        init["params"]["clientCapabilities"]["_meta"]["parameterizedModelPicker"],
        json!(true)
    );
    assert!(lines.iter().any(|l| l["method"] == "session/new"));
}

#[tokio::test]
async fn a_private_home_gets_its_own_cursor_config_dir() {
    let mut run = start_with("", RuntimeMode::FullAccess, &[], true, None)
        .await
        .unwrap();
    send(&run, "hello").await;
    let (_, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let launch = logged(&run).first().cloned().unwrap_or(Value::Null);
    let dir = launch["configDir"].as_str().unwrap_or_default().to_owned();
    assert!(dir.ends_with("home/cursor"), "{dir}");
    assert!(std::path::Path::new(&dir).is_dir());
}

#[tokio::test]
async fn approval_required_asks_and_the_choice_reaches_cursor() {
    let mut run = start("permission", RuntimeMode::ApprovalRequired).await;
    send(&run, "read it").await;
    let (events, outcome) = until_finished(&mut run, |event| match event {
        EngineEvent::RequestOpened { key, .. } => {
            Some((key.clone(), answer(RequestOutcome::Accept, None)))
        }
        _ => None,
    })
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
    );
    assert_eq!(
        reply_to_fixture(&run)["outcome"],
        json!({"outcome": "selected", "optionId": "allow-once"})
    );
}

#[tokio::test]
async fn full_access_allows_without_asking() {
    let mut run = start("permission", RuntimeMode::FullAccess).await;
    send(&run, "read it").await;
    let (events, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
    );
    assert_eq!(
        reply_to_fixture(&run)["outcome"]["outcome"],
        json!("selected")
    );
}

#[tokio::test]
async fn ask_question_is_a_user_input_request_answered_in_cursors_envelope() {
    let mut run = start("question", RuntimeMode::FullAccess).await;
    send(&run, "ask me").await;
    let (events, outcome) = until_finished(&mut run, |event| match event {
        EngineEvent::RequestOpened { key, .. } => Some((
            key.clone(),
            answer(RequestOutcome::Answered, Some(json!({"q1": "A"}))),
        )),
        _ => None,
    })
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        events.iter().any(
            |e| matches!(e, EngineEvent::RequestOpened { summary, .. } if summary == "Which?")
        )
    );
    assert_eq!(
        reply_to_fixture(&run),
        json!({"outcome": {"outcome": "answered", "answers": [{"questionId": "q1", "selectedOptionIds": ["a"]}]}})
    );
}

#[tokio::test]
async fn create_plan_waits_for_approval_and_is_shown_as_a_plan() {
    let mut run = start("plan", RuntimeMode::FullAccess).await;
    send(&run, "plan it").await;
    let (events, outcome) = until_finished(&mut run, |event| match event {
        EngineEvent::RequestOpened { key, .. } => Some((
            key.clone(),
            answer(
                RequestOutcome::Answered,
                Some(json!({"plan-approval":"accept"})),
            ),
        )),
        _ => None,
    })
    .await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
    );
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(
        reply_to_fixture(&run),
        json!({"outcome": {"outcome": "accepted"}})
    );
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::ProposedPlan { markdown, .. } if markdown.contains("Do the work")))));
}

#[tokio::test]
async fn update_todos_becomes_a_todo_list() {
    let mut run = start("todos", RuntimeMode::FullAccess).await;
    send(&run, "track it").await;
    let (events, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::TodoList { .. }))),
        "{events:?}"
    );
}

/// cursor-agent sends `cursor/update_todos` and `cursor/task` as JSON-RPC requests (ACP SDK
/// `extMethod`, no sessionId): each is answered, and a merge lays the changed todos over the list.
#[tokio::test]
async fn todo_requests_are_answered_and_merged_into_the_todo_list() {
    let mut run = start("todo-requests", RuntimeMode::FullAccess).await;
    send(&run, "track it").await;
    let (events, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let lists: Vec<Vec<(String, String)>> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } => {
                match &item.body {
                    TurnItemBody::TodoList { steps, .. } => Some(
                        steps
                            .iter()
                            .map(|s| {
                                (
                                    s.text.clone(),
                                    serde_json::to_value(&s.status)
                                        .unwrap()
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                )
                            })
                            .collect(),
                    ),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        lists.last().map(|list| list
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<Vec<_>>()),
        Some(vec!["Read code", "Write tests", "Ship"]),
        "{lists:?}"
    );
    let answered: Vec<Value> = logged(&run)
        .into_iter()
        .filter(|l| {
            l.get("method").is_none() && [901, 902, 903].contains(&l["id"].as_i64().unwrap_or(0))
        })
        .map(|l| l["result"].clone())
        .collect();
    assert_eq!(answered, vec![json!({}), json!({}), json!({})]);
}

#[tokio::test]
async fn interrupt_cancels_a_running_prompt() {
    let mut run = start("hang", RuntimeMode::FullAccess).await;
    let turn = send(&run, "wait").await;
    loop {
        if let EngineEvent::TextDelta { text, .. } = next(&mut run).await
            && text.contains("working")
        {
            break;
        }
    }
    run.handle.session.interrupt(&turn).await.unwrap();
    let (_, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Interrupted);
    assert!(logged(&run).iter().any(|l| l["method"] == "session/cancel"));
}

#[tokio::test]
async fn a_crash_mid_turn_fails_the_turn_and_exits() {
    let mut run = start("crash", RuntimeMode::FullAccess).await;
    send(&run, "boom").await;
    let (_, outcome) = until_finished(&mut run, never).await;
    assert!(matches!(outcome, TurnOutcome::Failed { .. }), "{outcome:?}");
    loop {
        if let EngineEvent::Exited { .. } = next(&mut run).await {
            break;
        }
    }
}

#[tokio::test]
async fn a_stored_chat_is_loaded_not_recreated() {
    let resume = EngineRef {
        driver: EngineDriver::Cursor,
        id: "cursor-session".into(),
    };
    let run = start_with("", RuntimeMode::FullAccess, &[], false, Some(resume))
        .await
        .unwrap();
    let lines = logged(&run);
    assert!(
        lines
            .iter()
            .any(|l| l["method"] == "session/load" && l["params"]["sessionId"] == "cursor-session")
    );
    assert!(!lines.iter().any(|l| l["method"] == "session/new"));
}

#[tokio::test]
async fn a_grok_binary_is_refused() {
    let refused = start_with(
        "",
        RuntimeMode::FullAccess,
        &[("FAKE_CURSOR_IDENTITY", "grok")],
        false,
        None,
    )
    .await;
    match refused {
        Err(error) => assert!(error.to_string().contains("Grok Build"), "{error}"),
        Ok(_) => panic!("a Grok binary must not start as Cursor"),
    }
}

async fn probe_with(scenario: &str, extra: &[(&str, &str)]) -> goat2_engine_api::ProbeOutcome {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let target = spec(&dir, &log, scenario, RuntimeMode::FullAccess, extra, None)
        .instance
        .unwrap();
    factory()
        .probe_instance_full(&target, &goat2_engine_api::ProbeOptions::default())
        .await
        .unwrap()
}

#[tokio::test]
async fn probe_reports_version_account_and_models() {
    let outcome = probe_with("", &[]).await;
    let probe = outcome.probe;
    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("2026.12.01"));
    assert_eq!(probe.status, goat2_contracts::ServerProviderState::Ready);
    assert_eq!(
        probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(probe.auth.email.as_deref(), Some("test@example.test"));
    assert_eq!(probe.auth.can_logout, Some(true));
    let slugs: Vec<_> = probe.models.iter().map(|m| m.slug.as_str()).collect();
    assert_eq!(slugs, ["test-model", "other-model"]);
    // No API key: the CLI login's token store is never read, so usage stays as it was.
    assert_eq!(outcome.usage, goat2_engine_api::ProbeUsageUpdate::Unchanged);
}

#[tokio::test]
async fn probe_signed_out_clears_usage() {
    let outcome = probe_with("auth", &[]).await;
    assert_eq!(
        outcome.probe.status,
        goat2_contracts::ServerProviderState::Error
    );
    assert_eq!(
        outcome.probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    );
    assert!(outcome.probe.models.is_empty());
    assert_eq!(outcome.usage, goat2_engine_api::ProbeUsageUpdate::Clear);
}

#[tokio::test]
async fn probe_refuses_a_grok_binary() {
    let outcome = probe_with("", &[("FAKE_CURSOR_IDENTITY", "grok")]).await;
    assert_eq!(
        outcome.probe.status,
        goat2_contracts::ServerProviderState::Error
    );
    assert_eq!(
        outcome.probe.message.as_deref(),
        Some(goat2_engine_cursor::probe::GROK_MESSAGE)
    );
}

#[tokio::test]
async fn probe_reports_a_missing_cli() {
    let target = ProviderTarget {
        instance_id: "cursor".into(),
        launch: Some(LaunchSpec {
            binary: Some("/nonexistent/goat2-test/cursor-agent".into()),
            args: vec![],
            env: BTreeMap::new(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe = factory().probe_instance(&target).await.unwrap();
    assert!(!probe.installed);
    let message = probe.message.as_deref().unwrap();
    assert!(
        message.starts_with("Cursor CLI (cursor-agent) is not installed. Install it "),
        "{message}"
    );
    // An upgraded host lost the engine helper's bundled Cursor SDK: the probe says where to get the CLI.
    assert!(
        message.ends_with(&format!(
            "Cursor's installer: {}",
            goat2_engine_cursor::INSTALL_DOCS_URL
        )),
        "{message}"
    );
    assert_eq!(
        message.contains("Settings > Providers"),
        cfg!(unix),
        "the in-app install exists on macOS and Linux only: {message}"
    );
}

#[tokio::test]
async fn probe_and_sign_out_use_the_same_private_config_dir_as_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let home = dir.path().join("home");
    let target = spec(
        &dir,
        &log,
        "",
        RuntimeMode::FullAccess,
        &[],
        Some(home.clone()),
    )
    .instance
    .unwrap();
    let factory = factory();
    let probe = factory.probe_instance(&target).await.unwrap();
    assert_eq!(probe.status, goat2_contracts::ServerProviderState::Ready);
    factory.auth_logout(&target).await.unwrap();
    let expected = home.join("cursor").to_string_lossy().into_owned();
    let lines: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    for command in ["--version", "status", "--list-models", "logout"] {
        let line = lines
            .iter()
            .find(|line| {
                line["argv"]
                    .as_array()
                    .is_some_and(|argv| argv.iter().any(|a| a == command))
            })
            .unwrap_or_else(|| panic!("{command} did not run"));
        assert_eq!(line["configDir"], json!(expected), "{command}");
    }
}

/// Node Exit EH-1: the native driver keeps the helper's Plan mode. The factory offers it, a Plan
/// turn selects the agent's advertised `plan` session mode, and the next default turn goes back
/// to `agent`.
#[tokio::test]
async fn plan_mode_is_offered_and_selects_cursors_plan_session_mode_per_turn() {
    let probe: goat2_contracts::ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "2026.12.01",
        "status": "ready",
        "auth": {"status": "authenticated"},
        "models": [],
        "checkedAt": "2026-12-11T00:00:00Z",
    }))
    .unwrap();
    assert!(factory().supports_plan_mode(&probe));

    let mut run = start("", RuntimeMode::FullAccess).await;
    let default_settings = run.settings.clone();
    run.settings = default_settings
        .clone()
        .with_interaction_mode(goat2_contracts::ProviderInteractionMode::Plan);
    send(&run, "plan it").await;
    assert_eq!(until_finished(&mut run, never).await.1, TurnOutcome::Done);
    run.settings = default_settings;
    send(&run, "now do it").await;
    assert_eq!(until_finished(&mut run, never).await.1, TurnOutcome::Done);
    let modes: Vec<String> = logged(&run)
        .into_iter()
        .filter(|line| line["method"] == "session/set_mode")
        .filter_map(|line| line["params"]["modeId"].as_str().map(str::to_owned))
        .collect();
    let plan = modes.iter().position(|mode| mode == "plan");
    assert!(
        plan.is_some(),
        "no Plan session mode was selected: {modes:?}"
    );
    assert!(
        modes[plan.unwrap()..].iter().any(|mode| mode == "agent"),
        "the default turn did not leave Plan mode: {modes:?}"
    );
}

#[tokio::test]
async fn plan_interaction_selects_advertised_ask_mode() {
    let mut run = start("ask-mode", RuntimeMode::FullAccess).await;
    run.settings.interaction_mode = goat2_contracts::ProviderInteractionMode::Plan;
    send(&run, "plan it").await;
    let (_, outcome) = until_finished(&mut run, never).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        logged(&run)
            .iter()
            .any(|line| line["method"] == "session/set_mode" && line["params"]["modeId"] == "ask")
    );
}

#[tokio::test]
async fn plan_rejection_and_dismissal_reach_the_agent() {
    for (outcome, answers, expected) in [
        (
            RequestOutcome::Answered,
            Some(json!({"plan-approval":"reject"})),
            "rejected",
        ),
        (RequestOutcome::Cancel, None, "cancelled"),
    ] {
        let mut run = start("plan", RuntimeMode::FullAccess).await;
        send(&run, "plan it").await;
        let (_, turn) = until_finished(&mut run, |event| match event {
            EngineEvent::RequestOpened { key, .. } => {
                Some((key.clone(), answer(outcome.clone(), answers.clone())))
            }
            _ => None,
        })
        .await;
        assert_eq!(turn, TurnOutcome::Done);
        assert_eq!(
            reply_to_fixture(&run),
            json!({"outcome":{"outcome":expected}})
        );
    }
}

#[tokio::test]
async fn plan_interaction_selects_plan_then_returns_to_agent() {
    let mut run = start("", RuntimeMode::FullAccess).await;
    run.settings.interaction_mode = goat2_contracts::ProviderInteractionMode::Plan;
    send(&run, "plan it").await;
    assert_eq!(until_finished(&mut run, never).await.1, TurnOutcome::Done);
    run.settings.interaction_mode = goat2_contracts::ProviderInteractionMode::Default;
    send(&run, "do it").await;
    assert_eq!(until_finished(&mut run, never).await.1, TurnOutcome::Done);
    let writes: Vec<Value> = logged(&run)
        .into_iter()
        .filter(|line| line["method"] == "session/set_mode")
        .map(|line| line["params"]["modeId"].clone())
        .collect();
    assert_eq!(writes, vec![json!("plan"), json!("agent")]);
}

#[cfg(unix)]
#[path = "acp/path_shims.rs"]
mod path_shims;
