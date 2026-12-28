//! An agent's own `computer` calls while GOAT controls the desktop, against the fake agent. No real desktop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::{RequestOutcome, RuntimeMode, TurnItem};
use goat2_engine_acp::computer_use::ComputerUseArbitration;
use goat2_engine_api::{EngineEvent, TurnOutcome};
use serde_json::{Value, json};

#[path = "support/scripted_agent.rs"]
mod scripted_agent;
use scripted_agent::*;

const SHARED: &str = "both will use the same mouse";
const REFUSED: &str = "GOAT refused the agent's own computer use";

/// A Devin session under `arbitration`, and whether GOAT controls the desktop.
fn devin(mode: RuntimeMode, arbitration: ComputerUseArbitration) -> (Agent, Arc<AtomicBool>) {
    let busy = Arc::new(AtomicBool::new(true));
    let mut agent = Agent::with("devin", mode, |flavor| {
        flavor.with_computer_use_arbitration(arbitration)
    });
    let asked = Arc::clone(&busy);
    agent.factory = agent
        .factory
        .with_desktop_control_probe(Arc::new(move || asked.load(Ordering::SeqCst)));
    (agent, busy)
}

fn click(call: &str) -> Value {
    json!({"request": PERMISSION, "params": {
        "sessionId": "$SESSION",
        "toolCall": {"toolCallId": call, "title": "Tool", "kind": "other",
            "_meta": {"cognition.ai/inferenceToolName": "computer",
                "cognition.ai/targetApplication": "Example Editor"},
            "rawInput": {"action": "left_click", "coordinate": [1, 2]}},
        "options": [
            {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
            {"optionId": "always", "name": "Always", "kind": "allow_always"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"}
        ]
    }})
}

/// The approval the session opens: its key, summary and card.
async fn approval(handle: &mut goat2_engine_api::EngineHandle) -> (String, String, TurnItem) {
    until(handle, |event| match event {
        EngineEvent::RequestOpened {
            key, summary, item, ..
        } => Some((
            key.clone(),
            summary.clone(),
            (**item.as_ref().expect("a card")).clone(),
        )),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn an_approval_says_that_goat_controls_the_desktop_too() {
    for (arbitration, busy_now, warned) in [
        (ComputerUseArbitration::Warn, true, true),
        (ComputerUseArbitration::Warn, false, false),
        (ComputerUseArbitration::Off, true, false),
        (ComputerUseArbitration::Deny, false, false),
    ] {
        let (agent, busy) = devin(RuntimeMode::ApprovalRequired, arbitration);
        busy.store(busy_now, Ordering::SeqCst);
        agent.plays(&[click("call-1")]);
        let mut handle = agent.start(None).await;
        agent.go(&handle).await;
        let (key, summary, card) = approval(&mut handle).await;
        assert_eq!(summary, "Computer use: left click in Example Editor");
        let card = serde_json::to_string(&card).unwrap();
        assert_eq!(card.contains(SHARED), warned, "{arbitration:?}: {card}");
        handle
            .session
            .answer_request(&key, answer(RequestOutcome::Accept))
            .await
            .unwrap();
        let (events, outcome) = rest(&mut handle).await;
        assert_eq!(outcome, TurnOutcome::Done);
        assert!(text(&events).contains(r#""optionId":"yes""#), "{events:?}");
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_denied_call_never_reaches_the_person() {
    for mode in [RuntimeMode::ApprovalRequired, RuntimeMode::FullAccess] {
        let (agent, _busy) = devin(mode, ComputerUseArbitration::Deny);
        agent.plays(&[click("call-1")]);
        let mut handle = agent.start(None).await;
        agent.go(&handle).await;
        let (events, _) = rest(&mut handle).await;
        assert!(
            events.iter().all(|event| opened(event).is_none()),
            "{events:?}"
        );
        assert!(text(&events).contains(r#""optionId":"no""#), "{events:?}");
        assert!(
            notices(&events)
                .iter()
                .any(|notice| notice.contains(REFUSED)),
            "{events:?}"
        );
        handle.session.shutdown().await;
    }
}

/// GOAT took the desktop while the approval waited.
#[tokio::test]
async fn an_answer_is_checked_against_the_desktop_of_that_moment() {
    let (agent, busy) = devin(RuntimeMode::ApprovalRequired, ComputerUseArbitration::Deny);
    busy.store(false, Ordering::SeqCst);
    agent.plays(&[click("call-1")]);
    let mut handle = agent.start(None).await;
    agent.go(&handle).await;
    let (key, ..) = approval(&mut handle).await;
    busy.store(true, Ordering::SeqCst);
    let _ = handle
        .session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await;
    let (events, _) = rest(&mut handle).await;
    assert!(!text(&events).contains(r#""optionId":"yes""#), "{events:?}");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn full_access_goes_ahead_and_tells_the_thread_once() {
    let (agent, _busy) = devin(RuntimeMode::FullAccess, ComputerUseArbitration::Warn);
    agent.plays(&[click("call-1"), click("call-2")]);
    let mut handle = agent.start(None).await;
    agent.go(&handle).await;
    let (events, outcome) = rest(&mut handle).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(text(&events).matches("optionId").count(), 2, "{events:?}");
    assert!(!text(&events).contains(r#""optionId":"no""#), "{events:?}");
    let told = notices(&events);
    let told = told
        .iter()
        .filter(|notice| notice.contains("own computer control"));
    assert_eq!(told.count(), 1, "{events:?}");
    handle.session.shutdown().await;
}
