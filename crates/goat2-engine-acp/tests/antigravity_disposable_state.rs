//! What Antigravity leaves behind, against the offline ACP mock: the files of a session made for one
//! answer, a history the model refuses for good, and a fork from a session of another account.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, ModelSelection, ProviderInstanceId, RuntimeMode,
    ThreadId,
};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityProfile,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint,
    NativeForkSpec, ProviderTarget, SessionSpec, TextGenerationRequest, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use serde_json::{Value, json};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
const SESSION: &str = "5d2c7b1a-3e4f-4a6b-9c8d-1e2f3a4b5c6d";
const OTHER: &str = "11111111-1111-4111-8111-111111111111";

fn factory(profile: &Path) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(Antigravity {
        auth: AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "fake-key".into(),
            ..Default::default()
        },
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: MOCK.into(),
                harness_path: None,
                version: Some("1.5.28".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(profile, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    }))
}

fn target(log: &Path, home: Option<&Path>, env: &[(&str, &str)]) -> ProviderTarget {
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    vars.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
    vars.insert("GOAT_ACP_SESSION_ID".into(), SESSION.into());
    vars.insert(
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        log.to_string_lossy().into_owned(),
    );
    ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: vars,
        }),
        home: home.map(Path::to_path_buf),
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

/// The methods (and params) the agent was asked.
fn requests(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn asked(log: &Path, method: &str) -> usize {
    requests(log)
        .iter()
        .filter(|r| r["method"] == method)
        .count()
}

/// Every path below the profile's data folder that names `id`.
fn files_of(profile: &Path, id: &str) -> Vec<String> {
    let data = profile.join("antigravity-acp");
    let mut found = Vec::new();
    for folder in ["conversations", "annotations", "brain", "goat-one-off"] {
        for entry in std::fs::read_dir(data.join(folder)).into_iter().flatten() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if name.starts_with(id) || name.starts_with(".goat") {
                found.push(format!("{folder}/{name}"));
            }
        }
    }
    found.sort();
    found
}

fn title_request(cwd: &Path) -> TextGenerationRequest {
    TextGenerationRequest {
        thread_id: Some(ThreadId::new("thr_title")),
        model: "default".into(),
        reasoning_effort: None,
        prompt: "Generate a title.".into(),
        output_schema: json!({"type": "object", "required": ["title"]}),
        cwd: cwd.to_path_buf(),
        timeout: Duration::from_secs(20),
    }
}

/// A person's conversation in the same profile.
fn other_conversation(profile: &Path) -> Vec<String> {
    let data = profile.join("antigravity-acp");
    std::fs::create_dir_all(data.join("conversations")).unwrap();
    std::fs::create_dir_all(data.join("brain").join(OTHER)).unwrap();
    std::fs::write(data.join(format!("conversations/{OTHER}.db")), "mine").unwrap();
    files_of(profile, OTHER)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

/// `agy` cannot delete a session: a title's files go with it, a person's conversation stays.
#[tokio::test]
async fn a_text_generation_session_leaves_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let log = dir.path().join("log.jsonl");
    let mine = other_conversation(&profile);
    let answer = factory(&profile)
        .generate_text(
            &target(
                &log,
                None,
                &[
                    ("GOAT_ACP_ANTIGRAVITY_KEEPS_FILES", "1"),
                    ("GOAT_ACP_PROMPT_RESPONSE_TEXT", "{\"title\":\"T\"}"),
                ],
            ),
            title_request(dir.path()),
        )
        .await
        .unwrap();
    assert_eq!(answer, json!({"title": "T"}));
    assert_eq!(files_of(&profile, SESSION), Vec::<String>::new());
    assert_eq!(files_of(&profile, OTHER), mine);
}

/// A caller that stops waiting kills the agent; what the session wrote goes afterwards.
#[tokio::test]
async fn a_dropped_text_generation_leaves_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let log = dir.path().join("log.jsonl");
    let (factory, target, request) = (
        factory(&profile),
        target(
            &log,
            None,
            &[
                ("GOAT_ACP_ANTIGRAVITY_KEEPS_FILES", "1"),
                ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
            ],
        ),
        title_request(dir.path()),
    );
    let call = tokio::spawn(async move { factory.generate_text(&target, request).await });
    until("the prompt was sent", || asked(&log, "session/prompt") == 1).await;
    assert!(!files_of(&profile, SESSION).is_empty());
    call.abort();
    let _ = call.await;
    until("the session's files are gone", || {
        files_of(&profile, SESSION).is_empty()
    })
    .await;
}

/// The model catalog check opens a session of its own.
#[tokio::test]
async fn a_model_catalog_check_leaves_no_files() {
    use goat2_engine_acp::probe::{ProbeConfig, antigravity::catalog_check_within};
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let log = dir.path().join("log.jsonl");
    let config = ProbeConfig {
        launch: target(&log, None, &[("GOAT_ACP_ANTIGRAVITY_KEEPS_FILES", "1")]).launch,
        ..Default::default()
    };
    catalog_check_within(
        &factory(&profile),
        &config,
        Path::new(MOCK),
        Duration::from_secs(20),
    )
    .await
    .unwrap();
    assert_eq!(asked(&log, "session/new"), 1);
    assert_eq!(files_of(&profile, SESSION), Vec::<String>::new());
}

/// The session id of an existing conversation is not proof that GOAT made it.
#[tokio::test]
async fn an_older_conversation_the_agent_names_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let log = dir.path().join("log.jsonl");
    other_conversation(&profile);
    // Creation times are compared with two seconds to spare.
    tokio::time::sleep(Duration::from_millis(2_500)).await; // discipline-allow: test-fixed-sleep the file has to be older than the slack
    factory(&profile)
        .generate_text(
            &target(
                &log,
                None,
                &[
                    ("GOAT_ACP_SESSION_ID", OTHER),
                    ("GOAT_ACP_PROMPT_RESPONSE_TEXT", "{\"title\":\"T\"}"),
                ],
            ),
            title_request(dir.path()),
        )
        .await
        .unwrap();
    let data = profile.join("antigravity-acp");
    assert_eq!(
        std::fs::read_to_string(data.join(format!("conversations/{OTHER}.db"))).unwrap(),
        "mine"
    );
    assert!(data.join("brain").join(OTHER).is_dir());
}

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

fn session_ref(id: &str) -> EngineRef {
    EngineRef {
        driver: EngineDriver::Antigravity,
        id: id.into(),
    }
}

fn spec(cwd: &Path, target: &ProviderTarget, resume: Option<&str>) -> SessionSpec {
    SessionSpec {
        instance: Some(target.clone()),
        resume: resume.map(session_ref),
        ..SessionSpec::new(
            "t".into(),
            engine_config(cwd),
            McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    }
}

async fn run_turn(handle: &mut EngineHandle, input: EngineInput) -> TurnOutcome {
    let started = handle
        .session
        .start_turn(
            vec![input],
            &TurnSettings::new(low(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } =
                handle.events.recv().await.expect("event")
            {
                return outcome;
            }
        }
    })
    .await
    .expect("the turn ends")
}

/// A message with the context GOAT puts around it, which differs from turn to turn.
fn message(context: &str, text: &str) -> EngineInput {
    let full = format!("{context}{text}");
    EngineInput {
        authored_text: Some(text.into()),
        authored_range: Some(context.len()..full.len()),
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "i".into(),
        text: full,
        attachments: vec![],
    }
}

fn failing_script(dir: &Path, message: &str) -> PathBuf {
    let path = dir.join("fail.jsonl");
    let step = json!({"error": {"code": -32603, "message": message}});
    std::fs::write(&path, step.to_string()).unwrap();
    path
}

const OVERFLOW: &str =
    "The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).";
const ABANDONED: &str = "Please ensure that function call turn comes immediately after a user turn or after a function response turn.";

/// Start a session that would resume SESSION, send `input`, and return its outcome and whether the
/// session was resumed.
async fn failed_turn(
    factory: &AcpEngineFactory,
    dir: &Path,
    round: &str,
    error: &str,
    input: EngineInput,
) -> (TurnOutcome, bool) {
    let log = dir.join(format!("log-{round}.jsonl"));
    let script = failing_script(dir, error);
    let target = target(&log, None, &[("GOAT_ACP_SCRIPT", script.to_str().unwrap())]);
    let mut handle = factory
        .start(spec(dir, &target, Some(SESSION)))
        .await
        .expect("start");
    let outcome = run_turn(&mut handle, input).await;
    handle.session.shutdown().await;
    (outcome, asked(&log, "session/resume") == 1)
}

fn reason(outcome: &TurnOutcome) -> &str {
    match outcome {
        TurnOutcome::Failed { reason } => reason,
        other => panic!("expected a failed turn: {other:?}"),
    }
}

/// A tool call without its result makes the model refuse the history on every resume.
#[tokio::test]
async fn an_abandoned_tool_turn_continues_in_a_fresh_session() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory(&dir.path().join("profile"));
    let (outcome, resumed) =
        failed_turn(&factory, dir.path(), "1", ABANDONED, message("", "go on")).await;
    assert!(resumed);
    assert!(reason(&outcome).contains("fresh session"), "{outcome:?}");
    let (_, resumed) =
        failed_turn(&factory, dir.path(), "2", ABANDONED, message("", "go on")).await;
    assert!(!resumed, "a retired session is never resumed");
}

/// A history too long for the model continues in a fresh session. The same message too long by
/// itself has to be shortened: sending it again would fail for ever.
#[tokio::test]
async fn an_overflowing_message_is_told_apart_from_an_overflowing_history() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory(&dir.path().join("profile"));
    let (outcome, resumed) =
        failed_turn(&factory, dir.path(), "1", OVERFLOW, message("", "long")).await;
    assert!(resumed);
    assert!(reason(&outcome).contains("fresh session"), "{outcome:?}");
    let (outcome, resumed) = failed_turn(
        &factory,
        dir.path(),
        "2",
        OVERFLOW,
        message("A brief for the first turn.\n\n", "long"),
    )
    .await;
    assert!(!resumed);
    assert!(reason(&outcome).contains("Shorten"), "{outcome:?}");
    let (outcome, _) = failed_turn(&factory, dir.path(), "3", OVERFLOW, message("", "new")).await;
    assert!(reason(&outcome).contains("fresh session"), "{outcome:?}");

    // "long" fits after all; when the thread is full again later, it is the history once more.
    let log = dir.path().join("log-4.jsonl");
    let target = target(&log, None, &[]);
    let mut handle = factory
        .start(spec(dir.path(), &target, None))
        .await
        .expect("start");
    assert_eq!(
        run_turn(&mut handle, message("", "long")).await,
        TurnOutcome::Done
    );
    handle.session.shutdown().await;
    let (outcome, _) = failed_turn(&factory, dir.path(), "5", OVERFLOW, message("", "long")).await;
    assert!(reason(&outcome).contains("fresh session"), "{outcome:?}");
}

fn conversation(profile: &Path, bytes: Option<&[u8]>) -> PathBuf {
    let folder = profile.join("antigravity-acp/conversations");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{SESSION}.db"));
    match bytes {
        Some(bytes) => std::fs::write(&path, bytes).unwrap(),
        None => {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE steps(id INTEGER, body TEXT); INSERT INTO steps VALUES (1, 'hello');",
            )
            .unwrap();
        }
    }
    path
}

/// Fork SESSION, which ran on the first account, on the second account.
async fn fork_on_second_account(
    dir: &Path,
    bytes: Option<&[u8]>,
) -> (Result<EngineRef, EngineError>, usize) {
    let (first, second) = (dir.join("first"), dir.join("second"));
    let factory = factory(&first);
    let log = dir.join("log.jsonl");
    let handle = factory
        .start(spec(dir, &target(&log, None, &[]), None))
        .await
        .expect("a session on the first account");
    handle.session.shutdown().await;
    conversation(&first, bytes);
    let mut on_second = target(
        &log,
        Some(&second),
        &[
            ("GOAT_ACP_SESSION_FORK", "1"),
            ("GOAT_ACP_FORK_NEEDS_CONVERSATION", "1"),
        ],
    );
    on_second.instance_id = ProviderInstanceId::new("antigravity-2");
    let forked = factory
        .fork(NativeForkSpec {
            request_id: "fork-1".into(),
            source: session_ref(SESSION),
            source_turn: None,
            target_thread_id: ThreadId::new("fork"),
            target_engine: engine_config(dir),
            target_instance: on_second,
        })
        .await;
    assert_eq!(files_of(&second, SESSION), Vec::<String>::new());
    (forked, asked(&log, "session/fork"))
}

/// Sessions live in one account's profile: a fork on another account needs a copy, for as long as
/// the fork runs.
#[tokio::test]
async fn a_session_of_another_account_forks_from_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (forked, sent) = fork_on_second_account(dir.path(), None).await;
    assert_eq!(forked.expect("a fork").id, format!("fork-of-{SESSION}"));
    assert_eq!(sent, 1);
    let source = dir
        .path()
        .join(format!("first/antigravity-acp/conversations/{SESSION}.db"));
    let rows: i64 = rusqlite::Connection::open(source)
        .unwrap()
        .query_row("SELECT count(*) FROM steps", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1, "the first account keeps its session");
}

/// Without a good copy the agent is not asked, so the host can fork with the thread's text.
#[tokio::test]
async fn a_session_that_cannot_be_copied_is_not_forked_natively() {
    let dir = tempfile::tempdir().unwrap();
    let (forked, sent) = fork_on_second_account(
        dir.path(),
        Some(b"not a database, long enough to be read as one"),
    )
    .await;
    assert!(
        matches!(forked, Err(EngineError::Unsupported(_))),
        "{forked:?}"
    );
    assert_eq!(sent, 0);
}
