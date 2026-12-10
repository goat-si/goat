//! The host's unnamed interrupt stops the start the engine holds when it lands (goat2-host-core host_runs.rs
//! `spawn_start_interrupt`): a start already sent is interrupted once Muse admits it, one not yet sent is declined.
mod muse_native_support;
use std::time::Duration;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{EngineEvent, EngineFactory, TurnOutcome, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::json;

/// Bounded readiness wait: the fake logged `method` (it is now holding its answer).
async fn wait_for_frame(fixture: &Fixture, method: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while fixture.frames(method).is_empty() {
            // discipline-allow: test-fixed-sleep poll interval of the bounded readiness wait AGENTS.md asks for; nothing is read back after a sleep
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {method} within 10 s"));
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

/// A memory gate that never gives a permit (a memory pause that does not end), and says when it is asked.
struct HeldGate {
    asked: std::sync::Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl goat2_engine_api::SendGate for HeldGate {
    async fn acquire(&self) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
        self.asked.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn an_unnamed_interrupt_while_turn_start_waits_for_its_permit_declines_it() {
    let fixture = Fixture::new(json!({}));
    let handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let asked = std::sync::Arc::new(tokio::sync::Notify::new());
    let gate: std::sync::Arc<dyn goat2_engine_api::SendGate> = std::sync::Arc::new(HeldGate {
        asked: std::sync::Arc::clone(&asked),
    });
    let mode = settings(RuntimeMode::FullAccess);
    let (started, stopped) = tokio::join!(
        // Declined promptly by the stop, not by the 30 s permit deadline.
        tokio::time::timeout(
            Duration::from_secs(5),
            handle
                .session
                .start_turn_gated(input("go"), &mode, Some(gate))
        ),
        async {
            // Bounded readiness: turn/start is queued and waiting at the gate.
            tokio::time::timeout(Duration::from_secs(10), asked.notified())
                .await
                .expect("turn/start waits for its send permit");
            handle.session.interrupt("").await
        }
    );
    assert!(stopped.is_ok());
    let started = started.expect("the stop declines the start at once");
    assert!(
        matches!(started, TurnStartResult::Declined { .. }),
        "{started:?}"
    );
    assert!(fixture.frames("turn/start").is_empty());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_stopped_gated_start_offers_the_adopted_wake_again() {
    use goat2_contracts::TurnItemBody;
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}},
        {"method":"turn/started","params":{"sessionId":"$sessionId","turnId":"wake"}},
        {"method":"item/completed","params":{"sessionId":"$sessionId","turnId":"wake","item":{"itemId":"wake-message","turnId":"wake","kind":"agentMessage","revision":1,"status":"completed","text":"wake reply"}}},
        {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"wake","terminal":"completed"}}
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let mode = settings(RuntimeMode::FullAccess);
    assert!(matches!(
        handle.session.start_turn(input("first"), &mode).await,
        TurnStartResult::Accepted { .. }
    ));
    let first_offer = loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ContinuationRequested { key, .. } => break key,
            EngineEvent::Exited { reason } => panic!("exited: {reason}"),
            _ => {}
        }
    };
    // A gated start adopts the wake, waits at its gate, and is stopped there.
    let asked = std::sync::Arc::new(tokio::sync::Notify::new());
    let gate: std::sync::Arc<dyn goat2_engine_api::SendGate> = std::sync::Arc::new(HeldGate {
        asked: std::sync::Arc::clone(&asked),
    });
    let (started, stopped) = tokio::join!(
        tokio::time::timeout(
            Duration::from_secs(5),
            handle
                .session
                .start_turn_gated(input("second"), &mode, Some(gate))
        ),
        async {
            tokio::time::timeout(Duration::from_secs(10), asked.notified())
                .await
                .expect("turn/start waits for its send permit");
            handle.session.interrupt("").await
        }
    );
    assert!(stopped.is_ok());
    assert!(matches!(
        started.expect("declined at once"),
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(
        fixture.frames("turn/start").len(),
        1,
        "only the first turn was sent"
    );
    let mut withdrawn = false;
    let offer = loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ContinuationWithdrawn { key } if key == first_offer => withdrawn = true,
            EngineEvent::ContinuationRequested { key, .. } => break key,
            EngineEvent::Exited { reason } => panic!("exited: {reason}"),
            _ => {}
        }
    };
    assert!(withdrawn);
    assert_ne!(offer, first_offer);
    // The wake is still the session's: its continuation replays the held output.
    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_continuation(&offer, input("continue"), &mode)
        .await
    else {
        panic!("continuation declined");
    };
    let mut replayed = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ItemCompleted { item, .. } => {
                replayed |= matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "wake reply");
            }
            EngineEvent::TurnFinished { turn_id: id, .. } if id == turn_id => break,
            EngineEvent::Exited { reason } => panic!("exited: {reason}"),
            _ => {}
        }
    }
    assert!(replayed);
    handle.session.shutdown().await;
}
