//! A message between bots that the person has to approve counts, returns its result and can be stopped like any other.

use std::sync::{Arc, atomic::AtomicBool};

use goat2_contracts::{
    BotExchangeLegState, BotExchangeState, ClientFrame, LogEvent, RuntimeMode, ThreadChanged,
    ThreadId,
};
use goat2_host::api::{SurfaceResult, WsHost};
use goat2_host::bot::board_collab;
use serde_json::json;

use super::common::results;
use super::world::{World, eventually, outcome};

fn mode(w: &World, thread: &ThreadId, mode: RuntimeMode) {
    let change = ThreadChanged {
        runtime_mode: Some(mode),
        ..Default::default()
    };
    (w.host
        .append(thread, vec![LogEvent::ThreadChanged(Box::new(change))]))
    .unwrap();
}

/// The first bot wants to hand work to the second one, which may do more than it. Returns the approval that waits.
async fn asks_first(w: &World, a: &ThreadId, b: &ThreadId) -> String {
    mode(w, a, RuntimeMode::ApprovalRequired);
    mode(w, b, RuntimeMode::Auto);
    w.person(a, "what does it cost").await;
    let sent = w.send(&w.caller(a).await, b, "look up the price").await;
    let SurfaceResult::NeedsHuman { handoff, .. } = sent else {
        panic!("{sent:?}")
    };
    w.finish(a, "I need your approval.").await;
    handoff.handoff_id
}

async fn answer(w: &World, thread: &ThreadId, request: &str, outcome: &str) -> Result<(), String> {
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "resolve_request", "reqId": outcome, "clientRequestId": outcome,
        "threadId": thread, "requestId": request, "outcome": outcome
    }))
    .unwrap();
    let here = Arc::new(AtomicBool::new(true));
    let answered = w.host.command_from_connection(1, here, frame).await;
    answered.map(|_| ()).map_err(|e| e.message)
}

#[tokio::test]
async fn an_approved_message_has_a_card_and_its_result_comes_back() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let request = asks_first(&w, &a, &b).await;
    assert_eq!(w.leg_states(&a), [BotExchangeLegState::NotSent]);
    answer(&w, &a, &request, "accept").await.unwrap();
    w.read(&b, "look up the price").await;
    assert_eq!(w.leg_states(&a), [BotExchangeLegState::Working]);
    w.finish(&b, "It costs 42.").await;
    eventually("the result", || !results(&w, &a).is_empty()).await;
    assert!(results(&w, &a)[0].contains("It costs 42."));
}

#[tokio::test]
async fn an_approved_message_can_be_stopped() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let request = asks_first(&w, &a, &b).await;
    answer(&w, &a, &request, "accept").await.unwrap();
    w.read(&b, "look up the price").await;
    let card = board_collab::list(&w.host, &a).exchanges.remove(0);
    let stop: ClientFrame = serde_json::from_value(json!({
        "type": "bot_exchange_action", "reqId": "s", "clientRequestId": "s", "threadId": a,
        "exchangeId": card.exchange_id, "action": "stop"
    }))
    .unwrap();
    w.host.command(stop).await.unwrap();
    eventually("the run ends", || w.active_run(&b).is_none()).await;
    let state = board_collab::list(&w.host, &a).exchanges[0].state.clone();
    assert_eq!(state, BotExchangeState::Stopped);
}

#[tokio::test]
async fn a_declined_message_is_never_sent_and_the_card_says_so() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let request = asks_first(&w, &a, &b).await;
    answer(&w, &a, &request, "decline").await.unwrap();
    w.settle().await;
    assert_eq!(w.leg_states(&a), [BotExchangeLegState::NotSent]);
    assert!(w.active_run(&b).is_none());
}

/// The person is not asked about a message that the limit refuses anyway.
#[tokio::test]
async fn the_limit_is_checked_before_the_person_is_asked() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    for n in 0..4 {
        let (from, to) = if n % 2 == 0 { (&a, &b) } else { (&b, &a) };
        let text = format!("hop {n}");
        super::world::ok(&w.send(&w.caller(from).await, to, &text).await);
        w.read(to, &text).await;
    }
    mode(&w, &a, RuntimeMode::ApprovalRequired);
    mode(&w, &b, RuntimeMode::Auto);
    let sent = w.send(&w.caller(&a).await, &b, "hop 5").await;
    assert!(
        !matches!(sent, SurfaceResult::NeedsHuman { .. }),
        "{sent:?}"
    );
    assert_ne!(outcome(&sent), "sent");
}
