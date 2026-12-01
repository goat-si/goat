//! An Antigravity thread's attachments are readable from the agent's side: the host's Antigravity
//! factory serves `fs/read_text_file` from the thread's saved attachments folder
//! (`<dataDir>/threads/<id>/blobs`), as v1 adds `attachmentsDir` to the allowed roots
//! (`apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts:154-155,294-302` at
//! 916b5ccc1b2). Runs the offline ACP mock (`GOAT_ACP_ANTIGRAVITY_CLIENT_READ`).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode, TurnItemBody};
use goat2_engine_acp::McpBridgeCommand;
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, LaunchSpec, McpEndpoint, SessionSpec, TurnOutcome,
    TurnSettings, TurnStartResult,
};
use goat2_host::engine::acp::antigravity_factory;

const MOCK_AGENT: &str = env!("CARGO_BIN_EXE_goat2-host-acp-mock-agent");

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "antigravity".into(),
        model: "gemini-test-low".into(),
        options: None,
    }
}

fn spec(thread: &str, cwd: &Path, read: &Path) -> SessionSpec {
    let env = BTreeMap::from([
        ("GOAT_ACP_ANTIGRAVITY".to_owned(), "1".to_owned()),
        (
            "GOAT_ACP_ANTIGRAVITY_CLIENT_READ".to_owned(),
            read.to_string_lossy().into_owned(),
        ),
    ]);
    SessionSpec {
        thread_id: thread.into(),
        engine: EngineConfig {
            provider_instance_id: "antigravity".into(),
            model_selection: model(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fake".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: Some(goat2_engine_api::ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
            launch: Some(LaunchSpec {
                binary: Some(MOCK_AGENT.into()),
                args: vec![],
                env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
    }
}

/// The agent's answer text for one turn that reads `read` in thread `thread`.
async fn read_in_thread(data_dir: &Path, thread: &str, read: &Path) -> String {
    let cwd = data_dir.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let factory = antigravity_factory(data_dir, Some(Path::new("/goat2-no/agy"))).with_mcp_bridge(
        McpBridgeCommand::new("/goat2-test/bin/goat2-acp-mcp-bridge", Vec::<String>::new()),
    );
    let mut handle = factory
        .start(spec(thread, &cwd, read))
        .await
        .expect("start");
    let started = handle
        .session
        .start_turn(
            vec![EngineInput {
                input_id: "i".into(),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings {
                run_id: None,
                model_selection: model(),
                runtime_mode: RuntimeMode::FullAccess,
            },
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let mut text = String::new();
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match handle.events.recv().await.expect("event") {
                EngineEvent::ItemCompleted { item, .. } => {
                    if let TurnItemBody::AssistantMessage { text: t, .. } = &item.body {
                        text.push_str(t);
                    }
                }
                EngineEvent::TurnFinished { outcome, .. } => break outcome,
                _ => {}
            }
        }
    })
    .await
    .expect("turn finishes");
    assert_eq!(outcome, TurnOutcome::Done);
    handle.session.shutdown().await;
    text
}

#[tokio::test]
async fn an_attached_file_is_readable_from_the_agents_side() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("threads/t1/blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let notes = blobs.join("notes.txt");
    std::fs::write(&notes, "one\ntwo\nthree").unwrap();
    let text = read_in_thread(dir.path(), "t1", &notes).await;
    assert!(text.contains(r#"read: {"content":"two"}"#), "{text}");
}

/// Only the thread's own attachments: another thread's saved file and the rest of the thread
/// folder stay outside.
#[tokio::test]
async fn other_threads_and_thread_records_stay_outside() {
    let dir = tempfile::tempdir().unwrap();
    for thread in ["t1", "t2"] {
        std::fs::create_dir_all(dir.path().join("threads").join(thread).join("blobs")).unwrap();
    }
    let other = dir.path().join("threads/t2/blobs/notes.txt");
    std::fs::write(&other, "one\ntwo").unwrap();
    let text = read_in_thread(dir.path(), "t1", &other).await;
    assert!(text.contains("is outside the session workspace"), "{text}");
    let record = dir.path().join("threads/t1/log.jsonl");
    std::fs::write(&record, "one\ntwo").unwrap();
    let text = read_in_thread(dir.path(), "t1", &record).await;
    assert!(text.contains("is outside the session workspace"), "{text}");
}
