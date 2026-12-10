//! The host's unnamed interrupt stops the start the engine holds when it lands (goat2-host-core host_runs.rs
//! `spawn_start_interrupt`): a start already sent is interrupted once Muse admits it, one not yet sent is declined.
mod muse_native_support;
use std::time::{Duration, Instant};

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{EngineEvent, EngineFactory, TurnOutcome, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::json;

/// Bounded readiness wait: the fake logged `method` (it is now holding its answer).
async fn wait_for_frame(fixture: &Fixture, method: &str) {
    // discipline-allow: test-wall-clock the readiness wait AGENTS.md asks for: bounded at 10 s before any short deadline
    let deadline = Instant::now() + Duration::from_secs(10);
    while fixture.frames(method).is_empty() {
        assert!(Instant::now() < deadline, "no {method} within 10 s");
        // discipline-allow: test-fixed-sleep poll interval of that bounded readiness wait; nothing is read back after a sleep
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn an_unnamed_interrupt_during_admission_interrupts_the_admitted_turn() {
    let fixture = Fixture::new(json!({ "delayMs": { "turn/start": 1500 } }));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let mode = settings(RuntimeMode::FullAccess);
    let (started, stopped) = tokio::join!(handle.session.start_turn(input("go"), &mode), async {
        wait_for_frame(&fixture, "turn/start").await;
        handle.session.interrupt("").await
    });
    assert!(stopped.is_ok());
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("{started:?}");
    };
    let outcome = loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::TurnFinished {
                turn_id: id,
                outcome,
            } if id == turn_id => break outcome,
            EngineEvent::Exited { reason } => panic!("exited: {reason}"),
            _ => {}
        }
    };
    assert_eq!(outcome, TurnOutcome::Interrupted);
    let interrupts = fixture.frames("turn/interrupt");
    assert!(
        interrupts
            .iter()
            .any(|frame| frame["params"]["turnId"] == json!(turn_id)),
        "{interrupts:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_unnamed_interrupt_before_turn_start_declines_the_start() {
    let fixture = Fixture::new(json!({ "delayMs": { "session/setModel": 1500 } }));
    let handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let mut mode = settings(RuntimeMode::FullAccess);
    mode.model_selection.model = "muse-other".into();
    let (started, stopped) = tokio::join!(handle.session.start_turn(input("go"), &mode), async {
        wait_for_frame(&fixture, "session/setModel").await;
        handle.session.interrupt("").await
    });
    assert!(stopped.is_ok());
    assert!(
        matches!(started, TurnStartResult::Declined { .. }),
        "{started:?}"
    );
    assert!(fixture.frames("turn/start").is_empty());
    handle.session.shutdown().await;
}
