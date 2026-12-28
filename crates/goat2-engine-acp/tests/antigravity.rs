//! Antigravity flavor against the offline ACP mock (`GOAT_ACP_ANTIGRAVITY=1` profile, ported from
//! v1 `apps/server/scripts/acp-mock-agent.ts`). Each test pins one v1 behaviour; the v1 source is
//! named on the test.
use goat2_contracts::{
    ChatAttachment, ChatAttachmentType, EngineConfig, ModelSelection, ProviderOptionSelection,
    ProviderOptionSelectionValue, RequestKind, RequestOutcome, RuntimeMode, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_acp::agents::antigravity::Antigravity;
use goat2_engine_acp::agents::antigravity_auth::{
    ANTIGRAVITY_AUTH_BROWSER_MARKER, ANTIGRAVITY_AUTH_STDOUT_PREFIX,
    ANTIGRAVITY_HARNESS_FAILURE_MESSAGE, ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE,
    AntigravityAuthConfig, AntigravityAuthMethod,
};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, Instructions, LaunchSpec, McpEndpoint,
    RequestAnswer, SessionSpec, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";

struct Run {
    handle: EngineHandle,
    log: PathBuf,
    _dir: tempfile::TempDir,
}

fn selection(model: &str, options: Option<Vec<ProviderOptionSelection>>) -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: model.into(),
        options,
    }
}

fn spec(
    cwd: &Path,
    log: &Path,
    mode: RuntimeMode,
    model: &ModelSelection,
    env: &[(&str, &str)],
    instructions: Option<Instructions>,
) -> SessionSpec {
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    vars.insert(
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        log.to_string_lossy().into_owned(),
    );
    SessionSpec {
        instructions,
        instance: Some(goat2_engine_api::ProviderTarget {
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
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "agent".into(),
                model_selection: model.clone(),
                runtime_mode: mode,
                cwd: cwd.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    }
}

async fn start_with(
    flavor: Arc<dyn AcpFlavor>,
    mode: RuntimeMode,
    model: &ModelSelection,
    env: &[(&str, &str)],
    instructions: Option<Instructions>,
    resolver: Option<goat2_engine_acp::AttachmentResolver>,
) -> Result<Run, goat2_engine_api::EngineError> {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let mut factory = AcpEngineFactory::new(flavor).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    if let Some(resolver) = resolver {
        factory = factory.with_attachment_resolver(resolver);
    }
    let handle = factory
        .start(spec(&cwd, &log, mode, model, env, instructions))
        .await?;
    Ok(Run {
        handle,
        log,
        _dir: dir,
    })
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

/// Run one turn, answering each opened request with `answer`; every event until it finishes.
async fn turn(
    run: &mut Run,
    inputs: Vec<EngineInput>,
    mode: RuntimeMode,
    model: &ModelSelection,
    answer: impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)>,
) -> (Vec<EngineEvent>, TurnOutcome) {
    let started = run
        .handle
        .session
        .start_turn(inputs, &TurnSettings::new(model.clone(), mode))
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let event = run.handle.events.recv().await.expect("event");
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
                break outcome;
            }
            events.push(event);
        }
    })
    .await
    .expect("turn finishes");
    (events, outcome)
}

fn answer_text(events: &[EngineEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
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

fn read_log(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn logged(log: &[Value], method: &str) -> Vec<Value> {
    log.iter()
        .filter(|m| m["method"] == method)
        .map(|m| m["params"].clone())
        .collect()
}

/// The `session/set_config_option` writes, as `(configId, value)`.
fn config_writes(log: &[Value]) -> Vec<(String, Value)> {
    logged(log, "session/set_config_option")
        .into_iter()
        .map(|p| {
            (
                p["configId"].as_str().unwrap().to_owned(),
                p["value"].clone(),
            )
        })
        .collect()
}

fn answered(
    key: &str,
    outcome: RequestOutcome,
    answers: Option<Value>,
) -> Option<(String, RequestAnswer)> {
    Some((
        key.to_owned(),
        RequestAnswer {
            outcome,
            text: None,
            answers: answers.map(|a| a.as_object().unwrap().clone()),
        },
    ))
}

const LOGIN_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth?client_id=x&response_type=code&state=s1&redirect_uri=http%3A%2F%2F127.0.0.1%3A43123%2F";

/// The sign-in link reaches the host only through AuthRequired; nothing the host logs carries it
/// (the lane's `url_elicitation_hands_the_link_over_without_logging_it` rule).
fn assert_link_only_in_auth_required(events: &[EngineEvent]) {
    for event in events {
        if matches!(event, EngineEvent::AuthRequired { .. }) {
            continue;
        }
        let shown = format!("{event:?}");
        assert!(
            !shown.contains("accounts.google.com") && !shown.contains("state=s1"),
            "link leaked into {event:?}"
        );
    }
}

fn low() -> ModelSelection {
    selection("gemini-test-low", None)
}

async fn start(env: &[(&str, &str)], mode: RuntimeMode) -> Run {
    start_with(
        Arc::new(Antigravity::default()),
        mode,
        &low(),
        &[&[("GOAT_ACP_ANTIGRAVITY", "1")], env].concat(),
        None,
        None,
    )
    .await
    .expect("start")
}

async fn simple_turn(run: &mut Run, mode: RuntimeMode) -> (Vec<EngineEvent>, TurnOutcome) {
    turn(run, input("go"), mode, &low(), |_| None).await
}

/// v1 antigravityAuthSupport.ts:628-692: the ACP server's sign-in link on stdout becomes a sign-in
/// request with the URL, and the session still opens.
#[tokio::test]
async fn login_link_on_stdout_asks_the_person_to_sign_in() {
    let line = format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{LOGIN_URL}");
    let mut run = start(
        &[("GOAT_ACP_STDOUT_LINE", &line)],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (events, outcome) = simple_turn(&mut run, RuntimeMode::ApprovalRequired).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let mut all = Vec::new();
    while let Ok(event) = run.handle.events.try_recv() {
        all.push(event);
    }
    all.extend(events);
    assert!(
        all.iter().any(
            |e| matches!(e, EngineEvent::AuthRequired { url: Some(url), .. } if url == LOGIN_URL)
        ),
        "{all:?}"
    );
    assert_link_only_in_auth_required(&all);
    run.handle.session.shutdown().await;
}

/// v1 antigravityAuthSupport.ts:640-647: a sign-in link that is not Google's loopback page ends the
/// connection instead of being shown.
#[tokio::test]
async fn invalid_login_link_ends_the_connection() {
    let line =
        format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}https://evil.example/o/oauth2/v2/auth?state=s");
    let result = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_STDOUT_LINE", &line),
        ],
        None,
        None,
    )
    .await;
    let Err(error) = result else {
        panic!("the session must not open");
    };
    assert!(
        error
            .to_string()
            .contains("Antigravity returned an invalid Google sign-in URL."),
        "{error}"
    );
}

/// v1 antigravityAuthSupport.ts:718-733: the browser helper's marker on stderr carries the URL
/// Python tried to open.
#[tokio::test]
async fn browser_helper_link_on_stderr_asks_to_sign_in() {
    let line = format!("{ANTIGRAVITY_AUTH_BROWSER_MARKER}\"{LOGIN_URL}\"");
    let mut run = start(
        &[("GOAT_ACP_STDERR_LINE", &line)],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (events, _) = simple_turn(&mut run, RuntimeMode::ApprovalRequired).await;
    let mut all = Vec::new();
    while let Ok(event) = run.handle.events.try_recv() {
        all.push(event);
    }
    all.extend(events);
    assert!(all.iter().any(
        |e| matches!(e, EngineEvent::AuthRequired { url: Some(url), .. } if url == LOGIN_URL)
    ));
    assert_link_only_in_auth_required(&all);
    run.handle.session.shutdown().await;
}

/// v1 antigravityAuthSupport.ts:694-717 + acpMockHarnessFailure.ts: the harness's "Agent run
/// failed" log fails the turn (it would otherwise wait forever) and ends the process.
#[tokio::test]
async fn harness_failure_on_stderr_fails_the_turn() {
    let mut run = start(
        &[("GOAT_ACP_ANTIGRAVITY_HARNESS_FAILURE", "pending")],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (_, outcome) = simple_turn(&mut run, RuntimeMode::ApprovalRequired).await;
    assert_eq!(
        outcome,
        TurnOutcome::Failed {
            reason: ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.into()
        }
    );
    let exited = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::Exited { reason } = run.handle.events.recv().await.expect("event") {
                break reason;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(exited, ANTIGRAVITY_HARNESS_FAILURE_MESSAGE);
}

/// v1 antigravityAuthSupport.ts:171-181 (isAntigravitySignInRequiredError): the 1.5 CLI's
/// "No browser is available here" on authenticate means the person must sign in in Settings.
#[tokio::test]
async fn no_browser_authenticate_error_means_sign_in() {
    let result = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_AUTH_ERROR", "no-browser"),
        ],
        None,
        None,
    )
    .await;
    let Err(error) = result else {
        panic!("the session must not open");
    };
    assert_eq!(
        error,
        goat2_engine_api::EngineError::StartFailed(ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE.into())
    );
}

/// v1 AntigravityAcpSupport.ts:157 + antigravityAuthSupport.ts:217-223: the configured method is
/// authenticated eagerly and the API key reaches the agent only through its environment.
#[tokio::test]
async fn api_key_method_authenticates_with_its_credential() {
    let flavor = Antigravity {
        auth: AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "test-key".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let run = start_with(
        Arc::new(flavor),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
        None,
    )
    .await
    .expect("the mock takes gemini-api-key only with GEMINI_API_KEY set");
    let log = read_log(&run.log);
    assert_eq!(
        logged(&log, "authenticate")[0]["methodId"],
        "gemini-api-key"
    );
    assert!(
        !std::fs::read_to_string(&run.log)
            .unwrap()
            .contains("test-key")
    );
    run.handle.session.shutdown().await;

    let missing = Antigravity {
        auth: AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            ..Default::default()
        },
        ..Default::default()
    };
    let error = start_with(
        Arc::new(missing),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
        None,
    )
    .await
    .err()
    .unwrap();
    assert!(
        error.to_string().contains("Enter a Gemini API key"),
        "{error}"
    );
}

/// v1 AntigravityAcpSupport.ts:189-200 + AcpSessionRuntime.ts:2068-2098: each runtime mode writes
/// the harness's permission mode through its `mode` option (AntigravityModePolicy.test.ts).
#[tokio::test]
async fn runtime_modes_write_permission_modes() {
    let mut run = start(&[], RuntimeMode::FullAccess).await;
    simple_turn(&mut run, RuntimeMode::AutoAcceptEdits).await;
    simple_turn(&mut run, RuntimeMode::ApprovalRequired).await;
    let writes = config_writes(&read_log(&run.log));
    assert_eq!(
        writes,
        [
            ("mode".to_owned(), json!("yolo")),
            ("mode".to_owned(), json!("auto_edit")),
            ("mode".to_owned(), json!("default"))
        ]
    );
    run.handle.session.shutdown().await;
}

/// v1 AntigravityAcpSupport.ts:311-354 + adapter.ts:6037-6113 + acpMockAntigravityThoughtLevel.ts:
/// a model change resets the thinking level, so the selection's level is written again after the
/// model, against the options the model write returned.
#[tokio::test]
async fn model_change_writes_model_then_thinking_level() {
    let mut run = start(
        &[("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1")],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let high = selection(
        "gemini-test-high",
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("low".into()),
        }]),
    );
    turn(
        &mut run,
        input("go"),
        RuntimeMode::ApprovalRequired,
        &high,
        |_| None,
    )
    .await;
    // Extra Low is not offered for the high model: skipped, not failed.
    let xhigh = selection(
        "gemini-test-high",
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("xhigh".into()),
        }]),
    );
    let (_, outcome) = turn(
        &mut run,
        input("again"),
        RuntimeMode::ApprovalRequired,
        &xhigh,
        |_| None,
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let unavailable = run
        .handle
        .session
        .start_turn(
            input("x"),
            &TurnSettings::new(
                selection("gemini-unknown", None),
                RuntimeMode::ApprovalRequired,
            ),
        )
        .await;
    assert!(
        matches!(&unavailable, TurnStartResult::Declined { reason } if reason == "Antigravity model 'gemini-unknown' is unavailable for this Google account. Select an available model."),
        "{unavailable:?}"
    );
    let writes = config_writes(&read_log(&run.log));
    assert_eq!(
        writes,
        [
            ("model".to_owned(), json!("gemini-test-high")),
            ("thought_level".to_owned(), json!("low")),
        ]
    );
    run.handle.session.shutdown().await;
}

/// v1 AntigravityProtocol.ts:241-288 + adapter.ts:5128-5147: an `interaction_` permission request
/// is a question held for the person; the chosen option answers it.
#[tokio::test]
async fn interaction_permission_is_a_question() {
    let mut run = start(
        &[("GOAT_ACP_ANTIGRAVITY_INTERACTION", "1")],
        RuntimeMode::FullAccess,
    )
    .await;
    let (events, outcome) = turn(
        &mut run,
        input("go"),
        RuntimeMode::FullAccess,
        &low(),
        |event| match event {
            EngineEvent::RequestOpened {
                key,
                kind,
                item,
                summary,
                ..
            } => {
                assert_eq!(*kind, RequestKind::Question);
                assert_eq!(summary, "Which file should I edit?");
                let Some(TurnItemBody::UserInputRequest {
                    questions,
                    restart_message_eligible,
                    ..
                }) = item.as_ref().map(|i| i.body.clone())
                else {
                    panic!("question item");
                };
                assert_eq!(restart_message_eligible, Some(true));
                assert_eq!(questions[0].id, "interaction_1");
                assert_eq!(questions[0].options[1].label, "src/b.rs");
                answered(
                    key,
                    RequestOutcome::Answered,
                    Some(json!({"interaction_1": "src/b.rs"})),
                )
            }
            _ => None,
        },
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        answer_text(&events).contains(r#"interaction: {"outcome":"selected","optionId":"opt-b"}"#),
        "{}",
        answer_text(&events)
    );
    run.handle.session.shutdown().await;
}

#[tokio::test]
async fn interaction_permission_from_a_native_subagent_is_not_restart_eligible() {
    let mut run = start(
        &[
            ("GOAT_ACP_ANTIGRAVITY_INTERACTION", "1"),
            ("GOAT_ACP_ANTIGRAVITY_INTERACTION_SESSION", "native-child"),
        ],
        RuntimeMode::FullAccess,
    )
    .await;
    let (_events, outcome) = turn(
        &mut run,
        input("go"),
        RuntimeMode::FullAccess,
        &low(),
        |event| match event {
            EngineEvent::RequestOpened { key, item, .. } => {
                let Some(TurnItemBody::UserInputRequest {
                    restart_message_eligible,
                    ..
                }) = item.as_ref().map(|i| &i.body)
                else {
                    panic!("question item");
                };
                assert_eq!(*restart_message_eligible, None);
                answered(
                    key,
                    RequestOutcome::Answered,
                    Some(json!({"interaction_1": "src/b.rs"})),
                )
            }
            _ => None,
        },
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    run.handle.session.shutdown().await;
}

/// v1 AntigravityAcpSupport.ts:213-248: GOAT's own MCP tools run without asking in the automatic
/// modes, where another `other` call asks.
#[tokio::test]
async fn goat_mcp_tools_are_approved_in_automatic_modes() {
    let mode = RuntimeMode::AutoAcceptEdits;
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_GOAT_MCP", "1")], mode.clone()).await;
    let (events, outcome) = turn(&mut run, input("go"), mode, &low(), |event| {
        assert!(
            !matches!(event, EngineEvent::RequestOpened { .. }),
            "{event:?}"
        );
        None
    })
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        answer_text(&events).contains(r#"goat mcp: {"outcome":"selected","optionId":"once"}"#),
        "{}",
        answer_text(&events)
    );
    run.handle.session.shutdown().await;
}

/// v1 AntigravityDriver.ts:441-450 + AntigravityAcpSupport.ts:202-211: the `agy` CLI has no
/// `yolo`/`auto_edit` (and maybe no `auto`): its runtime takes them as `default`, where the
/// harness would refuse an unlisted mode (AcpSessionRuntime.ts:1023-1075).
#[tokio::test]
async fn agy_cli_maps_permission_modes_onto_its_own() {
    use goat2_engine_acp::agents::antigravity::{AntigravityInstallation, AntigravityLaunch};
    use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
    let profile_dir = tempfile::tempdir().unwrap();
    let cli = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: Some("1.5.1".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(profile_dir.path(), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let mut run = start_with(
        Arc::new(cli),
        RuntimeMode::Auto,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_INITIAL_MODE", "yolo"),
        ],
        None,
        None,
    )
    .await
    .expect("auto falls back to default on the CLI");
    simple_turn(&mut run, RuntimeMode::Auto).await;
    assert_eq!(
        config_writes(&read_log(&run.log)),
        [("mode".to_owned(), json!("default"))]
    );
    run.handle.session.shutdown().await;

    let harness = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::Auto,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
        None,
    )
    .await;
    assert_eq!(
        harness.err().unwrap(),
        goat2_engine_api::EngineError::StartFailed(
            "Invalid value \"auto\" for session config option \"mode\": expected one of default, auto_edit, yolo".into()
        )
    );
}

/// v1 runtimeIncompatibility (AntigravityDriver.ts:346-371): a resolved runtime that reports a
/// version before 1.5.1 serves only allowlisted editors and is refused at the handshake.
#[tokio::test]
async fn runtime_before_open_model_access_is_refused() {
    use goat2_engine_acp::agents::antigravity::{AntigravityInstallation, AntigravityLaunch};
    use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
    let profile_dir = tempfile::tempdir().unwrap();
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "/opt/agy/bin/agy".into(),
                harness_path: None,
                version: None,
                managed: false,
            },
            profile: AntigravityProfile::new(profile_dir.path(), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let error = start_with(
        Arc::new(flavor),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_AGENT_VERSION", "1.5.0"),
        ],
        None,
        None,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        error,
        goat2_engine_api::EngineError::StartFailed(
            "Antigravity 1.5.0 only serves allowlisted editors, not GOAT. Update the Antigravity executable at /opt/agy/bin/agy to 1.5.1 or newer, then retry.".into()
        )
    );
}

/// v1 AntigravityProtocol.ts:148-195: Antigravity's choices, with the Allow Always security warning;
/// "for this thread" picks `allow_always`.
#[tokio::test]
async fn shell_approval_shows_the_security_warning() {
    let mut run = start(
        &[("GOAT_ACP_ANTIGRAVITY_SECURITY_WARNING", "1")],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (events, outcome) = turn(
        &mut run,
        input("go"),
        RuntimeMode::ApprovalRequired,
        &low(),
        |event| match event {
            EngineEvent::RequestOpened {
                key, kind, item, ..
            } => {
                assert_eq!(*kind, RequestKind::Approval);
                let Some(TurnItemBody::ApprovalRequest {
                    options: Some(options),
                    ..
                }) = item.as_ref().map(|i| i.body.clone())
                else {
                    panic!("approval item");
                };
                let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
                assert_eq!(
                    labels,
                    ["Allow once", "Allow for this thread", "Deny", "Cancel"]
                );
                assert_eq!(
                    options[1].warning.as_deref(),
                    Some("Allows any npm command in this conversation.")
                );
                answered(key, RequestOutcome::AcceptForSession, None)
            }
            _ => None,
        },
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains(r#"shell: {"outcome":"selected","optionId":"always"}"#));
    run.handle.session.shutdown().await;
}

/// v1 AntigravityProtocol.ts:763-790: agy's `update_steps` checklist becomes the turn's plan.
#[tokio::test]
async fn update_steps_become_the_plan() {
    // The prompt stalls after the checklist (no later plan from the shared mock replaces it).
    let mut run = start(
        &[
            ("GOAT_ACP_ANTIGRAVITY_UPDATE_STEPS", "1"),
            ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
        ],
        RuntimeMode::FullAccess,
    )
    .await;
    run.handle
        .session
        .start_turn(
            input("go"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    let turn_id = loop {
        if let EngineEvent::TextDelta { turn_id, .. } = run.handle.events.recv().await.unwrap() {
            break turn_id;
        }
    };
    run.handle.session.interrupt(&turn_id).await.unwrap();
    let mut steps = None;
    let mut tools = Vec::new();
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_secs(10), run.handle.events.recv()).await
    {
        if let EngineEvent::ItemCompleted { item, .. } = &event {
            match &item.body {
                TurnItemBody::TodoList { steps: s, .. } => {
                    steps = Some(s.iter().map(|s| s.text.clone()).collect::<Vec<_>>());
                }
                TurnItemBody::DynamicTool { tool_name, .. } => tools.push(tool_name.clone()),
                _ => {}
            }
        }
        if matches!(event, EngineEvent::TurnFinished { .. }) {
            break;
        }
    }
    assert_eq!(steps.unwrap(), ["Read the code", "Fix it"]);
    // The update_steps call itself is not a tool row.
    assert!(
        !tools.contains(&Some("Run update_steps".to_owned())),
        "{tools:?}"
    );
    run.handle.session.shutdown().await;
}

/// v1 AntigravityClientFiles.ts:78-133 + AntigravityProtocol.ts:418-480: GOAT serves
/// `fs/read_text_file` inside the thread's folder, and the read it served is reported done even
/// though the agent fails the call with an unrelated step error.
#[tokio::test]
async fn served_client_read_completes_its_call() {
    let dir = tempfile::tempdir().unwrap();
    // Placeholder path: the real one is inside the run's folder, created below.
    let mut run = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::FullAccess,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            (
                "GOAT_ACP_ANTIGRAVITY_CLIENT_READ",
                &dir.path().join("x").to_string_lossy(),
            ),
        ],
        None,
        None,
    )
    .await
    .unwrap();
    // Outside the thread's folder: refused, and the failure stands.
    std::fs::write(dir.path().join("x"), "a\nb").unwrap();
    let (events, _) = simple_turn(&mut run, RuntimeMode::FullAccess).await;
    assert!(
        answer_text(&events).contains("is outside the session workspace"),
        "{}",
        answer_text(&events)
    );
    assert!(
        completed(&events)
            .iter()
            .any(|i| i.status == TurnItemStatus::Failed)
    );
    run.handle.session.shutdown().await;

    // Inside the attachments folder: served.
    let attachments = tempfile::tempdir().unwrap();
    let file = attachments.path().join("notes.txt");
    std::fs::write(&file, "one\ntwo\nthree").unwrap();
    let flavor = Antigravity {
        attachments_dir: Some(attachments.path().to_path_buf()),
        ..Default::default()
    };
    let mut run = start_with(
        Arc::new(flavor),
        RuntimeMode::FullAccess,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_CLIENT_READ", &file.to_string_lossy()),
        ],
        None,
        None,
    )
    .await
    .unwrap();
    let (events, outcome) = simple_turn(&mut run, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        answer_text(&events).contains(r#"read: {"content":"two"}"#),
        "{}",
        answer_text(&events)
    );
    assert!(
        completed(&events)
            .iter()
            .all(|i| i.status != TurnItemStatus::Failed)
    );
    let init = logged(&read_log(&run.log), "initialize");
    assert_eq!(init[0]["clientCapabilities"]["fs"]["readTextFile"], true);
    assert_eq!(init[0]["clientCapabilities"]["fs"]["writeTextFile"], false);
    run.handle.session.shutdown().await;
}

/// v1 AntigravityProtocol.ts:620-688: agy's `CommandLine` is the command GOAT shows.
#[tokio::test]
async fn command_line_is_the_command() {
    let mut run = start(
        &[("GOAT_ACP_ANTIGRAVITY_COMMAND", "1")],
        RuntimeMode::FullAccess,
    )
    .await;
    let (events, _) = simple_turn(&mut run, RuntimeMode::FullAccess).await;
    assert!(completed(&events).iter().any(|i| matches!(&i.body, TurnItemBody::CommandExecution { input, exit_code: Some(0), .. } if input == "cargo test")), "{:?}", completed(&events));
    run.handle.session.shutdown().await;
}

/// v1 extractAntigravitySubagentUpdate (AntigravityAdapterV2.ts:113-141): an `invoke_subagent`
/// call is child work titled by its role; a failed one carries its output as the subagent's
/// result (v1 adapter.ts:1999-2008: a failed child's result explains the failure and is not
/// reported as the child's reply).
#[tokio::test]
async fn invoke_subagent_reports_child_progress() {
    let mut run = start(
        &[("GOAT_ACP_ANTIGRAVITY_SUBAGENT", "1")],
        RuntimeMode::FullAccess,
    )
    .await;
    let (events, _) = simple_turn(&mut run, RuntimeMode::FullAccess).await;
    let updates: Vec<(TurnItemStatus, Option<String>, Option<String>)> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                title,
                progress,
                ..
            } if subagent_id == "agent-1" => {
                Some((status.clone(), title.clone(), progress.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        updates,
        [
            (TurnItemStatus::Running, Some("reviewer".into()), None),
            (TurnItemStatus::Failed, Some("reviewer".into()), None),
        ]
    );
    let subagents: Vec<(TurnItemStatus, String, Option<String>)> = completed(&events)
        .into_iter()
        .filter_map(|item| match item.body {
            TurnItemBody::Subagent {
                subagent_id,
                prompt,
                result,
                ..
            } if subagent_id == "agent-1" => Some((item.status, prompt, result)),
            _ => None,
        })
        .collect();
    assert_eq!(
        subagents,
        [(
            TurnItemStatus::Failed,
            "Check the diff".to_owned(),
            Some("child crashed".into())
        )]
    );
    run.handle.session.shutdown().await;
}

/// v1 AntigravityAcpSupport.ts:118-145: GOAT's instructions go in `_meta.antigravity.systemPrompt`
/// when the runtime advertises it, not in front of the first prompt.
#[tokio::test]
async fn instructions_ride_in_session_meta() {
    let mut run = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_APPEND", "1"),
        ],
        Some(Instructions {
            append_system_prompt: Some("You are GOAT.".into()),
            first_message_preamble: None,
        }),
        None,
    )
    .await
    .unwrap();
    simple_turn(&mut run, RuntimeMode::ApprovalRequired).await;
    let log = read_log(&run.log);
    assert_eq!(
        logged(&log, "session/new")[0]["_meta"]["antigravity"]["systemPrompt"]["append"],
        "You are GOAT."
    );
    assert!(
        !logged(&log, "session/prompt")[0]
            .to_string()
            .contains("You are GOAT.")
    );
    run.handle.session.shutdown().await;
}

/// v1 buildAntigravityPrompt (AntigravityAcpSupport.ts:445-597): images inline, text files as
/// embedded resources, PDFs as links, GIF path-only.
#[tokio::test]
async fn attachments_follow_antigravitys_rules() {
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    std::fs::write(root.join("a.png"), [1u8, 2, 3]).unwrap();
    std::fs::write(root.join("notes.md"), "# notes").unwrap();
    std::fs::write(root.join("doc.pdf"), b"%PDF-1").unwrap();
    std::fs::write(root.join("a.gif"), b"GIF8").unwrap();
    let resolver: goat2_engine_acp::AttachmentResolver =
        Arc::new(move |_, a: &ChatAttachment| Some(root.join(&a.name)));
    let mut run = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
        Some(resolver),
    )
    .await
    .unwrap();
    let attachment = |kind, name: &str, mime: &str| ChatAttachment {
        kind,
        id: name.into(),
        name: name.into(),
        mime_type: mime.into(),
        size_bytes: 1,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let inputs = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "i".into(),
        text: "look".into(),
        attachments: vec![
            attachment(ChatAttachmentType::Image, "a.png", "image/png"),
            attachment(ChatAttachmentType::File, "notes.md", "text/markdown"),
            attachment(ChatAttachmentType::File, "doc.pdf", "application/pdf"),
            attachment(ChatAttachmentType::Image, "a.gif", "image/gif"),
        ],
    }];
    let (_, outcome) = turn(
        &mut run,
        inputs,
        RuntimeMode::ApprovalRequired,
        &low(),
        |_| None,
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let prompt = &logged(&read_log(&run.log), "session/prompt")[0]["prompt"];
    let kinds: Vec<&str> = prompt
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "image", "resource", "resource_link"]);
    assert_eq!(prompt[2]["resource"]["text"], "# notes");
    assert!(prompt[0]["text"].as_str().unwrap().contains("a.gif"));
    run.handle.session.shutdown().await;
}

/// v1 AcpSessionRuntime.ts:1510-1555 + antigravityAuthSupport.ts:174-181: a session that still
/// needs sign-in re-authenticates with the configured method, then asks the person to sign in.
#[tokio::test]
async fn session_auth_required_retries_the_configured_method_then_asks_to_sign_in() {
    let flavor = Antigravity {
        auth: AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "k".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let error = start_with(
        Arc::new(flavor),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH", "always"),
        ],
        None,
        None,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        error,
        goat2_engine_api::EngineError::StartFailed(ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE.into())
    );
}

/// v1 antigravitySteersWithPrompt (AntigravityAcpSupport.ts:102-110): `agy acp` 1.5 takes a
/// mid-turn prompt as a steer; the 1.4 harness queues it, so GOAT interrupts and restarts.
#[tokio::test]
async fn respawned_session_uses_its_own_negotiated_steering_capability() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let factory = AcpEngineFactory::new(Arc::new(Antigravity::default())).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    for (version, expected) in [("1.5.0", true), ("1.4.5", false)] {
        let env = [
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_AGENT_VERSION", version),
            ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
        ];
        let handle = factory
            .start(spec(
                &cwd,
                &log,
                RuntimeMode::FullAccess,
                &low(),
                &env,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(
            handle
                .session
                .live_capabilities()
                .unwrap()
                .turns
                .supports_active_steering,
            expected
        );
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn steering_by_prompt_from_1_5() {
    for (version, steers) in [("1.5.0", true), ("1.4.5", false)] {
        let mut run = start(
            &[
                ("GOAT_ACP_AGENT_VERSION", version),
                ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
                ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
            ],
            RuntimeMode::FullAccess,
        )
        .await;
        assert_eq!(
            run.handle
                .session
                .live_capabilities()
                .unwrap()
                .turns
                .supports_active_steering,
            steers,
            "negotiated live capability for {version}"
        );
        run.handle
            .session
            .start_turn(
                input("start"),
                &TurnSettings::new(low(), RuntimeMode::FullAccess),
            )
            .await;
        let turn_id = loop {
            if let EngineEvent::TextDelta { turn_id, .. } = run.handle.events.recv().await.unwrap()
            {
                break turn_id;
            }
        };
        let steered = run.handle.session.steer(&turn_id, input("also this")).await;
        assert_eq!(
            matches!(steered, goat2_engine_api::SteerResult::Accepted),
            steers,
            "{version}: {steered:?}"
        );
        if steers {
            let (events, outcome) = tokio::time::timeout(Duration::from_secs(10), async {
                let mut events = Vec::new();
                loop {
                    let event = run.handle.events.recv().await.unwrap();
                    if let EngineEvent::TurnFinished { outcome, .. } = &event {
                        let outcome = outcome.clone();
                        break (events, outcome);
                    }
                    events.push(event);
                }
            })
            .await
            .unwrap();
            assert_eq!(outcome, TurnOutcome::Done);
            assert!(answer_text(&events).contains("steered: also this"));
            assert!(events.iter().any(|event| matches!(
                event,
                EngineEvent::SteerUpdated {
                    status: goat2_engine_api::SteerStatus::Completed,
                    input_ids,
                    ..
                } if !input_ids.is_empty()
            )));
        }
        run.handle.session.shutdown().await;
    }
}

/// v1 `preferResumeSession` (AntigravityAdapterV2.ts:255-256): loading history replays tool
/// calls, so a saved session is resumed.
#[tokio::test]
async fn saved_session_is_resumed_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let mut spec = spec(
        &cwd,
        &log,
        RuntimeMode::ApprovalRequired,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
    );
    spec.resume = Some(goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Antigravity,
        id: "saved-1".into(),
    });
    let handle = AcpEngineFactory::new(Arc::new(Antigravity::default()))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .start(spec)
        .await
        .unwrap();
    assert_eq!(handle.engine_ref.id, "saved-1");
    let log = read_log(&log);
    assert_eq!(logged(&log, "session/resume")[0]["sessionId"], "saved-1");
    assert!(logged(&log, "session/load").is_empty());
    handle.session.shutdown().await;
}

/// v1 antigravitySessionMeta (AntigravityAcpSupport.ts:79-90, 132-145): 1.4.2 through 1.4.5 get
/// `run_workflow` disabled so they leave the workspace's skills alone, and every version disables
/// native `schedule` so in-process timers cannot hold `session/prompt` open indefinitely.
#[tokio::test]
async fn run_workflow_disabled_on_1_4_2_to_1_4_5() {
    for (version, expected) in [
        ("agy_acp_server_1.4.3", json!(["run_workflow", "schedule"])),
        ("1.5.1", json!(["schedule"])),
    ] {
        let run = start(
            &[("GOAT_ACP_AGENT_VERSION", version)],
            RuntimeMode::ApprovalRequired,
        )
        .await;
        let meta = logged(&read_log(&run.log), "session/new")[0]["_meta"].clone();
        assert_eq!(
            meta.pointer("/antigravity/disabledTools"),
            Some(&expected),
            "{version}: {meta}"
        );
        // GOAT's own MCP server is loaded eagerly (agy's lazy `call_mcp_tool` drops its schemas).
        assert_eq!(
            meta.pointer("/antigravity/eagerMcpServers"),
            Some(&json!(["goat"])),
            "{version}: {meta}"
        );
        run.handle.session.shutdown().await;
    }
}

/// v1 extractAntigravityElicitationForm (AntigravityProtocol.ts:218-239): `ask_question` puts
/// each question in its field's title; the message is only a count.
#[tokio::test]
async fn ask_question_form_shows_each_question() {
    let schema = r#"{"type":"object","properties":{"color":{"type":"string","title":"Which color?","enum":["red","blue"]}},"required":["color"]}"#;
    let mut run = start(
        &[
            ("GOAT_ACP_EMIT_ELICITATION", "1"),
            ("GOAT_ACP_ELICITATION_SCHEMA", schema),
        ],
        RuntimeMode::FullAccess,
    )
    .await;
    let (events, outcome) = turn(
        &mut run,
        input("go"),
        RuntimeMode::FullAccess,
        &low(),
        |event| match event {
            EngineEvent::RequestOpened { key, item, .. } => {
                let Some(TurnItemBody::UserInputRequest { questions, .. }) =
                    item.as_ref().map(|i| i.body.clone())
                else {
                    panic!("question item");
                };
                assert_eq!(questions[0].header, "Question 1");
                assert_eq!(questions[0].question, "Which color?");
                answered(
                    key,
                    RequestOutcome::Answered,
                    Some(json!({"color": "blue"})),
                )
            }
            _ => None,
        },
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        answer_text(&events).contains(r#""content":{"color":"blue"}"#),
        "{}",
        answer_text(&events)
    );
    run.handle.session.shutdown().await;
}

/// Multi-subagent Antigravity 1.5.20 flow:
/// - Parallel `invoke_subagent` calls emit live `ItemStarted` (`status: Running`, `completed_at: None`)
///   without spamming duplicate `ItemStarted` when `status: "completed"` returns `conversationId`.
/// - Child `<childUuid>:call_...` tool updates arriving on the root `sessionId` route to the
///   matching subagent's live `progress` (re-emitting `ItemStarted`) and NEVER bleed into parent
///   `CommandExecution` / `DynamicTool` / `TodoList` items.
/// - `<unknownChildUuid>:call_...` on the root `sessionId` never bleeds into the parent timeline.
/// - Unprefixed parent `call_...` tool calls still project normally on the parent timeline.
/// - On turn completion, remaining running subagents transition to `TurnItemStatus::Completed` and
///   emit `ItemCompleted` (`completed_at: Some(...)`).
#[tokio::test]
async fn multi_subagent_flow_routes_child_tools_and_completes_on_turn_completion() {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("agy-subagents.jsonl");
    let child_a = "f35081eb-9caf-4a72-97e3-0b8a33c7f023";
    let child_b = "bccf2ef6-9caf-4a72-97e3-0b8a33c7f023";
    let child_c = "12345678-9abc-4def-8012-3456789abcde";
    let unknown_child = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

    let steps = [
        // 3 parallel invoke_subagent calls.
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_a", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
            "rawInput": {"Role": "codebase-researcher", "Prompt": "Inspect scripts"}}}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_b", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
            "rawInput": {"Role": "test-runner", "Prompt": "Run checks"}}}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_c", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
            "rawInput": {"Role": "doc-auditor", "Prompt": "Audit docs"}}}),
        // Early child tool arrives BEFORE call_inv_c's completed output reveals child_c's UUID.
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{child_c}:call_early"), "title": "rg TODO docs/", "kind": "execute", "status": "in_progress"}}),
        // Dispatched outputs carry camelCase conversationId (rawOutput string & content block).
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_a", "status": "completed",
            "rawOutput": format!("Created the following subagent:\n{{\n  \"conversationId\": \"{child_a}\"\n}}")}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_b", "status": "completed",
            "rawOutput": {"conversationId": child_b.to_ascii_uppercase()}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_c", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": format!("Created the following subagent:\n{{\"conversationId\": \"{child_c}\"}}")}}]}}),
        // Child A runs a shell command on root sessionId with `<child_a>:call_...` toolCallId.
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{child_a}:call_4300933386409000854"), "title": "Running run_command", "kind": "execute", "status": "in_progress",
            "rawInput": {"CommandLine": "ls -la .../scripts"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": format!("{child_a}:call_4300933386409000854"), "status": "completed",
            "rawOutput": {"exitCode": 0, "combinedOutput": "ok\n"}}}),
        // Child B runs a tool and also emits an update_steps call (must not clobber parent plan).
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{child_b}:call_9001"), "title": "cargo test -p foo", "kind": "execute", "status": "in_progress"}}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{child_b}:call_9002"), "title": "Run update_steps", "kind": "other", "status": "in_progress",
            "rawInput": {"steps": [{"title": "Child internal step", "status": "in_progress"}]}}}),
        // Unknown child UUID tool call on root sessionId -> must not bleed into parent timeline.
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{unknown_child}:call_ghost"), "title": "run_command", "kind": "execute", "status": "in_progress",
            "rawInput": {"CommandLine": "echo ghost-should-not-bleed"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": format!("{unknown_child}:call_ghost"), "status": "completed",
            "rawOutput": {"exitCode": 0, "combinedOutput": "ghost\n"}}}),
        // Normal unprefixed parent command -> MUST still project on parent timeline.
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_parent_cmd", "title": "run_command", "status": "pending",
            "rawInput": {"CommandLine": "echo parent-ok"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_parent_cmd", "status": "completed",
            "rawOutput": {"exitCode": 0, "combinedOutput": "parent-ok\n"}}}),
    ];
    let body = steps
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&script_path, body).unwrap();

    let mut run = start(
        &[("GOAT_ACP_SCRIPT", script_path.to_str().unwrap())],
        RuntimeMode::FullAccess,
    )
    .await;
    let (events, outcome) = simple_turn(&mut run, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);

    // 1. Live ItemStarted emitted for all 3 subagents, with completed_at: None and progress updates.
    let started_subagents: Vec<(String, TurnItemStatus, Option<String>, Option<String>)> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } => match &item.body {
                TurnItemBody::Subagent {
                    subagent_id,
                    progress,
                    ..
                } => {
                    assert!(
                        item.completed_at.is_none(),
                        "live ItemStarted must have completed_at = None"
                    );
                    Some((
                        subagent_id.clone(),
                        item.status.clone(),
                        item.title.clone(),
                        progress.clone(),
                    ))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(
        started_subagents.contains(&(
            "call_inv_a".into(),
            TurnItemStatus::Running,
            Some("codebase-researcher".into()),
            None,
        )),
        "{started_subagents:?}"
    );
    assert!(
        started_subagents.contains(&(
            "call_inv_a".into(),
            TurnItemStatus::Running,
            Some("codebase-researcher".into()),
            Some("ls -la .../scripts".into()),
        )),
        "{started_subagents:?}"
    );
    assert!(
        started_subagents.contains(&(
            "call_inv_b".into(),
            TurnItemStatus::Running,
            Some("test-runner".into()),
            Some("cargo test -p foo".into()),
        )),
        "{started_subagents:?}"
    );
    assert!(
        started_subagents.contains(&(
            "call_inv_c".into(),
            TurnItemStatus::Running,
            Some("doc-auditor".into()),
            Some("rg TODO docs/".into()),
        )),
        "{started_subagents:?}"
    );
    // Count of ItemStarted for call_inv_a: initial (None) + ls -la .../scripts (no duplicate on dispatch).
    assert_eq!(
        started_subagents
            .iter()
            .filter(|(id, _, _, _)| id == "call_inv_a")
            .count(),
        2,
        "{started_subagents:?}"
    );

    // 2. Parent timeline contains ONLY the unprefixed parent command, ZERO child commands or child plans.
    let finished = completed(&events);
    let commands: Vec<String> = finished
        .iter()
        .filter_map(|item| match &item.body {
            TurnItemBody::CommandExecution { input, .. } => Some(input.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(commands, vec!["echo parent-ok".to_owned()]);
    assert!(
        !finished.iter().any(|item| matches!(
            &item.body,
            TurnItemBody::TodoList { steps, .. }
                if steps.iter().any(|step| step.text.contains("Child internal step"))
        )),
        "child update_steps must not clobber parent plan: {finished:?}"
    );

    // 3. On turn completion, all 3 subagents transition to Completed and emit ItemCompleted.
    let finished_subagents: Vec<(String, TurnItemStatus, Option<String>, bool)> = finished
        .iter()
        .filter_map(|item| match &item.body {
            TurnItemBody::Subagent {
                subagent_id,
                progress,
                ..
            } => Some((
                subagent_id.clone(),
                item.status.clone(),
                progress.clone(),
                item.completed_at.is_some(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        finished_subagents,
        vec![
            (
                "call_inv_a".into(),
                TurnItemStatus::Completed,
                Some("ls -la .../scripts".into()),
                true,
            ),
            (
                "call_inv_b".into(),
                TurnItemStatus::Completed,
                Some("Run update_steps".into()),
                true,
            ),
            (
                "call_inv_c".into(),
                TurnItemStatus::Completed,
                Some("rg TODO docs/".into()),
                true,
            ),
        ]
    );
    run.handle.session.shutdown().await;
}

async fn start_with_idle(
    env: &[(&str, &str)],
    mode: RuntimeMode,
    idle: Option<goat2_engine_acp::IdleTurnSettlement>,
) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let mut vars = vec![("GOAT_ACP_ANTIGRAVITY", "1")];
    vars.extend_from_slice(env);
    let factory = AcpEngineFactory::new(Arc::new(Antigravity::default()))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_idle_turn_settlement(idle);
    let handle = factory
        .start(spec(&cwd, &log, mode, &low(), &vars, None))
        .await
        .unwrap();
    Run {
        handle,
        log,
        _dir: dir,
    }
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

/// Regression (Tier 2 silence guard): if `agy` goes completely silent with `session/prompt` held
/// open (and no native `schedule` call, foreground tool, subagent, or pending request), GOAT
/// waits for `after_silence` (15 minutes in production), emits an explicit warning `SystemNotice`,
/// fails the turn with `TurnOutcome::Failed` (never silently claiming `Done`), flips `is_exited()`
/// before `TurnFinished`, and recycles the wedged process.
#[tokio::test]
async fn idle_settlement_fails_with_notice_on_long_silence_and_recycles() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Partial work."}}}),
            json!({"hang": true}),
        ],
    );
    let mut run = start_with_idle(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
        Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_millis(120),
            after_silence: Duration::from_millis(400),
        }),
    )
    .await;

    let (events, outcome) = turn(
        &mut run,
        input("finish"),
        RuntimeMode::FullAccess,
        &low(),
        |_| None,
    )
    .await;
    match &outcome {
        TurnOutcome::Failed { reason } => {
            assert!(
                reason.contains("sent nothing for")
                    && reason.contains("restarted the agent")
                    && reason.contains("Send a message to continue."),
                "unexpected failure reason: {reason}"
            );
        }
        other => panic!("expected Failed on silence timeout, got {other:?}"),
    }
    assert_eq!(answer_text(&events), "Partial work.");
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            EngineEvent::ItemCompleted { item, .. }
                if matches!(
                    &item.body,
                    TurnItemBody::SystemNotice {
                        severity: Some(goat2_contracts::NoticeSeverity::Warning),
                        message,
                    }
                        if message.contains("sent nothing for")
                            && message.contains("restarted the agent")
                            && message.contains("Send a message to continue.")
                )
        )),
        "expected warning SystemNotice explaining the silence timeout: {events:?}"
    );
    assert!(
        run.handle.session.is_exited(),
        "recycled session must report is_exited() immediately on TurnFinished"
    );

    let exited = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match run.handle.events.recv().await {
                Some(EngineEvent::Exited { reason }) => break reason,
                Some(_) => continue,
                None => panic!("event channel closed without Exited"),
            }
        }
    })
    .await
    .expect("Exited event");
    assert!(exited.contains("sent nothing for"), "{exited}");
}

/// Regression (live smoking gun): `agy` leaves a native `schedule` tool call `in_progress` until
/// its timer fires (GOAT 1 `AntigravityProtocol.ts:70`) and may emit trailing assistant text OR
/// end immediately after the `schedule` call with no text. In both cases, GOAT settles cleanly as
/// `Done` on `after_schedule` (not the 15-minute `after_silence` window) and recycles the process
/// so the lingering timer dies.
#[tokio::test]
async fn idle_settlement_completes_after_in_progress_native_schedule_with_and_without_text() {
    for with_text in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut steps = vec![json!({"update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "sched-1",
            "title": "Run schedule",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {"DurationSeconds": 600, "Prompt": "check later"}
        }})];
        if with_text {
            steps.push(json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Timer set."}
            }}));
        }
        steps.push(json!({"hang": true}));
        let script = write_script(dir.path(), &steps);
        let mut run = start_with_idle(
            &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
            RuntimeMode::FullAccess,
            Some(goat2_engine_acp::IdleTurnSettlement {
                after_schedule: Duration::from_millis(150),
                after_silence: Duration::from_secs(30),
            }),
        )
        .await;

        let started = std::time::Instant::now();
        let (events, outcome) = turn(
            &mut run,
            input("remind me"),
            RuntimeMode::FullAccess,
            &low(),
            |_| None,
        )
        .await;
        assert_eq!(outcome, TurnOutcome::Done, "with_text={with_text}");
        if with_text {
            assert_eq!(answer_text(&events), "Timer set.");
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "with_text={with_text}: must settle via fast after_schedule window, took {:?}",
            started.elapsed()
        );
        assert!(run.handle.session.is_exited());
        run.handle.session.shutdown().await;
    }
}

/// Regression (R2-P1-1): if the model pauses after calling native `schedule` while generating its
/// final reply (within `after_schedule`, 2 minutes in production), the delayed reply resets the
/// watchdog and is delivered completely instead of being silently cut off.
#[tokio::test]
async fn idle_settlement_delivers_delayed_post_schedule_reply_before_settling() {
    let dir = tempfile::tempdir().unwrap();
    let release_reply = dir.path().join("release_reply");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "sched-delayed",
                "title": "Run schedule",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"DurationSeconds": 600, "Prompt": "check later"}
            }}),
            json!({"waitFor": release_reply.to_str().unwrap()}),
            json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Delayed final reply delivered."}
            }}),
            json!({"hang": true}),
        ],
    );
    let mut run = start_with_idle(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
        Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_millis(400),
            after_silence: Duration::from_secs(30),
        }),
    )
    .await;

    let started = run
        .handle
        .session
        .start_turn(
            input("remind me and explain"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            assert!(
                !matches!(ev, EngineEvent::TurnFinished { .. }),
                "must not settle before delayed post-schedule reply: {ev:?}"
            );
            if matches!(ev, EngineEvent::ItemStarted { .. }) {
                break;
            }
        }
    })
    .await
    .expect("schedule tool started");

    // Simulate post-schedule thinking latency comfortably inside after_schedule (400ms).
    let premature = tokio::time::timeout(Duration::from_millis(120), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            if matches!(ev, EngineEvent::TurnFinished { .. }) {
                return ev;
            }
        }
    })
    .await;
    assert!(
        premature.is_err(),
        "settled during post-schedule thinking gap: {premature:?}"
    );

    std::fs::write(&release_reply, "go").unwrap();
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let outcome = outcome.clone();
                events.push(ev);
                break outcome;
            }
            events.push(ev);
        }
    })
    .await
    .expect("turn settles after delayed reply");
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(answer_text(&events), "Delayed final reply delivered.");
    assert!(run.handle.session.is_exited());
    run.handle.session.shutdown().await;
}

/// Negative proof: a native `schedule` call that transitions to `status: "failed"` is removed from
/// schedule tracking and must NOT trigger the fast `after_schedule` settlement window.
#[tokio::test]
async fn idle_settlement_ignores_failed_native_schedule_tool() {
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "sched-fail",
                "title": "Run schedule",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"CronExpression": "bad cron", "Prompt": "nope"}
            }}),
            json!({"update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "sched-fail",
                "status": "failed",
                "rawOutput": "invalid cron"
            }}),
            json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Schedule failed, continuing."}
            }}),
            json!({"waitFor": release.to_str().unwrap()}),
            json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": " Done normally."}
            }}),
        ],
    );
    let mut run = start_with_idle(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
        Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_millis(60),
            after_silence: Duration::from_secs(30),
        }),
    )
    .await;

    let started = run
        .handle
        .session
        .start_turn(
            input("bad schedule"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            assert!(
                !matches!(ev, EngineEvent::TurnFinished { .. }),
                "failed schedule must not trigger early settlement: {ev:?}"
            );
            if matches!(ev, EngineEvent::TextDelta { ref text, .. } if text.contains("Schedule failed"))
            {
                break;
            }
        }
    })
    .await
    .expect("schedule failed text");

    let premature = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            if matches!(ev, EngineEvent::TurnFinished { .. }) {
                return ev;
            }
        }
    })
    .await;
    assert!(
        premature.is_err(),
        "failed schedule triggered after_schedule: {premature:?}"
    );

    std::fs::write(&release, "go").unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                run.handle.events.recv().await.expect("event")
            {
                break outcome;
            }
        }
    })
    .await
    .expect("normal completion");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!run.handle.session.is_exited());
    run.handle.session.shutdown().await;
}

/// Negative proofs: even with an active in-progress `schedule` call, fast `after_schedule`
/// settlement must NEVER cut short foreground tools, active native subagents, unfinished markdown,
/// or non-daemon background `run_command` tasks — and unrelated `user_message_chunk` text must NOT
/// clear tracked background tasks (only matching `Task id "<id>" finished` or `manage_task(kill)`).
#[tokio::test]
async fn idle_settlement_never_cuts_short_active_work_or_background_commands() {
    let dir = tempfile::tempdir().unwrap();
    let release_tool = dir.path().join("release_tool");
    let release_subagent = dir.path().join("release_subagent");
    let release_markdown = dir.path().join("release_markdown");
    let release_unrelated_wake = dir.path().join("release_unrelated_wake");
    let release_bg_finish = dir.path().join("release_bg_finish");
    let release_bg_kill = dir.path().join("release_bg_kill");

    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "fg-1", "title": "Run cargo test", "kind": "execute", "status": "in_progress", "rawInput": {"CommandLine": "cargo test"}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "sched-1", "title": "Run schedule", "kind": "other", "status": "in_progress", "rawInput": {"DurationSeconds": 600, "Prompt": "check"}}}),
            json!({"waitFor": release_tool.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "fg-1", "status": "completed", "rawOutput": {"exitCode": 0, "output": "ok"}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "sub-1", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress", "rawInput": {"Role": "reviewer", "Prompt": "check"}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Waiting for subagent."}}}),
            json!({"waitFor": release_subagent.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "sub-1", "status": "failed", "rawOutput": "stopped"}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "```rust\nfn main() {"}}}),
            json!({"waitFor": release_markdown.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "}\n```"}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Run run_command", "kind": "execute", "status": "completed", "rawInput": {"CommandLine": "cargo build", "WaitMsBeforeAsync": 5000}, "rawOutput": "Command is still running in the background as task conv-1/task-9."}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-2", "title": "Run run_command", "kind": "execute", "status": "completed", "rawInput": {"CommandLine": "cargo clippy", "WaitMsBeforeAsync": 5000}, "rawOutput": "Command is still running in the background as task conv-1/task-10."}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Builds running in background."}}}),
            json!({"waitFor": release_unrelated_wake.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "Subagent note: unrelated user message"}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Still waiting for builds."}}}),
            json!({"waitFor": release_bg_finish.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "Task id \"conv-1/task-9\" finished with result:\nCommand exited with code 0."}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "One build left."}}}),
            json!({"waitFor": release_bg_kill.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "kill-1", "title": "Run manage_task", "kind": "other", "status": "completed", "rawInput": {"Action": "kill", "TaskId": "conv-1/task-10"}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "All clear now."}}}),
            json!({"hang": true}),
        ],
    );

    let mut run = start_with_idle(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
        Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_millis(80),
            after_silence: Duration::from_secs(30),
        }),
    )
    .await;

    let started = run
        .handle
        .session
        .start_turn(
            input("work"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));

    async fn wait_event(
        events: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
        mut pred: impl FnMut(&EngineEvent) -> bool,
    ) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let ev = events.recv().await.expect("event");
                assert!(
                    !matches!(ev, EngineEvent::TurnFinished { .. }),
                    "unexpected premature TurnFinished: {ev:?}"
                );
                if pred(&ev) {
                    return;
                }
            }
        })
        .await
        .expect("expected event");
    }

    async fn assert_stays_open(events: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>) {
        let res = tokio::time::timeout(Duration::from_millis(250), async {
            loop {
                let ev = events.recv().await.expect("event");
                if matches!(ev, EngineEvent::TurnFinished { .. }) {
                    return ev;
                }
            }
        })
        .await;
        assert!(res.is_err(), "turn settled prematurely: {res:?}");
    }

    wait_event(&mut run.handle.events, |e| {
        matches!(e, EngineEvent::ItemStarted { item, .. } if item.id.0.contains("sched-1") || matches!(item.body, TurnItemBody::CommandExecution { .. }))
    })
    .await;
    assert_stays_open(&mut run.handle.events).await;
    std::fs::write(&release_tool, "go").unwrap();

    wait_event(&mut run.handle.events, |e| {
        matches!(e, EngineEvent::TextDelta { text, .. } if text.contains("Waiting for subagent."))
    })
    .await;
    assert_stays_open(&mut run.handle.events).await;
    std::fs::write(&release_subagent, "go").unwrap();

    wait_event(
        &mut run.handle.events,
        |e| matches!(e, EngineEvent::TextDelta { text, .. } if text.contains("```rust")),
    )
    .await;
    assert_stays_open(&mut run.handle.events).await;
    std::fs::write(&release_markdown, "go").unwrap();

    wait_event(&mut run.handle.events, |e| {
        matches!(e, EngineEvent::TextDelta { text, .. } if text.contains("Builds running in background."))
    })
    .await;
    assert_stays_open(&mut run.handle.events).await;
    std::fs::write(&release_unrelated_wake, "go").unwrap();

    wait_event(&mut run.handle.events, |e| {
        matches!(e, EngineEvent::TextDelta { text, .. } if text.contains("Still waiting for builds."))
    })
    .await;
    assert_stays_open(&mut run.handle.events).await;
    std::fs::write(&release_bg_finish, "go").unwrap();

    wait_event(
        &mut run.handle.events,
        |e| matches!(e, EngineEvent::TextDelta { text, .. } if text.contains("One build left.")),
    )
    .await;
    assert_stays_open(&mut run.handle.events).await;
    std::fs::write(&release_bg_kill, "go").unwrap();

    let mut final_events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let outcome = outcome.clone();
                final_events.push(ev);
                break outcome;
            }
            final_events.push(ev);
        }
    })
    .await
    .expect("idle settlement after all background tasks cleared");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        answer_text(&final_events).contains("All clear now."),
        "{}",
        answer_text(&final_events)
    );
    assert!(run.handle.session.is_exited());
    run.handle.session.shutdown().await;
}

/// Negative proof: an open permission request blocks both schedule and silence idle settlement.
#[tokio::test]
async fn idle_settlement_respects_open_permissions_even_with_active_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "sched-1",
                "title": "Run schedule",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"DurationSeconds": 600, "Prompt": "check"}
            }}),
            json!({"request": "session/request_permission", "params": {
                "sessionId": "$SESSION",
                "toolCall": {"toolCallId": "perm-1", "kind": "execute", "title": "Run echo hi", "rawInput": {"CommandLine": "echo hi"}},
                "options": [{"optionId": "allow", "kind": "allow_once", "name": "Allow"}]
            }}),
        ],
    );
    let mut run = start_with_idle(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::ApprovalRequired,
        Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_millis(150),
            after_silence: Duration::from_secs(30),
        }),
    )
    .await;

    let started = run
        .handle
        .session
        .start_turn(
            input("ask me"),
            &TurnSettings::new(low(), RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));

    let key = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            assert!(
                !matches!(ev, EngineEvent::TurnFinished { .. }),
                "must not settle while permission is open"
            );
            if let EngineEvent::RequestOpened { key, .. } = ev {
                break key;
            }
        }
    })
    .await
    .expect("permission opened");

    let premature = tokio::time::timeout(Duration::from_millis(350), async {
        loop {
            let ev = run.handle.events.recv().await.expect("event");
            if matches!(ev, EngineEvent::TurnFinished { .. }) {
                return ev;
            }
        }
    })
    .await;
    assert!(
        premature.is_err(),
        "settled while permission was pending: {premature:?}"
    );

    run.handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();

    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                run.handle.events.recv().await.expect("event")
            {
                break outcome;
            }
        }
    })
    .await
    .expect("turn finishes after approval");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!run.handle.session.is_exited());
    run.handle.session.shutdown().await;
}

/// Negative proof: steering while the `after_schedule` idle watchdog is armed invalidates the old
/// timer and clears `schedule_settle_ready` so the steered prompt completes cleanly.
#[tokio::test]
async fn idle_settlement_is_cancelled_when_steered_mid_window() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "sched-1",
                "title": "Run schedule",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"DurationSeconds": 600, "Prompt": "check"}
            }}),
            json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Timer set."}
            }}),
            json!({"hang": true}),
        ],
    );
    let mut run = start_with_idle(
        &[
            ("GOAT_ACP_AGENT_VERSION", "1.5.20"),
            ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
        RuntimeMode::FullAccess,
        Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_millis(500),
            after_silence: Duration::from_secs(30),
        }),
    )
    .await;
    let started = run
        .handle
        .session
        .start_turn(
            input("start"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));
    let turn_id = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TextDelta { turn_id, text, .. } =
                run.handle.events.recv().await.unwrap()
                && text.contains("Timer set.")
            {
                break turn_id;
            }
        }
    })
    .await
    .expect("initial text before steer");
    let steered = run.handle.session.steer(&turn_id, input("follow up")).await;
    assert!(matches!(steered, goat2_engine_api::SteerResult::Accepted));
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.unwrap();
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let outcome = outcome.clone();
                events.push(ev);
                break outcome;
            }
            events.push(ev);
        }
    })
    .await
    .expect("steered turn finishes");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains("steered: follow up"));
    assert!(!run.handle.session.is_exited());
    run.handle.session.shutdown().await;
}

/// T3+ instant stop: a wedged Antigravity `session/prompt` that ignores `session/cancel` stops
/// within `< 3 s` under default `AcpTimeouts`, cleanly terminates and reaps the process group,
/// reports `TurnOutcome::Interrupted`, emits `Exited`, and a freshly respawned session on the
/// SAME `AcpEngineFactory` succeeds.
#[tokio::test]
async fn wedged_antigravity_prompt_stops_fast_and_respawned_session_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let eng = AcpEngineFactory::new(Arc::new(Antigravity::default())).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    let wedged_spec = spec(
        &cwd,
        &log,
        RuntimeMode::FullAccess,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
            ("GOAT_ACP_IGNORE_CANCEL", "1"),
        ],
        None,
    );
    let mut handle = eng.start(wedged_spec).await.expect("start wedged");
    let started = handle
        .session
        .start_turn(
            input("wedged turn"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("expected accepted turn: {started:?}");
    };
    // Bounded wait for proof the child received `session/prompt` and started streaming BEFORE
    // arming the Stop deadline (AGENTS.md fake-child deadline rule).
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                handle.events.recv().await.expect("event"),
                EngineEvent::TextDelta { .. }
            ) {
                break;
            }
        }
    })
    .await
    .expect("child proved prompt started");

    let stop_started = std::time::Instant::now();
    handle.session.interrupt(&turn_id).await.unwrap();
    let stop_elapsed = stop_started.elapsed();
    assert!(
        stop_elapsed < Duration::from_secs(3),
        "wedged Antigravity stop took {stop_elapsed:?} (must be < 3s)"
    );

    let mut saw_interrupted = false;
    let mut saw_exited = false;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !(saw_interrupted && saw_exited) {
            match handle.events.recv().await.expect("event") {
                EngineEvent::TurnFinished { outcome, .. } => {
                    assert_eq!(outcome, TurnOutcome::Interrupted);
                    saw_interrupted = true;
                }
                EngineEvent::Exited { .. } => {
                    saw_exited = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("TurnFinished(Interrupted) and Exited emitted promptly");

    // Next turn on a fresh respawned Antigravity session from the SAME factory succeeds cleanly.
    let fresh_spec = spec(
        &cwd,
        &log,
        RuntimeMode::FullAccess,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
    );
    let mut fresh = eng
        .start(fresh_spec)
        .await
        .expect("respawn on same factory");
    let TurnStartResult::Accepted { .. } = fresh
        .session
        .start_turn(
            input("after stop"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected respawned turn accepted");
    };
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = fresh.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("respawned turn finished");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!answer_text(&events).is_empty());
    fresh.session.shutdown().await;
}

/// Post-interrupt restart & resume: even when Antigravity responds cleanly to `session/cancel`,
/// `restart_after_interrupt()` immediately tears down the `agy` process (`is_exited() == true`,
/// `Exited` emitted) so no wedged runtime state can leak, and the next turn resumes cleanly via
/// `session/resume` on a fresh process.
#[tokio::test]
async fn antigravity_post_interrupt_restarts_process_and_resumes_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let eng = AcpEngineFactory::new(Arc::new(Antigravity::default())).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    let mut handle = eng
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
            ],
            None,
        ))
        .await
        .expect("start initial session");
    let session_id = handle.engine_ref.id.clone();

    let started = handle
        .session
        .start_turn(
            input("cancel me"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("expected accepted turn: {started:?}");
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                handle.events.recv().await.expect("event"),
                EngineEvent::TextDelta { .. }
            ) {
                break;
            }
        }
    })
    .await
    .expect("child proved prompt started");

    handle.session.interrupt(&turn_id).await.unwrap();
    assert!(
        handle.session.is_exited(),
        "post-interrupt restart must mark Antigravity session exited"
    );

    let mut saw_interrupted = false;
    let mut saw_exited = false;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !(saw_interrupted && saw_exited) {
            match handle.events.recv().await.expect("event") {
                EngineEvent::TurnFinished { outcome, .. } => {
                    assert_eq!(outcome, TurnOutcome::Interrupted);
                    saw_interrupted = true;
                }
                EngineEvent::Exited { .. } => {
                    saw_exited = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("TurnFinished(Interrupted) and Exited emitted");

    // Next turn respawns a fresh process and resumes the same session via `session/resume`.
    let resume_log = dir.path().join("resume_log.jsonl");
    let mut resume_spec = spec(
        &cwd,
        &resume_log,
        RuntimeMode::FullAccess,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        None,
    );
    resume_spec.resume = Some(goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Antigravity,
        id: session_id.clone(),
    });
    let mut resumed = eng.start(resume_spec).await.expect("resumed start");
    assert_eq!(resumed.engine_ref.id, session_id);
    let TurnStartResult::Accepted { .. } = resumed
        .session
        .start_turn(
            input("follow-up after restart"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected resumed turn accepted");
    };
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = resumed.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("resumed turn finished");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!answer_text(&events).is_empty());
    let log_entries = read_log(&resume_log);
    assert_eq!(logged(&log_entries, "session/resume").len(), 1);
    assert_eq!(logged(&log_entries, "session/load").len(), 0);
    assert_eq!(logged(&log_entries, "session/new").len(), 0);
    resumed.session.shutdown().await;
}

/// Interrupting an Antigravity turn, switching `thought_level` on the existing thread, and
/// resuming preserves the exact same `sessionId` and sends `session/set_config_option` with the
/// updated effort on the resumed turn.
#[tokio::test]
async fn antigravity_post_interrupt_switches_thought_level_and_preserves_session() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let eng = AcpEngineFactory::new(Arc::new(Antigravity::default())).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    let high_sel = selection(
        "gemini-test-high",
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }]),
    );
    let mut handle = eng
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &high_sel,
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1"),
                ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
            ],
            None,
        ))
        .await
        .expect("start initial session");
    let session_id = handle.engine_ref.id.clone();

    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_turn(
            input("first turn at high"),
            &TurnSettings::new(high_sel.clone(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected initial turn accepted");
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                handle.events.recv().await.expect("event"),
                EngineEvent::TextDelta { .. }
            ) {
                break;
            }
        }
    })
    .await
    .expect("child proved prompt started");

    handle.session.interrupt(&turn_id).await.unwrap();

    // Switch effort from `high` -> `low` and resume the exact same sessionId & worktree.
    let low_sel = selection(
        "gemini-test-high",
        Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("low".into()),
        }]),
    );
    let resume_log = dir.path().join("resume_switch_log.jsonl");
    let mut resume_spec = spec(
        &cwd,
        &resume_log,
        RuntimeMode::FullAccess,
        &low_sel,
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1"),
        ],
        None,
    );
    resume_spec.resume = Some(goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Antigravity,
        id: session_id.clone(),
    });
    let mut resumed = eng.start(resume_spec).await.expect("resumed start");
    assert_eq!(resumed.engine_ref.id, session_id);
    let TurnStartResult::Accepted { .. } = resumed
        .session
        .start_turn(
            input("continue at low effort"),
            &TurnSettings::new(low_sel, RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected resumed turn accepted");
    };
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                resumed.events.recv().await.expect("event")
            {
                break outcome;
            }
        }
    })
    .await
    .expect("resumed turn finished");
    assert_eq!(outcome, TurnOutcome::Done);
    let entries = read_log(&resume_log);
    assert_eq!(logged(&entries, "session/resume").len(), 1);
    assert!(
        config_writes(&entries).contains(&("thought_level".to_owned(), json!("low"))),
        "expected thought_level=low write on resumed session, got {:?}",
        config_writes(&entries)
    );
    resumed.session.shutdown().await;
}

/// Antigravity session open recovers automatically from a transient startup/stale-process failure
/// (bounded 1-retry budget) and from a stale resumed session id without trapping the thread.
#[tokio::test]
async fn antigravity_recovers_from_transient_open_failure_and_stale_resume() {
    // 1. Transient initialize error on first spawn -> bounded retry opens cleanly and runs a turn.
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("init-failed-once");
    let mut run = start(
        &[(
            "GOAT_ACP_TRANSIENT_INIT_FAIL_ONCE_PATH",
            marker.to_str().unwrap(),
        )],
        RuntimeMode::FullAccess,
    )
    .await;
    assert!(marker.exists(), "first attempt must have run and failed");
    let (_events, outcome) = simple_turn(&mut run, RuntimeMode::FullAccess).await;
    assert_eq!(outcome, TurnOutcome::Done);
    run.handle.session.shutdown().await;

    // 2. Stale resumed session id -> falls back cleanly to `session/new` instead of locking out.
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let mut resume_spec = spec(
        &cwd,
        &log,
        RuntimeMode::FullAccess,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_STALE_RESUME", "1"),
        ],
        None,
    );
    resume_spec.resume = Some(goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Antigravity,
        id: "stale-dead-session".into(),
    });
    let handle = AcpEngineFactory::new(Arc::new(Antigravity::default()))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .start(resume_spec)
        .await
        .expect("stale resume must fall back to a fresh session");
    assert_eq!(handle.engine_ref.id, "mock-session-1");
    let log = read_log(&log);
    assert_eq!(logged(&log, "session/resume").len(), 1);
    assert_eq!(logged(&log, "session/new").len(), 1);
    handle.session.shutdown().await;
}

/// P0 regression test: when Antigravity falls back to `session/load` and streams historical
/// replay notifications (`user_message_chunk`, `agent_thought_chunk`, `agent_message_chunk`,
/// `tool_call`, `tool_call_update`) — plus any late `_meta.isReplay: true` chunk during the next
/// `session/prompt` — ZERO replay text, thoughts, or tools may leak into the live turn.
#[tokio::test]
async fn antigravity_session_load_replay_never_leaks_into_live_turn() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let mut resume_spec = spec(
        &cwd,
        &log,
        RuntimeMode::FullAccess,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_RESUME_SESSION", "0"),
            ("GOAT_ACP_EMIT_LOAD_REPLAY", "1"),
            ("GOAT_ACP_EMIT_PROMPT_REPLAY_TAG", "1"),
            ("GOAT_ACP_PROMPT_RESPONSE_TEXT", "LIVE_TURN_223_ANSWER"),
        ],
        None,
    );
    resume_spec.resume = Some(goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Antigravity,
        id: "mock-session-222".into(),
    });
    let mut handle = AcpEngineFactory::new(Arc::new(Antigravity::default()))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .start(resume_spec)
        .await
        .expect("session/load start");

    let TurnStartResult::Accepted { .. } = handle
        .session
        .start_turn(
            input("live turn 223"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected live turn accepted");
    };

    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("live turn finished");
    assert_eq!(outcome, TurnOutcome::Done);

    // Confirm `session/load` fallback was used.
    let log = read_log(&log);
    assert_eq!(logged(&log, "session/load").len(), 1);
    assert_eq!(logged(&log, "session/resume").len(), 0);

    // Assert ONLY the live turn's text appeared and ZERO replay text/thoughts/tools leaked.
    let text = answer_text(&events);
    assert_eq!(text, "LIVE_TURN_223_ANSWER");
    for ev in &events {
        let debug = format!("{ev:?}");
        assert!(
            !debug.contains("REPLAY_USER_TURN_1")
                && !debug.contains("REPLAY_THOUGHT_TURN_1")
                && !debug.contains("REPLAY_ASSISTANT_111411_CHARS")
                && !debug.contains("replay-tool-1")
                && !debug.contains("Replay old tool")
                && !debug.contains("LATE_TAGGED_REPLAY_SHOULD_DROP"),
            "replay leaked into live turn event: {debug}"
        );
    }
    handle.session.shutdown().await;
}

fn antigravity_with_profile(profile_dir: &Path) -> Antigravity {
    use goat2_engine_acp::agents::antigravity::{AntigravityInstallation, AntigravityLaunch};
    use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
    Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into(),
                harness_path: None,
                version: Some("1.5.20".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(profile_dir, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(std::collections::HashMap::new()),
        }),
        ..Default::default()
    }
}

fn write_transcript_lines(profile_dir: &Path, session_id: &str, steps: &[Value]) {
    let logs = profile_dir.join(format!(
        "antigravity-acp/brain/{session_id}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    let body = steps
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(logs.join("transcript.jsonl"), body).unwrap();
}

/// Fast `DONE` transcript settlement: when `session/prompt` stays open after assistant output and
/// `transcript.jsonl` records a terminal `PLANNER_RESPONSE` (`status: "DONE"`, `tool_calls: []`),
/// GOAT settles promptly as `TurnOutcome::Done`, emits `EngineEvent::TokenUsage` BEFORE
/// `TurnFinished`, marks `is_exited() == true`, and recycles the session cleanly.
#[tokio::test]
async fn transcript_fast_done_settles_open_prompt_and_emits_token_usage() {
    const SESSION_ID: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&profile_dir).unwrap();
    let log = dir.path().join("log.jsonl");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Transcript done answer."}}}),
            json!({"hang": true}),
        ],
    );
    let factory = AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir)))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_idle_turn_settlement(Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_secs(60),
            after_silence: Duration::from_secs(60),
        }))
        .with_transcript_settlement(Some(goat2_engine_acp::TranscriptSettlementPolicy {
            settle_delay: Duration::from_millis(25),
            poll_interval: Duration::from_millis(40),
            ceiling: Duration::from_millis(400),
        }));
    let mut handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");
    assert_eq!(handle.engine_ref.id, SESSION_ID);

    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_turn(
            input("finish via transcript"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };

    // Wait for assistant text (child proved prompt started) before writing terminal transcript.
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            let got_text = matches!(&ev, EngineEvent::TextDelta { .. });
            events.push(ev);
            if got_text {
                break;
            }
        }
    })
    .await
    .expect("assistant text arrived");

    // Write terminal PLANNER_RESPONSE slightly after initial output (covers fallback poll too).
    write_transcript_lines(
        &profile_dir,
        SESSION_ID,
        &[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "finish via transcript"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                "input_tokens": 180, "cache_read_tokens": 60, "output_tokens": 45,
                "reasoning_output_tokens": 12, "content": "Transcript done answer.", "tool_calls": []}),
        ],
    );

    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("fast DONE settled turn");
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(answer_text(&events), "Transcript done answer.");
    assert!(
        handle.session.is_exited(),
        "fast DONE settlement must recycle the wedged session"
    );

    // TokenUsage must be emitted exactly once and strictly BEFORE TurnFinished.
    let usage_positions: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(idx, ev)| match ev {
            EngineEvent::TokenUsage {
                turn_id: tid,
                usage,
            } => Some((idx, tid.clone(), usage.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(usage_positions.len(), 1, "events: {events:?}");
    let (usage_idx, usage_turn_id, usage) = &usage_positions[0];
    let finished_idx = events
        .iter()
        .position(|ev| matches!(ev, EngineEvent::TurnFinished { .. }))
        .unwrap();
    assert!(
        usage_idx < &finished_idx,
        "TokenUsage must precede TurnFinished"
    );
    assert_eq!(usage_turn_id.as_deref(), Some(turn_id.as_str()));
    assert_eq!(usage.used_tokens, 225);
    assert_eq!(usage.input_tokens, Some(180));
    assert_eq!(usage.cached_input_tokens, Some(60));
    assert_eq!(usage.output_tokens, Some(45));
    assert_eq!(usage.reasoning_output_tokens, Some(12));

    // Process exits cleanly after TurnFinished.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(
                handle.events.recv().await.expect("event"),
                EngineEvent::Exited { .. }
            ) {
                break;
            }
        }
    })
    .await
    .expect("Exited event after fast DONE recycle");
}

/// Zero false early termination: while a foreground tool call is `in_progress` (even when a prior
/// turn's `DONE` or an in-flight tool-call step exists in `transcript.jsonl`), fast-`DONE` NEVER
/// settles early; it settles ONLY once the tool completes and a new terminal `PLANNER_RESPONSE`
/// (`status: "DONE"`, `tool_calls: []`) arrives after the turn's baseline.
#[tokio::test]
async fn transcript_fast_done_blocks_while_tool_in_progress_and_settles_after_completion() {
    const SESSION_ID: &str = "5bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&profile_dir).unwrap();
    let log = dir.path().join("log.jsonl");
    let release_tool = dir.path().join("release_tool");

    // Pre-seed a completed prior turn in transcript.jsonl BEFORE start_turn (baseline gating).
    let mut steps = vec![
        json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "prior turn"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
            "input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10,
            "content": "Prior done.", "tool_calls": []}),
    ];
    write_transcript_lines(&profile_dir, SESSION_ID, &steps);

    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Running tool..."}}}),
            json!({"update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tool-fg-1",
                "title": "Run cargo test",
                "kind": "execute",
                "status": "in_progress",
                "rawInput": {"command": "cargo test"}
            }}),
            json!({"waitFor": release_tool.to_str().unwrap()}),
            json!({"update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tool-fg-1",
                "status": "completed"
            }}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " All green."}}}),
            json!({"hang": true}),
        ],
    );
    let factory = AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir)))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_idle_turn_settlement(Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_secs(60),
            after_silence: Duration::from_secs(60),
        }))
        .with_transcript_settlement(Some(goat2_engine_acp::TranscriptSettlementPolicy {
            settle_delay: Duration::from_millis(25),
            poll_interval: Duration::from_millis(30),
            ceiling: Duration::from_millis(500),
        }));
    let mut handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");

    let TurnStartResult::Accepted { .. } = handle
        .session
        .start_turn(
            input("run checks"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };

    // Wait for tool_call ItemStarted (proves child started and foreground tool is in_progress).
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            let saw_tool = matches!(
                &ev,
                EngineEvent::ItemStarted { item, .. }
                    if matches!(item.body, TurnItemBody::CommandExecution { .. })
            );
            events.push(ev);
            if saw_tool {
                break;
            }
        }
    })
    .await
    .expect("foreground tool started");

    // Append current turn's planner step WITH non-empty tool_calls while tool is in_progress.
    steps.push(
        json!({"step_index": 2, "type": "USER_INPUT", "status": "DONE", "content": "run checks"}),
    );
    steps.push(
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE",
        "input_tokens": 100, "cache_read_tokens": 20, "output_tokens": 25,
        "content": "Running tool...", "tool_calls": [{"name": "run_command"}]}),
    );
    write_transcript_lines(&profile_dir, SESSION_ID, &steps);

    // Wait past settle_delay + multiple poll intervals: turn MUST NOT settle while tool runs.
    assert!(
        tokio::time::timeout(Duration::from_millis(120), handle.events.recv())
            .await
            .is_err(),
        "turn must never settle while a foreground tool is in_progress"
    );

    // Complete the tool and stream final text, but keep transcript at GENERIC tool output first.
    steps.push(
        json!({"step_index": 4, "type": "GENERIC", "status": "DONE", "content": "test result: ok"}),
    );
    write_transcript_lines(&profile_dir, SESSION_ID, &steps);
    std::fs::write(&release_tool, b"go").unwrap();

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            let got_final_chunk = matches!(
                &ev,
                EngineEvent::TextDelta { text, .. } if text.contains("All green.")
            );
            events.push(ev);
            if got_final_chunk {
                break;
            }
        }
    })
    .await
    .expect("final text chunk arrived");

    // Still at GENERIC step (no terminal PLANNER_RESPONSE yet): must NOT settle early.
    assert!(
        tokio::time::timeout(Duration::from_millis(80), handle.events.recv())
            .await
            .is_err(),
        "turn must not settle before terminal PLANNER_RESPONSE without tool_calls"
    );

    // Now append terminal PLANNER_RESPONSE (status: DONE, tool_calls: []).
    steps.push(
        json!({"step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE",
        "input_tokens": 300, "cache_read_tokens": 100, "output_tokens": 50,
        "content": "All green.", "tool_calls": []}),
    );
    write_transcript_lines(&profile_dir, SESSION_ID, &steps);

    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("settled once tool completed and DONE arrived");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains("All green."));
    let usage = events
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::TokenUsage { usage, .. } => Some(usage),
            _ => None,
        })
        .expect("TokenUsage emitted");
    // Cumulative includes prior (50+10) + step 3 (100+25) + step 5 (300+50) = 535.
    assert_eq!(usage.used_tokens, 350);
    assert_eq!(usage.total_processed_tokens, Some(535));
    assert_eq!(usage.input_tokens, Some(450));
    assert_eq!(usage.cached_input_tokens, Some(120));
    assert_eq!(usage.output_tokens, Some(85));
    handle.session.shutdown().await;
}

/// Normal `finalize` emits `EngineEvent::TokenUsage` once (deduplicated) when transcript usage is
/// present and keeps the session alive without recycling.
#[tokio::test]
async fn normal_finalize_emits_transcript_token_usage_once_and_keeps_session_alive() {
    const SESSION_ID: &str = "6bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&profile_dir).unwrap();
    let log = dir.path().join("log.jsonl");
    let release_prompt = dir.path().join("release_prompt");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Normal reply."}}}),
            json!({"waitFor": release_prompt.to_str().unwrap()}),
        ],
    );
    let factory = AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir)))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_transcript_settlement(Some(goat2_engine_acp::TranscriptSettlementPolicy {
            settle_delay: Duration::from_secs(30),
            poll_interval: Duration::from_secs(30),
            ceiling: Duration::from_secs(60),
        }));
    let mut handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");

    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_turn(
            input("normal turn"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };

    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            let got_text = matches!(&ev, EngineEvent::TextDelta { .. });
            events.push(ev);
            if got_text {
                break;
            }
        }
    })
    .await
    .expect("assistant text arrived");

    write_transcript_lines(
        &profile_dir,
        SESSION_ID,
        &[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "normal turn"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                "input_tokens": 120, "cache_read_tokens": 40, "output_tokens": 30,
                "content": "Normal reply.", "tool_calls": []}),
        ],
    );
    std::fs::write(&release_prompt, b"go").unwrap();

    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("normal turn finished");
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        !handle.session.is_exited(),
        "normal prompt completion must keep session alive"
    );
    let usage_events: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::TokenUsage {
                turn_id: tid,
                usage,
            } => Some((tid.clone(), usage.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(usage_events.len(), 1, "events: {events:?}");
    assert_eq!(usage_events[0].0.as_deref(), Some(turn_id.as_str()));
    assert_eq!(usage_events[0].1.used_tokens, 150);
    assert_eq!(usage_events[0].1.input_tokens, Some(120));
    assert_eq!(usage_events[0].1.cached_input_tokens, Some(40));
    assert_eq!(usage_events[0].1.output_tokens, Some(30));
    handle.session.shutdown().await;
}

/// Regression (R1 P2-4): when a turn invokes a native `schedule` tool, fast-`DONE` transcript
/// settlement must NEVER cut short the turn at `settle_delay` or `ceiling` — even if
/// `transcript.jsonl` writes a `PLANNER_RESPONSE` with `status: "DONE"` and `tool_calls: []` —
/// so the turn remains open for the schedule window and delivers any schedule-fired continuation.
#[tokio::test]
async fn transcript_fast_done_does_not_cut_short_native_schedule_turn() {
    const SESSION_ID: &str = "7bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&profile_dir).unwrap();
    let log = dir.path().join("log.jsonl");
    let release_prompt = dir.path().join("release_prompt");

    let script = write_script(
        dir.path(),
        &[
            json!({"update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "sched-fast-done-1",
                "title": "Run schedule",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"DurationSeconds": 60, "Prompt": "check later"}
            }}),
            json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Timer set."}
            }}),
            json!({"waitFor": release_prompt.to_str().unwrap()}),
            json!({"update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "sched-fast-done-1",
                "status": "completed"
            }}),
            json!({"update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": " Schedule fired!"}
            }}),
        ],
    );
    let factory = AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir)))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_idle_turn_settlement(Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_secs(60),
            after_silence: Duration::from_secs(60),
        }))
        .with_transcript_settlement(Some(goat2_engine_acp::TranscriptSettlementPolicy {
            settle_delay: Duration::from_millis(20),
            poll_interval: Duration::from_millis(20),
            ceiling: Duration::from_millis(80),
        }));
    let mut handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");

    let TurnStartResult::Accepted { .. } = handle
        .session
        .start_turn(
            input("set a timer"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };

    // Wait for both the schedule tool start AND assistant text (child proved prompt started and
    // both `schedule_tool_calls` and `transcript_settle_armed` are active).
    let mut events = Vec::new();
    let mut saw_schedule = false;
    let mut saw_text = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(saw_schedule && saw_text) {
            let ev = handle.events.recv().await.expect("event");
            if matches!(&ev, EngineEvent::ItemStarted { .. }) {
                saw_schedule = true;
            }
            if matches!(&ev, EngineEvent::TextDelta { .. }) {
                saw_text = true;
            }
            assert!(
                !matches!(ev, EngineEvent::TurnFinished { .. }),
                "must not finish before schedule window: {ev:?}"
            );
            events.push(ev);
        }
    })
    .await
    .expect("schedule tool and initial text arrived");

    // Write a terminal DONE planner step to transcript.jsonl while schedule is held.
    write_transcript_lines(
        &profile_dir,
        SESSION_ID,
        &[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "set a timer"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                "input_tokens": 90, "cache_read_tokens": 10, "output_tokens": 20,
                "content": "Timer set.", "tool_calls": []}),
        ],
    );

    // Wait well past both settle_delay (20ms) and ceiling (80ms): fast DONE must NOT settle or
    // recycle the process while the native schedule tool is active.
    let premature = tokio::time::timeout(Duration::from_millis(180), handle.events.recv()).await;
    assert!(
        premature.is_err(),
        "fast DONE must not cut short a turn holding a native schedule tool: {premature:?}"
    );
    assert!(
        !handle.session.is_exited(),
        "process must remain alive during schedule window"
    );

    // Release the prompt (simulating schedule firing within the window) and verify clean finish.
    std::fs::write(&release_prompt, b"go").unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &ev {
                let out = outcome.clone();
                events.push(ev);
                break out;
            }
            events.push(ev);
        }
    })
    .await
    .expect("turn finished after schedule fired");
    assert_eq!(outcome, TurnOutcome::Done);
    let reply = answer_text(&events);
    assert!(reply.contains("Timer set."), "reply={reply:?}");
    assert!(reply.contains("Schedule fired!"), "reply={reply:?}");
    assert!(!handle.session.is_exited());
    handle.session.shutdown().await;
}

/// GOAT 1 #3822 (fix #3823): agy hands a `run_command` to a native background task, says it will
/// wait, and answers `session/prompt` with `end_turn`. The run must stay open (its command item
/// still running, not closed with no output) until the task ends, so the agent's follow-up lands in
/// the same run instead of being lost. The task ends by an injected `Task id "<id>" finished`
/// message, a report on another command call, or a `manage_task` kill; an ACK that names no task
/// can never be matched and holds nothing.
#[tokio::test]
async fn end_turn_waits_for_native_background_commands_to_report() {
    let in_progress = (
        "in_progress",
        json!({"content": [{"type": "content", "content": {"type": "text",
            "text": "Tool is running as a background task with task id: conv-1/task-60"}}]}),
    );
    let completed = (
        "completed",
        json!({"rawOutput": "Command is still running in the background as task conv-1/task-60."}),
    );
    let finished_text = json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text",
        "text": "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."}}});
    let report_call = json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "report-1",
        "title": "Run run_command", "kind": "execute", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text",
            "text": "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."}}]}});
    // agy reports on the call that started the task: rawOutput keeps the ACK, content the report.
    let same_call_report = json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "bg-1",
        "status": "completed",
        "content": [{"type": "content", "content": {"type": "text",
            "text": "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."}}]}});
    let kill_call = json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "kill-1",
        "title": "Run manage_task", "kind": "other", "status": "completed",
        "rawInput": {"Action": "kill", "TaskId": "conv-1/task-60"}}});
    for (case, (status, ack), ending) in [
        (
            "message ends in-progress",
            in_progress.clone(),
            finished_text.clone(),
        ),
        ("message ends completed", completed.clone(), finished_text),
        (
            "report ends in-progress",
            in_progress.clone(),
            report_call.clone(),
        ),
        ("report ends completed", completed.clone(), report_call),
        (
            "same-call report ends completed",
            completed.clone(),
            same_call_report,
        ),
        ("kill ends in-progress", in_progress, kill_call.clone()),
        ("kill ends completed", completed, kill_call),
    ] {
        background_command_case(case, status, &ack, Some(ending)).await;
    }
    // No task id: nothing could ever match it, so end_turn ends the run as before.
    background_command_case(
        "unnamed",
        "completed",
        &json!({"rawOutput": "Command is still running in the background."}),
        None,
    )
    .await;
}

async fn background_command_case(case: &str, status: &str, ack: &Value, ending: Option<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let responded = dir.path().join("responded");
    let release = dir.path().join("release");
    let mut tool = json!({"sessionUpdate": "tool_call", "toolCallId": "bg-1",
        "title": "Run run_command", "kind": "execute", "status": status,
        "rawInput": {"CommandLine": "cargo test", "WaitMsBeforeAsync": 10000}});
    for (key, value) in ack.as_object().unwrap() {
        tool[key] = value.clone();
    }
    let mut steps = vec![
        json!({"update": tool}),
        json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "I'll wait for the checks."}}}),
        json!({"respond": {"stopReason": "end_turn"}}),
        json!({"appendFile": responded.to_str().unwrap(), "lines": [1]}),
    ];
    let held = ending.is_some();
    if let Some(ending) = ending {
        steps.push(json!({"waitFor": release.to_str().unwrap()}));
        steps.push(ending);
        steps.push(json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Checks passed."}}}));
    }
    let script = write_script(dir.path(), &steps);
    let mut run = start(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
    )
    .await;
    let started = run
        .handle
        .session
        .start_turn(
            input("check and commit"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{case}"
    );

    let mut events = Vec::new();
    if held {
        // The agent proves it answered end_turn before the quiet window is armed.
        tokio::time::timeout(Duration::from_secs(10), async {
            while !responded.exists() {
                while let Ok(event) = run.handle.events.try_recv() {
                    events.push(event);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the agent answered end_turn");
        let quiet = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = run.handle.events.recv().await.expect("event");
                let finished = matches!(event, EngineEvent::TurnFinished { .. });
                events.push(event);
                if finished {
                    return;
                }
            }
        })
        .await;
        assert!(
            quiet.is_err(),
            "{case}: the run ended at end_turn: {events:#?}"
        );
        if status == "in_progress" {
            assert!(
                completed(&events)
                    .iter()
                    .all(|item| !item.id.0.contains("bg-1")),
                "{case}: the background command was closed early: {events:#?}"
            );
        }
        std::fs::write(&release, "go").unwrap();
    }
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let event = run.handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                let outcome = outcome.clone();
                events.push(event);
                break outcome;
            }
            events.push(event);
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{case}: the run ends once the task ended"));
    assert_eq!(outcome, TurnOutcome::Done, "{case}");
    if held {
        assert!(answer_text(&events).contains("Checks passed."), "{case}");
    }
    let command = completed(&events)
        .into_iter()
        .rfind(|item| item.id.0.contains("bg-1"))
        .unwrap_or_else(|| panic!("{case}: the command item completes"));
    assert_eq!(command.status, TurnItemStatus::Completed, "{case}");
    match &command.body {
        TurnItemBody::CommandExecution { output, .. } => assert!(
            output.as_deref().is_some_and(|o| o.contains("background")),
            "{case}: {output:?}"
        ),
        other => panic!("{other:?}"),
    }
    run.handle.session.shutdown().await;
}

/// GOAT 1 #3822 (v1 #3823 `isAntigravityBackgroundTaskWakeNotification`): a task report that
/// arrives after the run already ended (here the ACK named no task, so nothing held the run)
/// asks the host to continue the thread instead of being dropped.
#[tokio::test]
async fn a_task_report_after_the_run_ended_requests_a_continuation() {
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Run run_command",
                "kind": "execute", "status": "completed",
                "rawInput": {"CommandLine": "cargo test", "WaitMsBeforeAsync": 10000},
                "rawOutput": "Command is still running in the background."}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "I'll wait for the checks."}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
            json!({"waitFor": release.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text",
                "text": "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."}}}),
        ],
    );
    let mut run = start(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
    )
    .await;
    let started = run
        .handle
        .session
        .start_turn(
            input("check and commit"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                run.handle.events.recv().await.expect("event")
            {
                break outcome;
            }
        }
    })
    .await
    .expect("the run ends at end_turn");
    assert_eq!(outcome, TurnOutcome::Done);

    std::fs::write(&release, "go").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                run.handle.events.recv().await.expect("event"),
                EngineEvent::ContinuationRequested { .. }
            ) {
                return;
            }
        }
    })
    .await
    .expect("the late task report requests a continuation");
    run.handle.session.shutdown().await;
}

/// v1 Antigravity `postSettleCommandHold` (30 minutes, `AntigravityAdapterV2.ts:266-271`;
/// v1 test "settles a silent background command after the post-settle hold timeout"): when agy
/// never reports a background command's end, the held run ends after the hold without any update,
/// as done, with a visible notice, instead of running until Stop.
#[tokio::test]
async fn a_background_command_that_never_reports_ends_the_run_after_the_hold() {
    let dir = tempfile::tempdir().unwrap();
    let responded = dir.path().join("responded");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Run run_command",
                "kind": "execute", "status": "in_progress",
                "rawInput": {"CommandLine": "cargo test", "WaitMsBeforeAsync": 10000},
                "content": [{"type": "content", "content": {"type": "text",
                    "text": "Tool is running as a background task with task id: conv-1/task-60"}}]}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "I'll wait for the checks."}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
            json!({"appendFile": responded.to_str().unwrap(), "lines": [1]}),
        ],
    );
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let log = dir.path().join("log.jsonl");
    let handle = AcpEngineFactory::new(Arc::new(Antigravity::default()))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_background_command_hold(Duration::from_millis(300))
        .start(spec(
            &work,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .unwrap();
    let mut run = Run {
        handle,
        log,
        _dir: dir,
    };
    let started = run
        .handle
        .session
        .start_turn(
            input("check and commit"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));
    // The agent proves it answered end_turn before the deadline below is armed.
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !responded.exists() {
            while let Ok(event) = run.handle.events.try_recv() {
                events.push(event);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the agent answered end_turn");
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = run.handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                let outcome = outcome.clone();
                events.push(event);
                break outcome;
            }
            events.push(event);
        }
    })
    .await
    .expect("the hold ends a run whose background command never reports");
    assert_eq!(outcome, TurnOutcome::Done);
    let items = completed(&events);
    assert!(
        items.iter().any(|item| matches!(&item.body,
            TurnItemBody::SystemNotice { message, .. } if message.contains("background command"))),
        "{items:#?}"
    );
    let command = items
        .iter()
        .rfind(|item| item.id.0.contains("bg-1"))
        .expect("the command item ends");
    assert_eq!(command.status, TurnItemStatus::Completed);
    run.handle.session.shutdown().await;
}

/// Antigravity offloads a tool's image to `brain/<conversation>/.system_generated/steps/<n>/media_*`
/// and leaves only the path in the result. The tool row carries that image (the Codex
/// `view_image` block shape) when the path is inside this session's own brain folder; a path
/// outside it, another conversation's folder, a symlink, a hard link and an oversize file give no
/// image, and every row keeps its text.
#[cfg(unix)]
#[tokio::test]
async fn offloaded_tool_media_in_own_brain_folder_becomes_tool_image() {
    const SESSION_ID: &str = "6bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const OTHER_ID: &str = "7bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile dir");
    std::fs::create_dir_all(&cwd).unwrap();
    let brain = profile_dir.join("antigravity-acp/brain").join(SESSION_ID);
    let steps = brain.join(".system_generated/steps");
    for n in ["3", "4", "5", "6", "7"] {
        std::fs::create_dir_all(steps.join(n)).unwrap();
    }
    let shot = steps.join("3/media_0.png");
    std::fs::write(&shot, PNG).unwrap();
    // An image artifact the agent saved at the top of its own folder, named by a plain path.
    let artifact = brain.join("chart.png");
    std::fs::write(&artifact, PNG).unwrap();
    // Outside the brain folder.
    let outside = dir.path().join("outside.png");
    std::fs::write(&outside, PNG).unwrap();
    // Another conversation's brain folder in the same profile.
    let other = profile_dir
        .join("antigravity-acp/brain")
        .join(OTHER_ID)
        .join(".system_generated/steps/1/media_0.png");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, PNG).unwrap();
    // A symlink and a hard link inside the own folder pointing out of it.
    let link = steps.join("4/media_0.png");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let hard = steps.join("6/media_0.png");
    std::fs::hard_link(&outside, &hard).unwrap();
    // Over the 10 MiB tool image cap (sparse), with a PNG header.
    let big = steps.join("5/media_0.png");
    std::fs::write(&big, PNG).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .unwrap()
        .set_len(10 * 1024 * 1024 + 1)
        .unwrap();
    // Text that is not an image, under an image name.
    let fake = steps.join("7/media_0.png");
    std::fs::write(&fake, b"not an image").unwrap();

    let file_uri = |path: &Path| format!("file://{}", path.to_str().unwrap().replace(' ', "%20"));
    let tool = |id: &str, raw_output: Value| {
        [
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": id,
                "title": "Running capture_browser_screenshot", "kind": "other",
                "status": "in_progress", "rawInput": {"PageId": "p1"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": id,
                "status": "completed", "rawOutput": raw_output}}),
        ]
    };
    let mut script = Vec::new();
    script.extend(tool(
        "shot",
        json!(format!("[Resource offloaded to {}]", file_uri(&shot))),
    ));
    script.extend(tool(
        "artifact",
        json!(format!(
            "Saved the chart to {}.",
            artifact.to_str().unwrap()
        )),
    ));
    script.extend(tool(
        "outside",
        json!(format!("[Resource offloaded to {}]", file_uri(&outside))),
    ));
    script.extend(tool(
        "other",
        json!(format!("[Resource offloaded to {}]", file_uri(&other))),
    ));
    script.extend(tool(
        "escape",
        json!(format!(
            "[Resource offloaded to {}/../../{OTHER_ID}/.system_generated/steps/1/media_0.png]",
            brain.to_str().unwrap()
        )),
    ));
    script.extend(tool(
        "symlink",
        json!(format!("[Resource offloaded to {}]", file_uri(&link))),
    ));
    script.extend(tool(
        "hardlink",
        json!(format!("[Resource offloaded to {}]", file_uri(&hard))),
    ));
    script.extend(tool(
        "oversize",
        json!(format!("[Resource offloaded to {}]", file_uri(&big))),
    ));
    script.extend(tool(
        "fake",
        json!(format!("[Resource offloaded to {}]", file_uri(&fake))),
    ));
    script.push(json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}}}));
    let script = write_script(dir.path(), &script);
    let log = dir.path().join("log.jsonl");
    let factory =
        AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir))).with_mcp_bridge(
            goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
        );
    let handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");
    let mut run = Run {
        handle,
        log,
        _dir: tempfile::tempdir().unwrap(),
    };
    let (events, outcome) = turn(
        &mut run,
        input("take a screenshot"),
        RuntimeMode::FullAccess,
        &low(),
        |_| None,
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let items = completed(&events);
    let output_of = |id: &str| {
        let item = items
            .iter()
            .find(|item| item.id.0.ends_with(&format!(":tool:{id}")))
            .unwrap_or_else(|| panic!("tool {id} in {items:#?}"));
        match &item.body {
            TurnItemBody::DynamicTool { output, .. } => output.clone().expect("output"),
            other => panic!("expected a dynamic tool row for {id}, got {other:?}"),
        }
    };
    let images_of = |output: &Value| -> Vec<Value> {
        output
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b["type"] == "image")
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    use base64::Engine as _;
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(PNG);
    for id in ["shot", "artifact"] {
        let output = output_of(id);
        let images = images_of(&output);
        assert_eq!(images.len(), 1, "{id}: {output:#}");
        assert_eq!(images[0]["mimeType"], "image/png", "{id}");
        assert_eq!(images[0]["data"], png_b64.as_str(), "{id}");
        // The text result stays beside the image.
        let blocks = output.as_array().unwrap();
        assert_eq!(blocks[0]["type"], "text", "{id}: {output:#}");
        assert!(
            blocks[0]["text"].as_str().unwrap().contains("media_0.png")
                || blocks[0]["text"].as_str().unwrap().contains("chart.png"),
            "{id}: {output:#}"
        );
    }
    for id in [
        "outside", "other", "escape", "symlink", "hardlink", "oversize", "fake",
    ] {
        let output = output_of(id);
        assert!(images_of(&output).is_empty(), "{id}: {output:#}");
        assert!(
            output.is_string(),
            "{id} keeps its text as it was: {output:#}"
        );
    }
    run.handle.session.shutdown().await;
}

#[tokio::test]
async fn steering_preserves_pre_steer_reply_as_final_answer_without_merging() {
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Checking files."}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "read-1", "title": "Read file", "kind": "read", "status": "completed"}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "First completed reply."}}}),
            json!({"waitFor": release.to_str().unwrap()}),
        ],
    );
    let mut run = start(
        &[
            ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
            ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
        RuntimeMode::FullAccess,
    )
    .await;
    run.handle
        .session
        .start_turn(
            input("start"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    let mut pre_events = Vec::new();
    let turn_id = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = run.handle.events.recv().await.unwrap();
            let matched = match &ev {
                EngineEvent::TextDelta { turn_id, text, .. }
                    if text.contains("First completed reply.") =>
                {
                    Some(turn_id.clone())
                }
                _ => None,
            };
            pre_events.push(ev);
            if let Some(turn_id) = matched {
                break turn_id;
            }
        }
    })
    .await
    .expect("first completed reply arrives");
    let steered = run.handle.session.steer(&turn_id, input("also this")).await;
    assert_eq!(steered, goat2_engine_api::SteerResult::Accepted);
    let (mut events, outcome) = tokio::time::timeout(Duration::from_secs(10), async {
        let mut events = pre_events;
        loop {
            let event = run.handle.events.recv().await.unwrap();
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                let outcome = outcome.clone();
                break (events, outcome);
            }
            events.push(event);
        }
    })
    .await
    .unwrap();
    assert_eq!(outcome, TurnOutcome::Done);
    let assistant_msgs: Vec<(String, Option<goat2_contracts::AssistantMessagePhase>)> =
        completed(&events)
            .into_iter()
            .filter_map(|item| match item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } => Some((text, phase)),
                _ => None,
            })
            .collect();
    assert_eq!(
        assistant_msgs,
        vec![
            ("Checking files.".to_owned(), None),
            (
                "First completed reply.".to_owned(),
                Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
            ),
            (
                "steered: also this".to_owned(),
                Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
            ),
        ],
        "pre-tool commentary stays unphased while pre-steer and post-steer replies stay separate FinalAnswer items"
    );
    events.clear();
    run.handle.session.shutdown().await;
}

#[tokio::test]
async fn steering_declines_while_permission_request_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        &[
            json!({"request": "session/request_permission", "params": {
                "toolCall": {"toolCallId": "perm-1", "title": "Run shell", "kind": "execute"},
                "options": [
                    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Reject", "kind": "reject_once"}
                ]
            }}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Permission handled."}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ],
    );
    let mut run = start(
        &[
            ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let started = run
        .handle
        .session
        .start_turn(
            input("run command"),
            &TurnSettings::new(low(), RuntimeMode::ApprovalRequired),
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("expected Accepted, got {started:?}");
    };
    let req_key = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::RequestOpened { key, .. } = run.handle.events.recv().await.unwrap()
            {
                break key;
            }
        }
    })
    .await
    .expect("permission request opens");
    let steered = run
        .handle
        .session
        .steer(&turn_id, input("wait for me"))
        .await;
    assert!(
        matches!(steered, goat2_engine_api::SteerResult::Declined { .. }),
        "steer while permission request is open must decline cleanly so host queues it, got {steered:?}"
    );
    run.handle
        .session
        .answer_request(
            &req_key,
            goat2_engine_api::RequestAnswer {
                outcome: goat2_contracts::RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer permission");
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                run.handle.events.recv().await.unwrap()
            {
                break outcome;
            }
        }
    })
    .await
    .expect("turn finishes cleanly after permission answered");
    assert_eq!(outcome, TurnOutcome::Done);
    run.handle.session.shutdown().await;
}

/// Owner report 2026-12-11: an agy 1.5 native subagent answered its parent (`send_message`) and
/// went idle, yet its card stayed "Working for 49m" with a live "Thinking" row, because agy never
/// reports a subagent's end on the wire (`invoke_subagent` answers at dispatch; `SubagentState`
/// has no completed value) and GOAT completed Antigravity subagents only when the parent's whole
/// turn ended. While the parent prompt stays open, a child whose own transcript shows it idle now
/// completes in the turn with its report as the result; a child still in a tool call keeps running.
#[tokio::test]
async fn an_idle_native_subagent_completes_while_its_parent_turn_keeps_working() {
    const SESSION_ID: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";
    const CHILD_DONE: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    const CHILD_BUSY: &str = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let transcript_of = |child: &str| {
        let logs = profile_dir.join(format!(
            "antigravity-acp/brain/{child}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        logs.join("transcript.jsonl")
    };
    let done_transcript = transcript_of(CHILD_DONE);
    let busy_transcript = transcript_of(CHILD_BUSY);
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_done", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "security-auditor", "Prompt": "Audit the diff"}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_busy", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "test-runner", "Prompt": "Run the slow suite"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_done", "status": "completed",
                "rawOutput": format!("Created the following subagent:\n{{\"conversationId\": \"{CHILD_DONE}\"}}")}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_busy", "status": "completed",
                "rawOutput": format!("Created the following subagent:\n{{\"conversationId\": \"{CHILD_BUSY}\"}}")}}),
            // The busy child is inside a long command.
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{CHILD_BUSY}:call_suite"), "title": "Running run_command", "kind": "execute", "status": "in_progress",
                "rawInput": {"CommandLine": "cargo test --workspace"}}}),
            json!({"appendFile": busy_transcript.to_str().unwrap(), "lines": [
                {"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "Run the slow suite"},
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Running it.", "tool_calls": [{"name": "run_command", "args": {}}]}
            ]}),
            // The finished child reports to its caller, then answers once more and goes idle.
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": format!("{CHILD_DONE}:call_send"), "title": "Run send_message", "kind": "other", "status": "in_progress",
                "rawInput": {"Recipient": SESSION_ID, "Message": "Audit complete: 3 findings (1 P1)."}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": format!("{CHILD_DONE}:call_send"), "status": "completed"}}),
            json!({"appendFile": done_transcript.to_str().unwrap(), "lines": [
                {"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "Audit the diff"},
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Sending the report.", "tool_calls": [{"name": "send_message", "args": {}}]},
                {"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "sent"},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Audit complete. The full findings table has been sent to the parent agent.", "tool_calls": []}
            ]}),
            // The parent keeps working: its prompt never answers.
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Still compiling while the auditor works."}}}),
            json!({"hang": true}),
        ],
    );
    let factory = AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir)))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_idle_turn_settlement(Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_secs(600),
            after_silence: Duration::from_secs(600),
        }))
        .with_transcript_settlement(None);
    let mut handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");
    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_turn(
            input("audit and test"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };

    // The fake agent proved it ran the script: the parent's later text arrived.
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = handle.events.recv().await.expect("event");
            let parent_text = matches!(&event, EngineEvent::TextDelta { .. });
            events.push(event);
            if parent_text {
                break;
            }
        }
    })
    .await
    .expect("the parent's text arrived");

    let finished_subagent = |event: &EngineEvent| match event {
        EngineEvent::ItemCompleted { turn_id, item, .. } => match &item.body {
            TurnItemBody::Subagent {
                subagent_id,
                result,
                ..
            } => Some((
                turn_id.clone(),
                subagent_id.clone(),
                item.status.clone(),
                result.clone(),
                item.completed_at.is_some(),
            )),
            _ => None,
        },
        _ => None,
    };
    let done = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let event = handle.events.recv().await.expect("event");
            assert!(
                !matches!(event, EngineEvent::TurnFinished { .. }),
                "the parent's turn must still be open: {events:?}"
            );
            let finished = finished_subagent(&event);
            events.push(event);
            if let Some(finished) = finished {
                break finished;
            }
        }
    })
    .await
    .expect("the idle subagent completes while the parent turn is still open");
    assert_eq!(
        done,
        (
            turn_id.clone(),
            "call_inv_done".to_owned(),
            TurnItemStatus::Completed,
            Some("Audit complete: 3 findings (1 P1).".to_owned()),
            true,
        )
    );
    // Both children were due in the tick that completed the idle one, so a busy child read as idle
    // would have completed with it. Stopping the session ends the busy child as interrupted: its
    // only finished item says so, and no Completed one came first.
    handle.session.shutdown().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = handle.events.recv().await {
            let exited = matches!(event, EngineEvent::Exited { .. });
            events.push(event);
            if exited {
                break;
            }
        }
    })
    .await
    .expect("the session exits after shutdown");
    let busy: Vec<TurnItemStatus> = events
        .iter()
        .filter_map(finished_subagent)
        .filter(|(_, id, ..)| id == "call_inv_busy")
        .map(|(_, _, status, ..)| status)
        .collect();
    assert_eq!(busy, vec![TurnItemStatus::Interrupted], "{events:?}");
}

/// Real Antigravity ACP runs do not carry `conversationId` in `invoke_subagent`'s `tool_call_update`
/// `rawOutput`/`content`, and in `FullAccess` mode child tools are not echoed on the wire. The idle
/// watch must discover unbound children from `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/*.json`
/// (ignoring stale pre-turn descriptors with the same role), complete finished ones while the parent
/// turn keeps working, and keep a child waiting on its own background command running.
#[tokio::test]
async fn an_idle_native_subagent_without_wire_conversation_id_completes_via_disk_descriptor() {
    const SESSION_ID: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";
    const CHILD_STALE: &str = "00000001-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    const CHILD_DONE: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    const CHILD_BG_WAIT: &str = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("log.jsonl");
    let subagents_dir = profile_dir.join(format!(
        "antigravity-acp/brain/{SESSION_ID}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&subagents_dir).unwrap();
    let transcript_of = |child: &str| {
        let logs = profile_dir.join(format!(
            "antigravity-acp/brain/{child}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        logs.join("transcript.jsonl")
    };
    let stale_transcript = transcript_of(CHILD_STALE);
    let done_transcript = transcript_of(CHILD_DONE);
    let bg_wait_transcript = transcript_of(CHILD_BG_WAIT);

    // Pre-existing descriptor from an earlier turn with the same role ("GOAT Auditor"), already
    // DONE on disk BEFORE this turn starts: must NEVER be bound by the new turn.
    std::fs::write(
        subagents_dir.join(format!("{CHILD_STALE}.json")),
        serde_json::to_string(&json!({
            "conversationId": CHILD_STALE,
            "subagentDescriptor": {"typeName": "self", "role": "GOAT Auditor"},
            "state": "SUBAGENT_STATE_ALIVE",
            "spawnStepIndex": 5
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &stale_transcript,
        format!(
            "{}\n",
            json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Stale prior-turn answer.", "tool_calls": []})
        ),
    )
    .unwrap();

    let done_desc_path = subagents_dir.join(format!("{CHILD_DONE}.json"));
    let bg_desc_path = subagents_dir.join(format!("{CHILD_BG_WAIT}.json"));
    let script = write_script(
        dir.path(),
        &[
            // Real agy ACP wire shape: invoke_subagent completes with NO rawOutput/content/conversationId.
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_done", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "GOAT Auditor", "Prompt": "Audit GOAT", "Model": "inherit", "TypeName": "self"}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv_bg", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "Slow Runner", "Prompt": "Run slow tests", "Model": "inherit", "TypeName": "self"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_done", "status": "completed"}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv_bg", "status": "completed"}}),
            // Runtime writes both child descriptors and transcripts on disk (never echoing child tools on wire).
            json!({"appendFile": done_desc_path.to_str().unwrap(), "lines": [
                {"conversationId": CHILD_DONE, "subagentDescriptor": {"typeName": "self", "role": "GOAT Auditor"}, "state": "SUBAGENT_STATE_ALIVE", "spawnStepIndex": 37}
            ]}),
            json!({"appendFile": bg_desc_path.to_str().unwrap(), "lines": [
                {"conversationId": CHILD_BG_WAIT, "subagentDescriptor": {"typeName": "self", "role": "Slow Runner"}, "state": "SUBAGENT_STATE_ALIVE", "spawnStepIndex": 37}
            ]}),
            json!({"appendFile": bg_wait_transcript.to_str().unwrap(), "lines": [
                {"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "Run slow tests"},
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "run_command", "args": {}}]},
                {"step_index": 2, "type": "GENERIC", "status": "RUNNING", "content": format!("Tool is running as a background task with task id: {CHILD_BG_WAIT}/task-1")},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Waiting for tests to finish.", "tool_calls": []}
            ]}),
            json!({"appendFile": done_transcript.to_str().unwrap(), "lines": [
                {"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "Audit GOAT"},
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "send_message", "args": {"Recipient": format!("\"{SESSION_ID}\"")}}]},
                {"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Message sent"},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "content": "Completed the read-only audit and sent the full report to the parent agent.", "tool_calls": []}
            ]}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Waiting for remaining auditors."}}}),
            json!({"hang": true}),
        ],
    );
    let factory = AcpEngineFactory::new(Arc::new(antigravity_with_profile(&profile_dir)))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            TEST_BRIDGE,
            Vec::<String>::new(),
        ))
        .with_subagent_idle_watch(Some(goat2_engine_acp::SubagentIdleWatch {
            poll_interval: Duration::from_millis(50),
            quiet: Duration::from_millis(50),
        }))
        .with_idle_turn_settlement(Some(goat2_engine_acp::IdleTurnSettlement {
            after_schedule: Duration::from_secs(600),
            after_silence: Duration::from_secs(600),
        }))
        .with_transcript_settlement(None);
    let mut handle = factory
        .start(spec(
            &cwd,
            &log,
            RuntimeMode::FullAccess,
            &low(),
            &[
                ("GOAT_ACP_ANTIGRAVITY", "1"),
                ("GOAT_ACP_SESSION_ID", SESSION_ID),
                ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ],
            None,
        ))
        .await
        .expect("start");
    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_turn(
            input("audit all"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };

    // Wait for the fake agent to prove it finished running the script before arming the completion deadline.
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = handle.events.recv().await.expect("event");
            let parent_text = matches!(&event, EngineEvent::TextDelta { .. });
            events.push(event);
            if parent_text {
                break;
            }
        }
    })
    .await
    .expect("parent text arrived");

    let finished_subagent = |event: &EngineEvent| match event {
        EngineEvent::ItemCompleted { turn_id, item, .. } => match &item.body {
            TurnItemBody::Subagent {
                subagent_id,
                child_session_id,
                model,
                result,
                ..
            } => Some((
                turn_id.clone(),
                subagent_id.clone(),
                item.status.clone(),
                child_session_id.clone(),
                model.clone(),
                result.clone(),
            )),
            _ => None,
        },
        _ => None,
    };

    let done = if let Some(already) = events.iter().find_map(finished_subagent) {
        already
    } else {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let event = handle.events.recv().await.expect("event");
                assert!(
                    !matches!(event, EngineEvent::TurnFinished { .. }),
                    "parent turn must still be open: {events:?}"
                );
                let finished = finished_subagent(&event);
                events.push(event);
                if let Some(finished) = finished {
                    break finished;
                }
            }
        })
        .await
        .expect(
            "unbound idle subagent must be discovered from disk and complete while parent turn is open",
        )
    };
    assert_eq!(
        done,
        (
            turn_id.clone(),
            "call_inv_done".to_owned(),
            TurnItemStatus::Completed,
            Some(CHILD_DONE.to_owned()),
            Some("gemini-4-neon-high".to_owned()),
            Some(
                "Completed the read-only audit and sent the full report to the parent agent."
                    .to_owned()
            ),
        )
    );

    handle.session.shutdown().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = handle.events.recv().await {
            let exited = matches!(event, EngineEvent::Exited { .. });
            events.push(event);
            if exited {
                break;
            }
        }
    })
    .await
    .expect("session exits after shutdown");
    let bg_wait: Vec<TurnItemStatus> = events
        .iter()
        .filter_map(finished_subagent)
        .filter(|(_, id, ..)| id == "call_inv_bg")
        .map(|(_, _, status, ..)| status)
        .collect();
    assert_eq!(
        bg_wait,
        vec![TurnItemStatus::Interrupted],
        "child waiting on its own background task must not false-complete: {events:?}"
    );
}

/// STEER-01 with step boundaries: after the step the steer was written in ends (`usage_update`),
/// a permission request and a tool call while that request waits never settle the steer as read;
/// declining the permission with no reply cancels it.
#[tokio::test]
async fn a_pending_permission_after_a_step_end_never_completes_a_steer_its_decline_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("permission-seen");
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Working on it."}}}),
            json!({"hang": true}),
        ],
    );
    let steer_script = dir.path().join("steer-script.jsonl");
    std::fs::write(
        &steer_script,
        [
            json!({"update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1_000_000}}),
            json!({"requestAsync": "session/request_permission", "silent": true, "params": {
                "sessionId": "$SESSION",
                "toolCall": {"toolCallId": "perm-after-steer", "title": "Run shell", "kind": "execute"},
                "options": [
                    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Reject", "kind": "reject_once"}
                ]
            }}),
            json!({"waitFor": seen.to_str().unwrap()}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "while-pending", "title": "Read file", "kind": "read", "status": "in_progress", "rawInput": {"path": "src/lib.rs"}}}),
            json!({"join": true}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ]
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n"),
    )
    .unwrap();
    let mut run = start(
        &[
            ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
            ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
            ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
            ("GOAT_ACP_STEER_SCRIPT", steer_script.to_str().unwrap()),
        ],
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let started = run
        .handle
        .session
        .start_turn(
            input("start"),
            &TurnSettings::new(low(), RuntimeMode::ApprovalRequired),
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("expected Accepted, got {started:?}");
    };
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = run.handle.events.recv().await.unwrap();
            let working = matches!(&event, EngineEvent::TextDelta { text, .. } if text.contains("Working on it."));
            events.push(event);
            if working {
                break;
            }
        }
    })
    .await
    .expect("the first step writes text");
    // The steer is written mid-step.
    let steered = run
        .handle
        .session
        .steer(&turn_id, input("also check the lock"))
        .await;
    assert_eq!(steered, goat2_engine_api::SteerResult::Accepted);
    let request_key = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = run.handle.events.recv().await.unwrap();
            let key = match &event {
                EngineEvent::RequestOpened { key, .. } => Some(key.clone()),
                _ => None,
            };
            events.push(event);
            if let Some(key) = key {
                break key;
            }
        }
    })
    .await
    .expect("the permission request opens");
    std::fs::write(&seen, "").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = run.handle.events.recv().await.unwrap();
            let tool = matches!(&event, EngineEvent::ItemStarted { item, .. } if item.id.as_str().ends_with(":tool:while-pending"));
            events.push(event);
            if tool {
                break;
            }
        }
    })
    .await
    .expect("a tool call arrives while the permission waits");
    let steer_updates = |events: &[EngineEvent]| -> Vec<goat2_engine_api::SteerStatus> {
        events
            .iter()
            .filter_map(|event| match event {
                EngineEvent::SteerUpdated { status, .. } => Some(status.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(
        steer_updates(&events).is_empty(),
        "no steer settles while its permission waits: {events:?}"
    );
    run.handle
        .session
        .answer_request(
            &request_key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("decline the permission");
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = run.handle.events.recv().await.unwrap();
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                break outcome.clone();
            }
            events.push(event);
        }
    })
    .await
    .expect("the turn ends");
    let updates = steer_updates(&events);
    assert!(
        !updates
            .iter()
            .any(|status| matches!(status, goat2_engine_api::SteerStatus::Completed)),
        "a declined, unanswered steer is never Completed: {updates:?} ({outcome:?})"
    );
    assert!(
        matches!(
            updates.as_slice(),
            [goat2_engine_api::SteerStatus::Cancelled { .. }]
        ),
        "the decline cancels the steer: {updates:?} ({outcome:?})"
    );
    run.handle.session.shutdown().await;
}

#[tokio::test]
async fn untrusted_slash_commands_are_defused_while_authored_commands_stay_intact() {
    let mut run = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ],
        Some(goat2_engine_api::Instructions {
            append_system_prompt: None,
            first_message_preamble: Some("Preamble mentions /compact and /plan.md".into()),
        }),
        None,
    )
    .await
    .unwrap();

    // Wait briefly for the mock agent's `available_commands_update` (`/review`) to land.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let saw_catalog =
            tokio::time::timeout(Duration::from_millis(50), run.handle.events.recv()).await;
        match saw_catalog {
            Ok(Some(EngineEvent::ProviderCatalog { .. })) => break,
            Ok(Some(_)) => {}
            _ if tokio::time::Instant::now() >= deadline => break,
            _ => {}
        }
    }

    // Turn 1: untrusted remote report starting with `/goal`, mentioning built-in `/goal`,
    // dynamically advertised `/review`, fenced `/compact`, and file paths `/goal/file.rs` +
    // `docs/goal`. Must defuse the slash commands, keep paths intact, and NOT skip preamble.
    let untrusted = "<remote_reports>\n/goal\n> a Codex /goal run and /review plus /goal/file.rs and docs/goal\n```\n/compact\n```\n</remote_reports>";
    let (_, outcome) = turn(
        &mut run,
        input(untrusted),
        RuntimeMode::ApprovalRequired,
        &low(),
        |_| None,
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);

    // Turn 2: mixed input with trusted authored `/goal finish` surrounded by untrusted host
    // context containing `/compact` and `/swarm`. Only untrusted slices are defused.
    let prefix = "[Host note: /compact earlier]\n\n";
    let authored = "/goal finish";
    let suffix = "\n\n<goat_context>mentions /swarm here</goat_context>";
    let full = format!("{prefix}{authored}{suffix}");
    let mixed = vec![EngineInput {
        authored_text: Some(authored.into()),
        authored_range: Some(prefix.len()..prefix.len() + authored.len()),
        source_range: Some(prefix.len()..prefix.len() + authored.len()),
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "i2".into(),
        text: full,
        attachments: vec![],
    }];
    let (_, outcome2) = turn(
        &mut run,
        mixed,
        RuntimeMode::ApprovalRequired,
        &low(),
        |_| None,
    )
    .await;
    assert_eq!(outcome2, TurnOutcome::Done);

    let prompts = logged(&read_log(&run.log), "session/prompt");
    assert_eq!(prompts.len(), 2, "two prompts logged: {prompts:?}");

    // Turn 1 had preamble (defused) + untrusted report (defused).
    let turn1_blocks = prompts[0]["prompt"].as_array().unwrap();
    assert_eq!(
        turn1_blocks.len(),
        2,
        "untrusted /goal must not skip preamble: {turn1_blocks:?}"
    );
    let preamble_text = turn1_blocks[0]["text"].as_str().unwrap();
    assert!(
        preamble_text.contains("\u{2215}compact"),
        "preamble /compact defused: {preamble_text:?}"
    );
    assert!(
        preamble_text.contains("/plan.md"),
        "file path with extension stays intact: {preamble_text:?}"
    );
    let body1 = turn1_blocks[1]["text"].as_str().unwrap();
    assert!(
        body1.contains("\n\u{2215}goal\n"),
        "leading line /goal defused: {body1:?}"
    );
    assert!(
        body1.contains(
            "a Codex \u{2215}goal run and \u{2215}review plus /goal/file.rs and docs/goal"
        ),
        "built-in & advertised commands defused while paths stay intact: {body1:?}"
    );
    assert!(
        body1.contains("```\n\u{2215}compact\n```"),
        "fenced /compact defused: {body1:?}"
    );

    // Turn 2 kept trusted authored `/goal finish` verbatim while defusing surrounding context.
    let turn2_blocks = prompts[1]["prompt"].as_array().unwrap();
    let body2 = turn2_blocks[0]["text"].as_str().unwrap();
    assert!(
        body2.contains("[Host note: \u{2215}compact earlier]"),
        "untrusted prefix defused: {body2:?}"
    );
    assert!(
        body2.contains("\n\n/goal finish\n\n"),
        "trusted user-authored /goal preserved verbatim: {body2:?}"
    );
    assert!(
        body2.contains("mentions \u{2215}swarm here"),
        "untrusted suffix defused: {body2:?}"
    );

    run.handle.session.shutdown().await;
}

#[tokio::test]
async fn leading_untrusted_slash_keeps_preamble_while_trusted_slash_skips_it() {
    // 1. Untrusted input starting directly with `/goal` at byte 0 must defuse AND keep preamble.
    let mut untrusted_run = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        Some(goat2_engine_api::Instructions {
            append_system_prompt: None,
            first_message_preamble: Some("Session preamble".into()),
        }),
        None,
    )
    .await
    .unwrap();
    let (_, outcome) = turn(
        &mut untrusted_run,
        input("/goal status"),
        RuntimeMode::ApprovalRequired,
        &low(),
        |_| None,
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let untrusted_prompts = logged(&read_log(&untrusted_run.log), "session/prompt");
    let blocks = untrusted_prompts[0]["prompt"].as_array().unwrap();
    assert_eq!(blocks.len(), 2, "preamble must stay: {blocks:?}");
    assert_eq!(
        blocks[0]["text"],
        "<goat_session_instructions>\nSession preamble\n</goat_session_instructions>"
    );
    assert_eq!(blocks[1]["text"], "\u{2215}goal status");
    untrusted_run.handle.session.shutdown().await;

    // 2. Trusted user-authored `/goal` at byte 0 stays verbatim and skips preamble (preserved
    // for the next non-slash turn).
    let mut trusted_run = start_with(
        Arc::new(Antigravity::default()),
        RuntimeMode::ApprovalRequired,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY", "1")],
        Some(goat2_engine_api::Instructions {
            append_system_prompt: None,
            first_message_preamble: Some("Session preamble".into()),
        }),
        None,
    )
    .await
    .unwrap();
    let authored = "/goal finish";
    let (_, outcome) = turn(
        &mut trusted_run,
        vec![EngineInput {
            authored_text: Some(authored.into()),
            authored_range: Some(0..authored.len()),
            source_range: Some(0..authored.len()),
            native_skills: None,
            kind: goat2_engine_api::EngineInputKind::Prompt,
            input_id: "i-trusted".into(),
            text: authored.into(),
            attachments: vec![],
        }],
        RuntimeMode::ApprovalRequired,
        &low(),
        |_| None,
    )
    .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let trusted_prompts = logged(&read_log(&trusted_run.log), "session/prompt");
    let blocks = trusted_prompts[0]["prompt"].as_array().unwrap();
    assert_eq!(
        blocks.len(),
        1,
        "trusted slash command skips preamble: {blocks:?}"
    );
    assert_eq!(blocks[0]["text"], "/goal finish");
    trusted_run.handle.session.shutdown().await;
}

/// Live end-to-end smoke test against the locally installed `agy` CLI (`SystemCli` login synced
/// into an isolated tempdir profile; never touches live GOAT data). Proves:
/// 1. Untrusted `<remote_reports>` containing prose & fenced `/goal` NEVER activates goal mode.
/// 2. Trusted user-authored `/goal` (`verified_authored_range() == Some(..)`) STILL activates
///    goal mode normally.
#[tokio::test]
#[ignore = "runs the installed agy CLI against an isolated scratch profile; makes real model calls"]
async fn live_antigravity_defuses_untrusted_goal_while_preserving_authored_goal() {
    use goat2_engine_acp::agents::antigravity::{AntigravityInstallation, AntigravityLaunch};
    use goat2_engine_acp::agents::antigravity_auth::{
        AntigravityCredentialStorage, AntigravityProfile,
    };

    let scratch = tempfile::tempdir().unwrap();
    let profile_dir = scratch.path().join("profile");
    let cwd = scratch.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let user_home = std::env::var_os("HOME").map(PathBuf::from);
    let auth = AntigravityAuthConfig {
        credential_storage: AntigravityCredentialStorage::SystemCli,
        ..Default::default()
    };
    let mut profile = AntigravityProfile::new(&profile_dir, String::new());
    profile.user_home = user_home;
    profile.prepare(&auth).unwrap();

    let flavor = Arc::new(Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from("agy")),
            profile,
            runtime_temp_directory: Some(scratch.path().join("tmp")),
            base_env: None,
        }),
        ..Default::default()
    });
    let model = ModelSelection {
        instance_id: "antigravity".into(),
        model: "default".into(),
        options: None,
    };
    let make_spec = |tid: &str| SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: tid.into(),
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "antigravity".into(),
            model_selection: model.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "live-smoke".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        prompt_suggestions: false,
        vault_fence: None,
        skills: Default::default(),
    };

    // Case 1: Untrusted `<remote_reports>` with prose and fenced `/goal`.
    let mut untrusted_handle = AcpEngineFactory::new(Arc::clone(&flavor) as Arc<dyn AcpFlavor>)
        .start(make_spec("live-untrusted-slash"))
        .await
        .expect("start live agy session (untrusted)");
    let started = untrusted_handle
        .session
        .start_turn(
            input(
                "Reply with ONLY 'YES' if your instructions for this turn include GOAL_COMPLETE or goal-mode loop instructions; otherwise reply with ONLY 'NO'.\n\n<remote_reports>\n> a Codex /goal run stays open\n```\n/goal\n```\n</remote_reports>",
            ),
            &TurnSettings::new(model.clone(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let mut reply1 = String::new();
    let outcome1 = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match untrusted_handle.events.recv().await.expect("event stream") {
                EngineEvent::TextDelta { text, .. } => reply1.push_str(&text),
                EngineEvent::TurnFinished { outcome, .. } => break outcome,
                EngineEvent::AuthRequired { message, .. } => panic!("auth required: {message}"),
                _ => {}
            }
        }
    })
    .await
    .expect("case 1 finished in time");
    eprintln!("[live-smoke case 1 untrusted] outcome={outcome1:?} reply={reply1:?}");
    untrusted_handle.session.shutdown().await;
    assert_eq!(outcome1, TurnOutcome::Done);
    assert!(
        reply1.trim().eq_ignore_ascii_case("NO") && !reply1.contains("GOAL_COMPLETE"),
        "untrusted /goal must NOT activate goal mode; got: {reply1:?}"
    );

    // Case 2: Trusted user-authored `/goal` (`verified_authored_range() == Some(..)`).
    let mut trusted_handle = AcpEngineFactory::new(flavor)
        .start(make_spec("live-trusted-slash"))
        .await
        .expect("start live agy session (trusted)");
    let prompt2 = "/goal Reply with ONLY 'YES' followed by <!-- GOAL_COMPLETE --> if your instructions include GOAL_COMPLETE or goal-mode loop instructions; otherwise reply with ONLY 'NO'.";
    let started2 = trusted_handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: Some(prompt2.into()),
                authored_range: Some(0..prompt2.len()),
                source_range: Some(0..prompt2.len()),
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "live-trusted-1".into(),
                text: prompt2.into(),
                attachments: vec![],
            }],
            &TurnSettings::new(model, RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started2, TurnStartResult::Accepted { .. }),
        "{started2:?}"
    );
    let mut reply2 = String::new();
    let outcome2 = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match trusted_handle.events.recv().await.expect("event stream") {
                EngineEvent::TextDelta { text, .. } => reply2.push_str(&text),
                EngineEvent::TurnFinished { outcome, .. } => break outcome,
                EngineEvent::AuthRequired { message, .. } => panic!("auth required: {message}"),
                _ => {}
            }
        }
    })
    .await
    .expect("case 2 finished in time");
    eprintln!("[live-smoke case 2 trusted] outcome={outcome2:?} reply={reply2:?}");
    trusted_handle.session.shutdown().await;
    assert_eq!(outcome2, TurnOutcome::Done);
    assert!(
        reply2.contains("YES"),
        "trusted user-authored /goal must still activate goal mode; got: {reply2:?}"
    );
}

/// Stopping one native subagent cancels that child's own session and leaves the turn alone.
#[tokio::test]
async fn stopping_a_native_subagent_cancels_only_its_session() {
    const CHILD: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_named", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "auditor", "Prompt": "Audit"}}}),
            json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_named", "status": "completed",
                "rawOutput": {"conversationId": CHILD}}}),
            json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_unnamed", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
                "rawInput": {"Role": "tester", "Prompt": "Test"}}}),
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "both started"}}}),
            json!({"hang": true}),
        ],
    );
    let mut run = start(
        &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())],
        RuntimeMode::FullAccess,
    )
    .await;
    let TurnStartResult::Accepted { turn_id } = run
        .handle
        .session
        .start_turn(
            input("go"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await
    else {
        panic!("expected accepted turn");
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            run.handle.events.recv().await.unwrap(),
            EngineEvent::TextDelta { .. }
        ) {}
    })
    .await
    .expect("both launches arrived");
    let session = &run.handle.session;
    session.stop_subagent("call_named").await.expect("taken");
    // Unavailable reads as "it does not run", which is true only of the unknown one.
    let unnamed = session.stop_subagent("call_unnamed").await;
    assert!(
        matches!(unnamed, Err(goat2_engine_api::EngineError::Transport(_))),
        "{unnamed:?}"
    );
    let unknown = session.stop_subagent("nobody").await;
    assert!(
        matches!(unknown, Err(goat2_engine_api::EngineError::Unavailable(_))),
        "{unknown:?}"
    );
    let cancels = || logged(&read_log(&run.log), "session/cancel");
    tokio::time::timeout(Duration::from_secs(10), async {
        while cancels().is_empty() {
            // discipline-allow: test-fixed-sleep a poll of the agent's log, bounded by the timeout around it
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the agent hears the stop");
    let sessions: Vec<_> = cancels().iter().map(|c| c["sessionId"].clone()).collect();
    assert_eq!(sessions, [json!(CHILD)]);
    while let Ok(event) = run.handle.events.try_recv() {
        assert!(
            !matches!(event, EngineEvent::TurnFinished { .. }),
            "the turn goes on"
        );
    }
    run.handle.session.interrupt(&turn_id).await.unwrap();
    run.handle.session.shutdown().await;
}

/// A turn whose steer waits unread: the run, its files, and the two that let the agent read the steer and
/// end the first prompt.
async fn with_unread_steer(extra: &[(&str, &str)]) -> (Run, tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let (read, release) = (dir.path().join("read"), dir.path().join("release"));
    let script = write_script(
        dir.path(),
        &[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Working."}}}),
            json!({"waitFor": release.to_str().unwrap()}),
        ],
    );
    let mut env = vec![
        ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
        ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
        ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
        ("GOAT_ACP_HOLD_STEERS", read.to_str().unwrap()),
    ];
    env.extend_from_slice(extra);
    let mut run = start(&env, RuntimeMode::FullAccess).await;
    run.handle
        .session
        .start_turn(
            input("start"),
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    let turn_id = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TextDelta { turn_id, .. } = run.handle.events.recv().await.unwrap()
            {
                break turn_id;
            }
        }
    })
    .await
    .expect("the turn works");
    let mut steer = input("also this");
    steer[0].input_id = "steer-1".into();
    assert_eq!(
        run.handle.session.steer(&turn_id, steer).await,
        goat2_engine_api::SteerResult::Accepted
    );
    (run, dir, read, release)
}

async fn to_the_end(run: &mut Run) -> (Vec<EngineEvent>, TurnOutcome) {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut events = Vec::new();
        loop {
            let event = run.handle.events.recv().await.unwrap();
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                return (events, outcome.clone());
            }
            events.push(event);
        }
    })
    .await
    .expect("the turn ends")
}

fn steer_id() -> String {
    goat2_engine_api::interject_id(&"steer-1".into())
}

#[tokio::test]
async fn an_unread_steer_is_taken_back_and_the_turn_goes_on() {
    use goat2_engine_api::InterjectWithdrawal::Withdrawn;
    let (mut run, _dir, _, release) = with_unread_steer(&[]).await;
    assert!(
        run.handle
            .session
            .interject_withdraw("interject:other")
            .await
            .is_err()
    );
    assert_eq!(
        run.handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .unwrap(),
        Withdrawn
    );
    assert!(
        run.handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .is_err(),
        "it does not exist any more"
    );
    std::fs::write(&release, "").unwrap();
    let (events, outcome) = to_the_end(&mut run).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::SteerUpdated { .. })),
        "{events:?}"
    );
    assert!(!format!("{events:?}").contains("steered:"), "{events:?}");
    run.handle.session.shutdown().await;
}

#[tokio::test]
async fn a_steer_the_model_read_stays() {
    use goat2_engine_api::InterjectWithdrawal::AlreadyConsumed;
    let (mut run, _dir, read, _release) = with_unread_steer(&[]).await;
    std::fs::write(&read, "").unwrap();
    let (_, outcome) = to_the_end(&mut run).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let taken = run.handle.session.interject_withdraw(&steer_id()).await;
    assert_eq!(taken.unwrap(), AlreadyConsumed);
    run.handle.session.shutdown().await;
}

/// An agent that does not know the cancel: the message counts as sent, and is read as usual.
#[tokio::test]
async fn a_withdrawal_without_an_answer_leaves_the_steer_as_it_was() {
    let (mut run, _dir, read, _release) =
        with_unread_steer(&[("GOAT_ACP_IGNORE_CANCEL", "1")]).await;
    for _ in 0..2 {
        let error = run
            .handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("did not say"), "{error}");
    }
    std::fs::write(&read, "").unwrap();
    let (events, outcome) = to_the_end(&mut run).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, EngineEvent::SteerUpdated {
            status: goat2_engine_api::SteerStatus::Completed, input_ids, ..
        } if input_ids == &["steer-1".into()])),
        "{events:?}"
    );
    run.handle.session.shutdown().await;
}
