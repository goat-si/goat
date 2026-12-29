//! Native fork (EngineFactory::fork) against goat2-fake-codex: one short-lived app-server answers
//! thread/fork and nothing else is sent.

mod support;

use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, ModelSelection, ProviderInstanceId,
    RuntimeMode, ThreadId,
};
use goat2_engine_api::{EngineError, EngineFactory, NativeForkSpec};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{
    DEFAULT_MODEL as MODEL, basic_handshake, default_target, emit, expect_wild, fake_options, load,
    synthetic,
};
use support::schema::SchemaBook;

fn with_handshake(scenario: &str, rest: Vec<Entry>) -> Transcript {
    let mut entries = basic_handshake();
    entries.extend(rest);
    synthetic(scenario, entries)
}

fn fork_response(id: &str) -> Value {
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
        "activePermissionProfile": null, "approvalPolicy": "never", "approvalsReviewer": "user",
        "cwd": "/redacted/1", "disabledPluginIds": [], "instructionSources": [],
        "model": MODEL, "modelProvider": "test-provider", "runtimeWorkspaceRoots": [],
        "sandbox": {"type": "dangerFullAccess"}, "serviceTier": null, "thread": thread
    })
}

fn expect_fork_for(source: &str, turn: Option<&str>) -> Entry {
    let mut params =
        json!({"threadId": source, "cwd": "/redacted/1", "model": MODEL, "excludeTurns": true});
    if let Some(t) = turn {
        params["lastTurnId"] = json!(t);
    }
    expect_wild(
        json!({"id": 2, "method": "thread/fork", "params": params}),
        &["/params/cwd"],
    )
}

fn options(t: &Transcript) -> (CodexEngineOptions, std::path::PathBuf) {
    let mut opts = fake_options(t);
    let log = std::path::PathBuf::from(&opts.env_set[0].1).with_extension("stdin.log");
    let _ = std::fs::remove_file(&log);
    opts.env_set.push((
        "GOAT2_FAKE_CODEX_STDIN_LOG".into(),
        log.clone().into_os_string(),
    ));
    (opts, log)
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
        target_instance: default_target("codex"),
    }
}

async fn fork(t: &Transcript, spec: NativeForkSpec) -> (Result<EngineRef, EngineError>, String) {
    let (opts, log) = options(t);
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        CodexEngineFactory::new(opts).fork(spec),
    )
    .await
    .expect("fork answers in time");
    (result, std::fs::read_to_string(&log).unwrap_or_default())
}

fn sent_frames(sent: &str) -> Vec<Value> {
    sent.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[tokio::test]
async fn head_and_turn_forks_validate_and_return_new_thread() {
    let t = with_handshake(
        "fork-head",
        vec![
            expect_fork_for("codex-source-thread", None),
            emit(json!({"id": 2, "result": fork_response("codex-fork-thread")})),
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
    assert_eq!(
        frames
            .iter()
            .filter_map(|f| f["method"].as_str())
            .collect::<Vec<_>>(),
        ["initialize", "initialized", "thread/fork"]
    );
    let mut book = SchemaBook::load();
    book.validate("ClientRequest", &frames[2])
        .expect("thread/fork request schema-valid");
    book.validate("v2/ThreadForkResponse", &fork_response("codex-fork-thread"))
        .expect("thread/fork response schema-valid");

    let t = with_handshake(
        "fork-turn",
        vec![
            expect_fork_for("codex-source-thread", Some("codex-turn-2")),
            emit(json!({"id": 2, "result": fork_response("codex-fork-turn")})),
        ],
    );
    assert_eq!(
        fork(&t, fork_spec("codex-source-thread", Some("codex-turn-2")))
            .await
            .0
            .unwrap()
            .id,
        "codex-fork-turn"
    );
}

#[tokio::test]
async fn fork_error_classification_and_local_validation() {
    // -32601 -> Unsupported.
    let t = with_handshake(
        "fork-method-not-found",
        vec![
            expect_fork_for("codex-source-thread", None),
            emit(json!({"id": 2, "error": {"code": -32601, "message": "Method not found"}})),
        ],
    );
    assert!(matches!(
        fork(&t, fork_spec("codex-source-thread", None)).await.0,
        Err(EngineError::Unsupported(_))
    ));

    // Other RPC error or lost connection -> never Unsupported.
    for (name, turn, tail) in [
        (
            "fork-error",
            Some("codex-turn-running"),
            emit(json!({"id": 2, "error": {"code": -32600, "message": "turn is in progress"}})),
        ),
        (
            "fork-lost",
            None,
            Entry::RuntimeExit {
                status: goat2_engine_codex::transcript::ExitKind::Error,
                error: None,
            },
        ),
    ] {
        let t = with_handshake(
            name,
            vec![expect_fork_for("codex-source-thread", turn), tail],
        );
        assert!(
            matches!(fork(&t, fork_spec("codex-source-thread", turn)).await.0, Err(ref e) if !matches!(e, EngineError::Unsupported(_))),
            "{name}"
        );
    }

    // Foreign or empty source/turn -> Unsupported without spawning Codex.
    let empty = with_handshake("fork-foreign", Vec::new());
    let mut foreign = fork_spec("other-thread", None);
    foreign.source.driver = EngineDriver::AcpRegistry {
        agent_id: "other-agent".into(),
    };
    let mut foreign_turn = fork_spec("codex-source-thread", Some("turn"));
    foreign_turn.source_turn.as_mut().unwrap().driver = EngineDriver::AcpRegistry {
        agent_id: "other-agent".into(),
    };
    for spec in [foreign, fork_spec("  ", None), foreign_turn] {
        let (result, sent) = fork(&empty, spec).await;
        assert!(matches!(result, Err(EngineError::Unsupported(_))) && sent.is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cli_path_fork_retries_only_before_initialize() {
    use std::os::unix::fs::symlink;
    let t = with_handshake(
        "fork-path",
        vec![
            expect_fork_for("source", None),
            emit(json!({"id": 2, "result": fork_response("forked")})),
        ],
    );
    let (mut opts, log) = options(&t);
    let root = tempfile::tempdir().unwrap();
    let dirs = ["first", "second"].map(|name| root.path().join(name));
    for dir in &dirs {
        std::fs::create_dir_all(dir).unwrap();
    }
    symlink("/usr/bin/false", dirs[0].join("codex")).unwrap();
    symlink(&opts.program, dirs[1].join("codex")).unwrap();
    opts.program = "codex".into();
    opts.env_set
        .push(("PATH".into(), std::env::join_paths(dirs).unwrap()));
    assert_eq!(
        CodexEngineFactory::new(opts)
            .fork(fork_spec("source", None))
            .await
            .unwrap()
            .id,
        "forked"
    );
    let sent = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        sent_frames(&sent)
            .iter()
            .filter(|f| f["method"] == "thread/fork")
            .count(),
        1
    );
}
