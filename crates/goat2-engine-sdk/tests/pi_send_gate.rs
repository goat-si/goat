//! P0-01.8 (GOAT 1 #3973): the Pi and OmO driver writes GOAT memory only under the host's send
//! gate: the launch arguments (`--append-system-prompt`) and the prompt that starts a turn. The
//! fake Pi (src/bin/fake_pi.rs) records its argv and every stdin line it received.

mod send_gate_support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, ProviderInstanceId, RequestOutcome, RuntimeMode,
    ThreadId,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    Instructions, LaunchSpec, McpEndpoint, RequestAnswer, SEND_REFUSED_MEMORY_WITHDRAWN,
    SessionSpec, SteerResult, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};
use send_gate_support::{TestGate, received, record_file, until};
use serde_json::Value;

const MEMORY: &str = "<goat_memory>pi send gate fact</goat_memory>";

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("pi"),
        model: "fake/fake-model".into(),
        options: None,
    }
}

/// Pi's cache folder goes inside the test's own record folder, removed with its guard.
fn factory(dir: &Path) -> PiFactory {
    PiFactory::new(PiProfile::Pi).with_cache_dir(dir.join("pi-cache"))
}

fn settings() -> TurnSettings {
    TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: model(),
        runtime_mode: RuntimeMode::FullAccess,
    }
}

fn spec(id: &str, record: &Path, preamble: Option<&str>) -> SessionSpec {
    SessionSpec {
        thread_id: ThreadId::from(id),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("pi"),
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
            first_message_preamble: preamble.map(str::to_owned),
        }),
        instance: Some(goat2_engine_api::ProviderTarget {
            instance_id: "pi".into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
                args: vec![],
                env: [(
                    "FAKE_PI_RECORD".to_owned(),
                    record.to_string_lossy().into_owned(),
                )]
                .into_iter()
                .collect(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
        provider_catalog_epoch: 0,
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
        attachments: vec![],
    }]
}

/// The messages of every prompt Pi received.
fn prompts(record: &Path) -> Vec<String> {
    received(record)
        .unwrap_or_default()
        .iter()
        .filter(|line| line.get("type").and_then(Value::as_str) == Some("prompt"))
        .filter_map(|line| {
            line.get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

async fn start_gated_in(
    dir: &Path,
    id: &str,
    record: &Path,
    preamble: Option<&str>,
    gate: Option<&Arc<TestGate>>,
) -> EngineHandle {
    factory(dir)
        .start_gated(spec(id, record, preamble), gate.map(TestGate::as_gate))
        .await
        .expect("the fake Pi starts")
}

type Events = tokio::sync::mpsc::UnboundedReceiver<EngineEvent>;

async fn next(events: &mut Events) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("event within 10s")
        .expect("event stream open")
}

async fn until_finished(events: &mut Events) {
    loop {
        if matches!(
            next(events).await,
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
async fn a_refused_start_spawns_no_pi_and_is_not_allowed() {
    let (dir, record) = record_file("pi-refused-start");
    let started = factory(dir.path())
        .start_gated(
            spec("pi-refused-start", &record, None),
            Some(TestGate::refusing().as_gate()),
        )
        .await;
    match started {
        Err(EngineError::NotAllowed(reason)) => {
            assert!(goat2_engine_api::is_send_refused(&reason), "{reason}")
        }
        Err(other) => panic!("expected NotAllowed(SEND_REFUSED), got {other:?}"),
        Ok(_) => panic!("expected NotAllowed(SEND_REFUSED), Pi started"),
    }
    assert!(received(&record).is_none(), "no Pi process was started");
}

#[tokio::test]
async fn an_allowed_start_spawns_under_its_permit_and_drops_it() {
    let (dir, record) = record_file("pi-allowed-start");
    let gate = TestGate::open();
    let h = start_gated_in(dir.path(), "pi-allowed-start", &record, None, Some(&gate)).await;
    assert!(factory(dir.path()).send_gate_support());
    assert!(h.session.send_gate_support());
    let argv = received(&record).expect("Pi started")[0]["argv"].to_string();
    assert!(argv.contains("pi send gate fact"), "{argv}");
    assert_eq!(gate.acquired(), 1, "one permit, across the spawn");
    assert_eq!(gate.live(), 0, "no permit outlives the spawn");
    h.session.shutdown().await;
}

#[tokio::test]
async fn a_refused_turn_writes_nothing_keeps_the_preamble_and_is_not_retried() {
    let (dir, record) = record_file("pi-refused-turn");
    let mut h = start_gated_in(
        dir.path(),
        "pi-refused-turn",
        &record,
        Some("PREAMBLE"),
        Some(&TestGate::open()),
    )
    .await;
    assert_eq!(
        h.session
            .start_turn_gated(
                input("recalled"),
                &settings(),
                Some(TestGate::refusing().as_gate())
            )
            .await,
        refused()
    );
    let next = h.session.start_turn(input("hello"), &settings()).await;
    assert!(matches!(next, TurnStartResult::Accepted { .. }), "{next:?}");
    until_finished(&mut h.events).await;
    assert_eq!(
        prompts(&record),
        ["PREAMBLE\n\nhello"],
        "the refused prompt was never written and the preamble went with the next one"
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn a_turn_without_a_gate_goes_through_the_session_gate() {
    let (dir, record) = record_file("pi-session-gate");
    let session_gate = TestGate::open();
    let h = start_gated_in(
        dir.path(),
        "pi-session-gate",
        &record,
        None,
        Some(&session_gate),
    )
    .await;
    // Memory goes off after the start: Pi sends its system prompt with every model call.
    session_gate.set_refuse(true);
    assert_eq!(
        h.session.start_turn(input("hello"), &settings()).await,
        refused()
    );
    h.session.shutdown().await;
    assert!(prompts(&record).is_empty(), "{:?}", received(&record));
}

#[tokio::test]
async fn an_ungated_answer_passes_a_gated_turn_waiting_for_its_permit() {
    let (dir, record) = record_file("pi-ungated-passes");
    let mut h = start_gated_in(dir.path(), "pi-ungated-passes", &record, None, None).await;
    assert!(matches!(
        h.session
            .start_turn(input("background-dialog"), &settings())
            .await,
        TurnStartResult::Accepted { .. }
    ));
    until_finished(&mut h.events).await;
    let session: Arc<dyn EngineSession> = Arc::from(h.session);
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
    // The idle check Pi answers before the gate raises its background dialog.
    loop {
        if matches!(next(&mut h.events).await, EngineEvent::SessionRequestOpened { key, .. } if key == "background-1")
        {
            break;
        }
    }
    turn_gate.until_waiting(1).await;
    session
        .answer_request(
            "background-1",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("the answer is written while the gated prompt waits");
    // Written once answer_request returns; Pi records it when it reads it.
    until(
        || {
            received(&record)
                .unwrap_or_default()
                .iter()
                .any(|line| line["type"] == "extension_ui_response" && line["id"] == "background-1")
        },
        "Pi to read the answer",
    )
    .await;
    assert!(
        !prompts(&record).iter().any(|p| p == "gated"),
        "it still waits"
    );
    turn_gate.release(1);
    let result = tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .expect("the gated turn answers once permitted")
        .unwrap();
    assert!(
        matches!(result, TurnStartResult::Accepted { .. }),
        "{result:?}"
    );
    until(
        || prompts(&record).iter().any(|p| p == "gated"),
        "Pi to read the gated prompt",
    )
    .await;
    assert_eq!(turn_gate.live(), 0, "the permit went with the write");
    session.shutdown().await;
}

#[tokio::test]
async fn an_abandoned_gated_turn_is_never_written() {
    let (dir, record) = record_file("pi-abandoned");
    let mut h = start_gated_in(dir.path(), "pi-abandoned", &record, None, None).await;
    let session: Arc<dyn EngineSession> = Arc::from(h.session);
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
    turn.abort();
    assert!(turn.await.unwrap_err().is_cancelled());
    until(|| turn_gate.waiting() == 0, "the abandoned wait to end").await;
    turn_gate.release(1);
    let next_turn = session.start_turn(input("hello"), &settings()).await;
    assert!(
        matches!(next_turn, TurnStartResult::Accepted { .. }),
        "{next_turn:?}"
    );
    until_finished(&mut h.events).await;
    assert_eq!(prompts(&record), ["hello"]);
    assert_eq!(turn_gate.acquired(), 0);
    session.shutdown().await;
}

#[tokio::test]
async fn a_stop_while_a_gated_turn_waits_does_not_hang_and_writes_nothing() {
    let (dir, record) = record_file("pi-stop-waiting");
    let h = start_gated_in(dir.path(), "pi-stop-waiting", &record, None, None).await;
    let session: Arc<dyn EngineSession> = Arc::from(h.session);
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
    assert!(prompts(&record).is_empty(), "{:?}", received(&record));
}
/// P0-01.8 review P2-1: a Pi steer is a `prompt` (streamingBehavior 'steer') and Pi sends its
/// system prompt (`--append-system-prompt`) with every model call, so a steer accepted after the
/// agent went idle starts a new memory-bearing call. A steer the session gate refuses writes
/// nothing and is declined (the host requeues it as a followup).
#[tokio::test]
async fn a_refused_steer_writes_nothing_and_declines() {
    let (dir, record) = record_file("pi-refused-steer");
    let session_gate = TestGate::open();
    let h = start_gated_in(
        dir.path(),
        "pi-refused-steer",
        &record,
        None,
        Some(&session_gate),
    )
    .await;
    let turn = match h.session.start_turn(input("hang"), &settings()).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    };
    session_gate.set_refuse(true);
    assert_eq!(
        h.session.steer(&turn, input("steered")).await,
        SteerResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into()
        }
    );
    h.session.shutdown().await;
    assert_eq!(
        prompts(&record),
        ["hang"],
        "the refused steer was never written"
    );
}

/// An allowed steer waits for its permit of the session gate and is written under it (the writer
/// holds the permit across the write and its flush); the permit goes with the write.
#[tokio::test]
async fn an_allowed_steer_is_written_under_a_permit_of_the_session_gate() {
    let (dir, record) = record_file("pi-allowed-steer");
    let session_gate = TestGate::held();
    // The spawn and the turn start.
    session_gate.release(2);
    let h = start_gated_in(
        dir.path(),
        "pi-allowed-steer",
        &record,
        None,
        Some(&session_gate),
    )
    .await;
    let session: Arc<dyn EngineSession> = Arc::from(h.session);
    let turn = match session.start_turn(input("hang"), &settings()).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(session_gate.acquired(), 2);
    let steer = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.steer(&turn, input("steered")).await }
    });
    session_gate.until_waiting(1).await;
    assert_eq!(prompts(&record), ["hang"], "the steer waits for its permit");
    session_gate.release(1);
    let result = tokio::time::timeout(Duration::from_secs(10), steer)
        .await
        .expect("the steer answers once permitted")
        .unwrap();
    assert_eq!(result, SteerResult::Accepted);
    assert_eq!(prompts(&record), ["hang", "steered"]);
    assert_eq!(session_gate.acquired(), 3, "one permit for the steer");
    assert_eq!(session_gate.live(), 0, "the permit went with the write");
    session.shutdown().await;
}
