//! P0-01.8 (GOAT 1 #3973): the engine helper driver (Cursor, OpenCode, Muse) writes GOAT memory
//! only under the host's send gate. Runs the real helper with its scripted fake engine
//! (apps/engine-helper/src/engines/fake.ts); a preloaded module records every stdin chunk the
//! helper process received. Needs `node` (>= 22.18) on PATH; no SDK, login or network.

mod send_gate_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    Instructions, McpEndpoint, SEND_REFUSED_MEMORY_WITHDRAWN, SessionSpec, SteerResult,
    TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};
use send_gate_support::{TestGate, received, record_file, until};
use serde_json::Value;

const MEMORY: &str = "<goat_memory>helper send gate fact</goat_memory>";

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

fn factory(record: &Path) -> HelperFactory {
    HelperFactory::fake(EngineDriver::Cursor, launch(record))
}

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("cursor"),
        model: "fake-model".into(),
        options: None,
    }
}

fn spec(thread: &str) -> SessionSpec {
    SessionSpec {
        thread_id: ThreadId::from(thread),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("cursor"),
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

/// The helper requests in the record, by method.
fn methods(record: &Path) -> Vec<String> {
    received(record)
        .unwrap_or_default()
        .iter()
        .filter_map(|line| {
            line.get("method")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// The texts of every `turn.start` the helper received.
fn turn_texts(record: &Path) -> Vec<String> {
    received(record)
        .unwrap_or_default()
        .iter()
        .filter(|line| line.get("method").and_then(Value::as_str) == Some("turn.start"))
        .filter_map(|line| {
            line.pointer("/params/inputs/0/text")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

async fn start_gated(record: &Path, thread: &str, gate: Option<&Arc<TestGate>>) -> EngineHandle {
    factory(record)
        .start_gated(spec(thread), gate.map(TestGate::as_gate))
        .await
        .expect("the fake helper starts")
}

/// Events up to the turn's end (or the process's).
async fn until_finished(handle: &mut EngineHandle) {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event within 10s")
            .expect("event stream open");
        if matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
        ) {
            return;
        }
    }
}

fn refused() -> TurnStartResult {
    TurnStartResult::Declined {
        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
    }
}

#[tokio::test]
async fn a_refused_start_starts_no_helper_and_is_not_allowed() {
    let (_dir, record) = record_file("helper-refused-start");
    let gate = TestGate::refusing();
    let started = factory(&record)
        .start_gated(spec("helper-refused-start"), Some(gate.as_gate()))
        .await;
    match started {
        Err(EngineError::NotAllowed(reason)) => {
            assert!(goat2_engine_api::is_send_refused(&reason), "{reason}")
        }
        Err(other) => panic!("expected NotAllowed(SEND_REFUSED), got {other:?}"),
        Ok(_) => panic!("expected NotAllowed(SEND_REFUSED), the helper started"),
    }
    assert!(received(&record).is_none(), "no helper process was started");
}

#[tokio::test]
async fn an_allowed_start_writes_initialize_under_its_permit_and_drops_it() {
    let (_dir, record) = record_file("helper-allowed-start");
    let gate = TestGate::open();
    let handle = start_gated(&record, "helper-allowed-start", Some(&gate)).await;
    assert!(factory(&record).send_gate_support());
    assert!(handle.session.send_gate_support());
    let lines = received(&record).expect("the helper started");
    let initialize = lines
        .iter()
        .find(|line| line.get("method").and_then(Value::as_str) == Some("initialize"))
        .expect("initialize reached the helper");
    assert!(
        initialize.to_string().contains("helper send gate fact"),
        "{initialize}"
    );
    // One check before the spawn, one permit for the initialize write.
    assert_eq!(gate.acquired(), 2);
    assert_eq!(gate.live(), 0, "no permit outlives its write");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_refused_turn_writes_nothing_declines_and_is_not_retried() {
    let (_dir, record) = record_file("helper-refused-turn");
    let mut handle = start_gated(&record, "helper-refused-turn", Some(&TestGate::open())).await;
    let turn_gate = TestGate::refusing();
    assert_eq!(
        handle
            .session
            .start_turn_gated(input("recalled"), &settings(), Some(turn_gate.as_gate()))
            .await,
        refused()
    );
    let next = handle.session.start_turn(input("hello"), &settings()).await;
    assert!(matches!(next, TurnStartResult::Accepted { .. }), "{next:?}");
    until_finished(&mut handle).await;
    assert_eq!(
        turn_texts(&record),
        ["hello"],
        "the refused turn was never written"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_turn_without_a_gate_goes_through_the_session_gate() {
    let (_dir, record) = record_file("helper-session-gate");
    let session_gate = TestGate::open();
    let handle = start_gated(&record, "helper-session-gate", Some(&session_gate)).await;
    // Memory goes off after the start: the helper holds the instructions and hands them to the
    // provider with the next turn start.
    session_gate.set_refuse(true);
    assert_eq!(
        handle.session.start_turn(input("hello"), &settings()).await,
        refused()
    );
    handle.session.shutdown().await;
    assert!(turn_texts(&record).is_empty(), "{:?}", methods(&record));
}

#[tokio::test]
async fn an_ungated_record_passes_a_gated_turn_waiting_for_its_permit() {
    let (_dir, record) = record_file("helper-ungated-passes");
    let handle = start_gated(&record, "helper-ungated-passes", Some(&TestGate::open())).await;
    let session: Arc<dyn EngineSession> = Arc::from(handle.session);
    let turn_gate = TestGate::held();
    let turn = tokio::spawn({
        let session = Arc::clone(&session);
        let gate = turn_gate.as_gate();
        async move {
            session
                .start_turn_gated(input("gated"), &settings(), Some(gate))
                .await
        }
    });
    turn_gate.until_waiting(1).await;
    session
        .set_config(&settings())
        .await
        .expect("an ungated request is written and answered while the gated turn waits");
    assert!(turn_texts(&record).is_empty(), "the gated turn still waits");
    turn_gate.release(1);
    let result = tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .expect("the gated turn answers once permitted")
        .unwrap();
    assert!(
        matches!(result, TurnStartResult::Accepted { .. }),
        "{result:?}"
    );
    let order = methods(&record);
    let config = order.iter().position(|m| m == "session.set_config");
    let start = order.iter().position(|m| m == "turn.start");
    assert!(config.is_some() && config < start, "{order:?}");
    assert_eq!(turn_gate.live(), 0, "the permit went with the write");
    session.shutdown().await;
}

#[tokio::test]
async fn an_abandoned_gated_turn_is_never_written() {
    let (_dir, record) = record_file("helper-abandoned");
    let handle = start_gated(&record, "helper-abandoned", Some(&TestGate::open())).await;
    let session: Arc<dyn EngineSession> = Arc::from(handle.session);
    let turn_gate = TestGate::held();
    let turn = tokio::spawn({
        let session = Arc::clone(&session);
        let gate = turn_gate.as_gate();
        async move {
            session
                .start_turn_gated(input("abandoned"), &settings(), Some(gate))
                .await
        }
    });
    turn_gate.until_waiting(1).await;
    // The caller goes away (its run was stopped, its deadline passed).
    turn.abort();
    assert!(turn.await.unwrap_err().is_cancelled());
    until(|| turn_gate.waiting() == 0, "the writer to stop waiting").await;
    turn_gate.release(1);
    // A later request is written and answered: the writer is past the abandoned record.
    session.set_config(&settings()).await.unwrap();
    assert!(turn_texts(&record).is_empty(), "{:?}", methods(&record));
    assert_eq!(turn_gate.acquired(), 0, "no permit was taken for it");
    session.shutdown().await;
}

#[tokio::test]
async fn a_stop_while_a_gated_turn_waits_does_not_hang_and_writes_nothing() {
    let (_dir, record) = record_file("helper-stop-waiting");
    let handle = start_gated(&record, "helper-stop-waiting", Some(&TestGate::open())).await;
    let session: Arc<dyn EngineSession> = Arc::from(handle.session);
    let turn_gate = TestGate::held();
    let turn = tokio::spawn({
        let session = Arc::clone(&session);
        let gate = turn_gate.as_gate();
        async move {
            session
                .start_turn_gated(input("stopped"), &settings(), Some(gate))
                .await
        }
    });
    turn_gate.until_waiting(1).await;
    tokio::time::timeout(Duration::from_secs(10), session.shutdown())
        .await
        .expect("shutdown does not wait for the permit");
    let result = tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .expect("the waiting turn answers once the session stops")
        .unwrap();
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "nothing was written: {result:?}"
    );
    turn_gate.release(1);
    assert!(turn_texts(&record).is_empty(), "{:?}", methods(&record));
}
/// P0-01.8: every helper engine is gated. OpenCode was not until the host could withdraw the
/// memory a live session keeps outside the gated writes (OpenCode 2's server-side 'goat'
/// instructions entry): `EngineSession::withdraw_memory`, `session.withdraw_memory` in the
/// helper (helper_withdraw_memory.rs). Pinned per engine, for the factory and for a session it
/// starts.
#[tokio::test]
async fn every_helper_engine_declares_send_gate_support() {
    let (_dir, record) = record_file("helper-support");
    for driver in [
        EngineDriver::Cursor,
        EngineDriver::Muse,
        EngineDriver::Opencode,
    ] {
        let factory = HelperFactory::new(driver.clone(), launch(&record)).expect("a helper engine");
        assert!(factory.send_gate_support(), "{driver:?}");
    }
    // A session follows its driver: the scripted engine reporting as OpenCode is gated.
    let opencode = HelperFactory::fake(EngineDriver::Opencode, launch(&record));
    assert!(opencode.send_gate_support());
    let handle = opencode
        .start(spec("helper-support"))
        .await
        .expect("the fake helper starts");
    assert!(handle.session.send_gate_support());
    handle.session.shutdown().await;
}

/// The helper's steers that reached it, by text.
fn steer_texts(record: &Path) -> Vec<String> {
    received(record)
        .unwrap_or_default()
        .iter()
        .filter(|line| line.get("method").and_then(Value::as_str) == Some("turn.steer"))
        .filter_map(|line| {
            line.pointer("/params/inputs/0/text")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// P0-01.8 review P2-1: OpenCode 1.x sends the session's instructions as `system` with every
/// prompt, steers included, so a steer accepted after the agent went idle starts a new
/// memory-bearing provider call. A steer the session gate refuses writes nothing and is declined
/// (the host requeues it as a followup).
#[tokio::test]
async fn a_refused_steer_writes_nothing_and_declines() {
    let (_dir, record) = record_file("helper-refused-steer");
    let session_gate = TestGate::open();
    let handle = start_gated(&record, "helper-refused-steer", Some(&session_gate)).await;
    let turn = match handle.session.start_turn(input("hang"), &settings()).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    };
    session_gate.set_refuse(true);
    assert_eq!(
        handle.session.steer(&turn, input("steered")).await,
        SteerResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into()
        }
    );
    handle.session.shutdown().await;
    assert!(steer_texts(&record).is_empty(), "{:?}", methods(&record));
}

/// An allowed steer waits for its permit of the session gate and is written under it; the permit
/// goes with the write.
#[tokio::test]
async fn an_allowed_steer_is_written_under_a_permit_of_the_session_gate() {
    let (_dir, record) = record_file("helper-allowed-steer");
    let session_gate = TestGate::held();
    // The start's check, its initialize and the turn start.
    session_gate.release(3);
    let handle = start_gated(&record, "helper-allowed-steer", Some(&session_gate)).await;
    let session: Arc<dyn EngineSession> = Arc::from(handle.session);
    let turn = match session.start_turn(input("hang"), &settings()).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(session_gate.acquired(), 3);
    let steer = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.steer(&turn, input("steered")).await }
    });
    session_gate.until_waiting(1).await;
    assert!(
        steer_texts(&record).is_empty(),
        "the steer waits for its permit"
    );
    session_gate.release(1);
    let result = tokio::time::timeout(Duration::from_secs(10), steer)
        .await
        .expect("the steer answers once permitted")
        .unwrap();
    assert_eq!(result, SteerResult::Accepted);
    assert_eq!(steer_texts(&record), ["steered"]);
    assert_eq!(session_gate.acquired(), 4, "one permit for the steer");
    assert_eq!(session_gate.live(), 0, "the permit went with the write");
    session.shutdown().await;
}
