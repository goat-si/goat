//! P0-01.8 (GOAT 1 #3973): `EngineSession::withdraw_memory` on the engine helper driver (Cursor,
//! OpenCode, Muse). Memory went off after a session started with GOAT memory in its instructions:
//! the driver sends `session.withdraw_memory` with the instructions built without memory, as a
//! plain record (it carries no memory, so the send gate that now refuses never holds it back).
//! Runs the real helper with its scripted fake engine; a preloaded module records every stdin
//! chunk the helper received. Needs `node` (>= 22.18) on PATH; no SDK, login or network.

mod send_gate_support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, Instructions, McpEndpoint,
    SessionSpec, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};
use send_gate_support::{TestGate, received, record_file};
use serde_json::Value;

const MEMORY: &str = "<goat_memory>withdrawn fact</goat_memory>";

fn launch(record: &Path) -> HelperLaunch {
    let entry =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/engine-helper/src/main.ts");
    let recorder =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/send_gate_support/record_helper.mjs");
    let mut launch = HelperLaunch::new("node", entry).with_env("GOAT2_HELPER_RECORD", record);
    launch.node_args = vec![
        "--import".into(),
        format!("file://{}", recorder.display()).into(),
    ];
    launch
}

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("opencode"),
        model: "fake-model".into(),
        options: None,
    }
}

fn spec(thread: &str) -> SessionSpec {
    SessionSpec {
        thread_id: ThreadId::from(thread),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("opencode"),
            model_selection: model(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: Some(Instructions {
            append_system_prompt: Some(format!("GOAT instructions\n{MEMORY}")),
            first_message_preamble: None,
        }),
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
        provider_catalog_epoch: 0,
    }
}

fn settings() -> TurnSettings {
    TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: model(),
        runtime_mode: RuntimeMode::FullAccess,
    }
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from(format!("in-{text}")),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

fn plain() -> Instructions {
    Instructions {
        append_system_prompt: Some("GOAT instructions".into()),
        first_message_preamble: None,
    }
}

/// Every `session.withdraw_memory` the helper received, by its params.
fn withdrawals(record: &Path) -> Vec<Value> {
    received(record)
        .unwrap_or_default()
        .into_iter()
        .filter(|line| {
            line.get("method").and_then(Value::as_str) == Some("session.withdraw_memory")
        })
        .map(|line| line.get("params").cloned().unwrap_or(Value::Null))
        .collect()
}

/// The text of the turn's assistant message.
async fn final_text(handle: &mut EngineHandle) -> String {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event within 10s")
            .expect("event stream open");
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::AssistantMessage { text, .. } = &item.body {
                    return text.clone();
                }
            }
            EngineEvent::Exited { .. } => panic!("the helper exited"),
            _ => {}
        }
    }
}

/// OpenCode is gated, the scripted engine reporting as OpenCode too; the withdrawal is written
/// while the session gate refuses (memory is already off), takes no permit, and the helper's
/// session uses the replacement from then on.
#[tokio::test]
async fn withdraw_memory_is_a_plain_record_written_while_the_session_gate_refuses() {
    let (_dir, record) = record_file("helper-withdraw");
    let gate = TestGate::open();
    let factory = HelperFactory::fake(EngineDriver::Opencode, launch(&record));
    let mut handle = factory
        .start_gated(spec("helper-withdraw"), Some(gate.as_gate()))
        .await
        .expect("the fake helper starts");
    assert!(handle.session.send_gate_support());
    let permits = gate.acquired();
    gate.set_refuse(true);
    tokio::time::timeout(
        Duration::from_secs(15),
        handle.session.withdraw_memory(Some(plain())),
    )
    .await
    .expect("bounded")
    .expect("the helper answers ok");
    assert_eq!(gate.acquired(), permits, "the withdrawal takes no permit");
    assert_eq!(
        withdrawals(&record),
        [serde_json::json!({
            "instructions": {"appendSystemPrompt": "GOAT instructions", "firstMessagePreamble": null}
        })]
    );
    gate.set_refuse(false);
    let started = handle
        .session
        .start_turn(input("inspect-instructions"), &settings())
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    assert_eq!(
        final_text(&mut handle).await,
        "instructions: GOAT instructions"
    );
    handle.session.shutdown().await;
}

/// None withdraws every instruction: the record carries null.
#[tokio::test]
async fn withdraw_memory_without_a_replacement_sends_null() {
    let (_dir, record) = record_file("helper-withdraw-none");
    let factory = HelperFactory::fake(EngineDriver::Cursor, launch(&record));
    let mut handle = factory
        .start(spec("helper-withdraw-none"))
        .await
        .expect("the fake helper starts");
    handle
        .session
        .withdraw_memory(None)
        .await
        .expect("the helper answers ok");
    assert_eq!(
        withdrawals(&record),
        [serde_json::json!({ "instructions": null })]
    );
    handle
        .session
        .start_turn(input("inspect-instructions"), &settings())
        .await;
    assert_eq!(final_text(&mut handle).await, "instructions: none");
    handle.session.shutdown().await;
}

/// An engine that cannot replace its copy answers an error; the driver reports it (the host then
/// stops the session).
#[tokio::test]
async fn a_failed_withdrawal_is_an_error() {
    let (_dir, record) = record_file("helper-withdraw-fail");
    let factory = HelperFactory::fake(
        EngineDriver::Opencode,
        launch(&record).with_env("GOAT2_FAKE_WITHDRAW", "fail"),
    );
    let handle = factory
        .start(spec("helper-withdraw-fail"))
        .await
        .expect("the fake helper starts");
    match handle.session.withdraw_memory(Some(plain())).await {
        Err(EngineError::Transport(message)) => {
            assert!(message.contains("fake withdrawal failure"), "{message}")
        }
        other => panic!("expected a transport error, got {other:?}"),
    }
    assert_eq!(withdrawals(&record).len(), 1);
    handle.session.shutdown().await;
}
