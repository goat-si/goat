//! An Antigravity thread's attachments are readable from the agent's side: the host's Antigravity
//! factory serves `fs/read_text_file` for the files attached to the session, as v1 adds
//! `attachmentsDir` to the allowed roots
//! (`apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts:154-155,294-302` at
//! 916b5ccc1b2). v1's `attachmentsDir` held uploads only; GOAT 2's `<dataDir>/threads/<id>/blobs`
//! also holds message bodies and tool output, which stay unreadable. Runs the offline ACP mock
//! (`GOAT_ACP_ANTIGRAVITY_CLIENT_READ`).
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    BlobRef, ChatAttachment, ChatAttachmentType, EngineConfig, ModelSelection, RuntimeMode,
    TurnItemBody,
};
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
        provider_catalog_epoch: 0,
        thread_id: thread.into(),
        engine: EngineConfig {
            interaction_mode: None,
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
        skills: Default::default(),
    }
}

/// A file the person attached: the thread's saved blob `name`.
fn attached(name: &str) -> ChatAttachment {
    ChatAttachment {
        kind: ChatAttachmentType::File,
        id: "attachment-1".into(),
        name: "notes.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: 13,
        blob: Some(BlobRef {
            path: format!("blobs/{name}"),
            size_bytes: 13,
        }),
    }
}

/// The agent's answer text for one turn of thread `thread` with `attachments` that reads `read`.
async fn read_in_thread(
    data_dir: &Path,
    thread: &str,
    attachments: Vec<ChatAttachment>,
    read: &Path,
) -> String {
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
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "i".into(),
                text: "go".into(),
                attachments,
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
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
    let notes = blobs.join("notes-0a1b2c3d.txt");
    std::fs::write(&notes, "one\ntwo\nthree").unwrap();
    let text = read_in_thread(
        dir.path(),
        "t1",
        vec![attached("notes-0a1b2c3d.txt")],
        &notes,
    )
    .await;
    assert!(text.contains(r#"read: {"content":"two"}"#), "{text}");
}

/// Only what was attached: a tool output or message body the store kept in the same `blobs/`
/// folder (`<itemId>-<hex>.txt`, f523012c5ed), another thread's attachment and the thread's
/// records stay outside.
#[tokio::test]
async fn other_saved_files_stay_outside() {
    let dir = tempfile::tempdir().unwrap();
    for thread in ["t1", "t2"] {
        std::fs::create_dir_all(dir.path().join("threads").join(thread).join("blobs")).unwrap();
    }
    let notes = dir.path().join("threads/t1/blobs/notes-0a1b2c3d.txt");
    std::fs::write(&notes, "one\ntwo").unwrap();
    let tool_output = dir.path().join("threads/t1/blobs/item-7-1a2b3c4d.txt");
    std::fs::write(&tool_output, "one\nsecret output").unwrap();
    let other = dir.path().join("threads/t2/blobs/notes-0a1b2c3d.txt");
    std::fs::write(&other, "one\ntwo").unwrap();
    let record = dir.path().join("threads/t1/goat.jsonl");
    std::fs::write(&record, "one\ntwo").unwrap();
    for path in [&tool_output, &other, &record] {
        let text =
            read_in_thread(dir.path(), "t1", vec![attached("notes-0a1b2c3d.txt")], path).await;
        assert!(text.contains("is outside the session workspace"), "{text}");
    }
}
