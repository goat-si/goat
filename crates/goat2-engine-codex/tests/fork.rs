//! Native fork (EngineFactory::fork) against goat2-fake-codex: one short-lived app-server answers
//! thread/fork (pinned codex 0.167.0 ThreadForkParams) and nothing else is sent.

mod support;

use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, ModelSelection, ProviderInstanceId,
    RuntimeMode, ThreadId,
};
use goat2_engine_api::{EngineError, EngineFactory, NativeForkSpec, ProviderTarget};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{load, transcript, write_temp};
use support::schema::SchemaBook;

const MODEL: &str = "gpt-6-luna";

/// The recorded initialize handshake (request, answer, initialized) of the basic recording.
fn handshake() -> Vec<Entry> {
    load("codex-0.167.0/basic.json").entries[..3].to_vec()
}

fn with_handshake(scenario: &str, rest: Vec<Value>) -> Transcript {
    let mut t = transcript(scenario, rest);
    let mut entries = handshake();
    entries.append(&mut t.entries);
    t.entries = entries;
    t
}

fn fork_response(id: &str) -> Value {
    // A real Thread: the recorded thread/started of the basic recording, renamed.
    let recorded = load("codex-0.167.0/basic.json");
    let mut thread = recorded
        .entries
        .iter()
        .find_map(|entry| match entry {
            Entry::EmitInbound { frame, .. } if frame["method"] == "thread/started" => {
                Some(frame["params"]["thread"].clone())
            }
            _ => None,
        })
        .expect("the basic recording starts a thread");
    thread["id"] = json!(id);
    thread["turns"] = json!([]);
    json!({
        "activePermissionProfile": null,
        "approvalPolicy": "never",
        "approvalsReviewer": "user",
        "cwd": "/redacted/1",
        "disabledPluginIds": [],
        "instructionSources": [],
        "model": MODEL,
        "modelProvider": "test-provider",
        "runtimeWorkspaceRoots": [],
        "sandbox": {"type": "dangerFullAccess"},
        "serviceTier": null,
        "thread": thread
    })
}

fn expect_fork(params: Value) -> Value {
    json!({
        "type": "expect_outbound",
        "frame": {"id": 2, "method": "thread/fork", "params": params},
        "wildcards": ["/params/cwd"]
    })
}

fn options(t: &Transcript) -> (CodexEngineOptions, std::path::PathBuf) {
    let path = write_temp(t);
    let log = path.with_extension("stdin.log");
    let _ = std::fs::remove_file(&log);
    let options = CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![
            ("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string()),
            (
                "GOAT2_FAKE_CODEX_STDIN_LOG".into(),
                log.clone().into_os_string(),
            ),
        ],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
    };
    (options, log)
}

fn fork_spec(source: &str, turn: Option<&str>) -> NativeForkSpec {
    NativeForkSpec {
        request_id: "fork-request-1".into(),
        source: EngineRef {
            driver: EngineDriver::Codex,
            id: source.into(),
        },
        source_turn: turn.map(|id| EngineTurnRef {
            driver: EngineDriver::Codex,
            id: id.into(),
        }),
        target_thread_id: ThreadId::new("goat-fork-target"),
        target_engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: MODEL.into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        target_instance: ProviderTarget {
            instance_id: ProviderInstanceId::new("codex"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        },
    }
}

async fn fork(t: &Transcript, spec: NativeForkSpec) -> (Result<EngineRef, EngineError>, String) {
    let (options, log) = options(t);
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        CodexEngineFactory::new(options).fork(spec),
    )
    .await
    .expect("fork answers in time");
    let sent = std::fs::read_to_string(&log).unwrap_or_default();
    (result, sent)
}

fn sent_frames(sent: &str) -> Vec<Value> {
    sent.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[tokio::test]
async fn head_fork_sends_thread_fork_without_a_turn_and_returns_the_new_thread() {
    let t = with_handshake(
        "fork-head",
        vec![
            expect_fork(json!({
                "threadId": "codex-source-thread",
                "cwd": "/redacted/1",
                "model": MODEL,
                "excludeTurns": true
            })),
            json!({"type": "emit_inbound", "frame": {"id": 2, "result": fork_response("codex-fork-thread")}}),
        ],
    );
    let (result, sent) = fork(&t, fork_spec("codex-source-thread", None)).await;
    assert_eq!(
        result.expect("native fork succeeds"),
        EngineRef {
            driver: EngineDriver::Codex,
            id: "codex-fork-thread".into()
        }
    );
    let frames = sent_frames(&sent);
    let methods: Vec<&str> = frames.iter().filter_map(|f| f["method"].as_str()).collect();
    assert_eq!(methods, ["initialize", "initialized", "thread/fork"]);
    // The frame GOAT wrote and the answer it read fit the pinned schema.
    let mut book = SchemaBook::load();
    book.validate("ClientRequest", &frames[2])
        .expect("thread/fork request fits the pinned schema");
    book.validate("v2/ThreadForkResponse", &fork_response("codex-fork-thread"))
        .expect("thread/fork answer fits the pinned schema");
}

#[tokio::test]
async fn turn_fork_sends_last_turn_id() {
    let t = with_handshake(
        "fork-turn",
        vec![
            expect_fork(json!({
                "threadId": "codex-source-thread",
                "lastTurnId": "codex-turn-2",
                "cwd": "/redacted/1",
                "model": MODEL,
                "excludeTurns": true
            })),
            json!({"type": "emit_inbound", "frame": {"id": 2, "result": fork_response("codex-fork-turn")}}),
        ],
    );
    let (result, _) = fork(&t, fork_spec("codex-source-thread", Some("codex-turn-2"))).await;
    assert_eq!(result.expect("native fork succeeds").id, "codex-fork-turn");
}

#[tokio::test]
async fn a_codex_without_thread_fork_is_unsupported() {
    let t = with_handshake(
        "fork-method-not-found",
        vec![
            expect_fork(json!({
                "threadId": "codex-source-thread",
                "cwd": "/redacted/1",
                "model": MODEL,
                "excludeTurns": true
            })),
            json!({"type": "emit_inbound", "frame": {"id": 2, "error": {"code": -32601, "message": "Method not found"}}}),
        ],
    );
    let (result, _) = fork(&t, fork_spec("codex-source-thread", None)).await;
    assert!(
        matches!(result, Err(EngineError::Unsupported(_))),
        "method-not-found means no thread was created: {result:?}"
    );
}

#[tokio::test]
async fn an_error_answer_to_thread_fork_is_never_unsupported() {
    let t = with_handshake(
        "fork-error",
        vec![
            expect_fork(json!({
                "threadId": "codex-source-thread",
                "lastTurnId": "codex-turn-running",
                "cwd": "/redacted/1",
                "model": MODEL,
                "excludeTurns": true
            })),
            json!({"type": "emit_inbound", "frame": {"id": 2, "error": {"code": -32600, "message": "turn is in progress"}}}),
        ],
    );
    let (result, _) = fork(
        &t,
        fork_spec("codex-source-thread", Some("codex-turn-running")),
    )
    .await;
    assert!(
        matches!(result, Err(ref e) if !matches!(e, EngineError::Unsupported(_))),
        "an answered error leaves the outcome to the host, never a silent fallback: {result:?}"
    );
}

#[tokio::test]
async fn a_connection_lost_after_thread_fork_is_never_unsupported() {
    let t = with_handshake(
        "fork-lost",
        vec![
            expect_fork(json!({
                "threadId": "codex-source-thread",
                "cwd": "/redacted/1",
                "model": MODEL,
                "excludeTurns": true
            })),
            json!({"type": "runtime_exit", "status": "error"}),
        ],
    );
    let (result, _) = fork(&t, fork_spec("codex-source-thread", None)).await;
    assert!(
        matches!(result, Err(ref e) if !matches!(e, EngineError::Unsupported(_))),
        "a fork may exist when the answer is lost: {result:?}"
    );
}

#[tokio::test]
async fn a_foreign_or_empty_source_is_unsupported_without_starting_codex() {
    let t = with_handshake("fork-foreign", Vec::new());
    let mut foreign = fork_spec("other-thread", None);
    foreign.source.driver = EngineDriver::AcpRegistry {
        agent_id: "other-agent".into(),
    };
    let (result, sent) = fork(&t, foreign).await;
    assert!(
        matches!(result, Err(EngineError::Unsupported(_))),
        "{result:?}"
    );
    assert!(sent.is_empty(), "nothing reached Codex: {sent}");

    let (result, sent) = fork(&t, fork_spec("  ", None)).await;
    assert!(
        matches!(result, Err(EngineError::Unsupported(_))),
        "{result:?}"
    );
    assert!(sent.is_empty(), "nothing reached Codex: {sent}");

    let mut foreign_turn = fork_spec("codex-source-thread", Some("turn"));
    foreign_turn.source_turn.as_mut().unwrap().driver = EngineDriver::AcpRegistry {
        agent_id: "other-agent".into(),
    };
    let (result, sent) = fork(&t, foreign_turn).await;
    assert!(
        matches!(result, Err(EngineError::Unsupported(_))),
        "{result:?}"
    );
    assert!(sent.is_empty(), "nothing reached Codex: {sent}");
}

#[cfg(unix)]
#[tokio::test]
async fn cli_path_fork_retries_only_before_initialize() {
    use std::os::unix::fs::symlink;
    let t = with_handshake(
        "fork-path",
        vec![
            expect_fork(
                json!({"threadId":"source", "cwd":"/redacted/1", "model":MODEL, "excludeTurns":true}),
            ),
            json!({"type":"emit_inbound","frame":{"id":2,"result":fork_response("forked")}}),
        ],
    );
    let (mut opts, log) = options(&t);
    let root = log.with_extension("path");
    let dirs = ["first", "second"].map(|name| root.join(name));
    for dir in &dirs {
        std::fs::create_dir_all(dir).unwrap();
    }
    symlink("/usr/bin/false", dirs[0].join("codex")).unwrap();
    symlink(&opts.program, dirs[1].join("codex")).unwrap();
    opts.program = "codex".into();
    opts.env_set
        .push(("PATH".into(), std::env::join_paths(dirs).unwrap()));
    let result = CodexEngineFactory::new(opts)
        .fork(fork_spec("source", None))
        .await;
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(result.unwrap().id, "forked");
    let sent = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        sent_frames(&sent)
            .iter()
            .filter(|frame| frame["method"] == "thread/fork")
            .count(),
        1
    );
}
