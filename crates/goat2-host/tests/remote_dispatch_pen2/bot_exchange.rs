//! Bots on two machines talk to each other: one count, one result, one Stop
//! (docs/design/devlog/2026-12-25-bot-to-bot-ux.md D10).

use super::*;

use goat2_contracts::{
    BotExchangeActionKnown, BotExchangeLegState, BotExchangeState, BotExchangeSummary, BotRole,
    CommandValue,
};
use goat2_host::api::WsHost as _;

struct Pair {
    a: PeerNodeHarness,
    b: PeerNodeHarness,
    /// The conversation of the main bot on each machine.
    bot_a: ThreadId,
    bot_b: ThreadId,
}

fn main_bot(host: &Host) -> ThreadId {
    (host.bots().into_iter().find(|b| b.role == BotRole::Main))
        .unwrap()
        .session_thread_id
}

async fn pair() -> Pair {
    let peer = |node| make_peer_with(node, &["peer-a", "peer-b"], manual_script(), |_| {});
    let (a, b) = (peer("peer-a").await, peer("peer-b").await);
    delegation_delivery::connect(&a, &b);
    let (bot_a, bot_b) = (main_bot(&a.host), main_bot(&b.host));
    Pair { a, b, bot_a, bot_b }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
}

async fn person(peer: &PeerNodeHarness, thread: &ThreadId, text: &str) {
    let frame = serde_json::json!({
        "type": "send_input", "reqId": text, "clientRequestId": text, "threadId": thread, "text": text, "mode": "followup"
    });
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    peer.host.command(frame).await.unwrap();
}

/// A run of `thread` was given `text`.
async fn reads(peer: &PeerNodeHarness, thread: &ThreadId, text: &str) -> Caller {
    until(&format!("{thread} reads {text}"), || {
        peer.fake.calls().into_iter().any(|call| match call {
            FakeCall::Turn {
                thread_id, texts, ..
            }
            | FakeCall::Steer {
                thread_id, texts, ..
            } => &thread_id == thread && texts.iter().any(|t| t.contains(text)),
            _ => false,
        })
    })
    .await;
    wait_for_active_caller(&peer.host, &peer.fake, thread).await
}

async fn send(
    from: &PeerNodeHarness,
    caller: &Caller,
    to: (&str, &ThreadId),
    text: &str,
) -> SurfaceResult {
    let args = serde_json::json!({
        "threadId": to.1, "host": to.0, "text": text, "clientRequestId": text.replace(' ', "-")
    });
    from.host
        .mcp()
        .thread_send(caller, serde_json::from_value(args).unwrap())
        .await
}

fn reason(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        _ => "sent".into(),
    }
}

fn card(peer: &PeerNodeHarness, thread: &ThreadId) -> Option<BotExchangeSummary> {
    (peer
        .host
        .store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .rev())
    .find_map(|l| match l.event {
        LogEvent::BotExchangeChanged(c) => Some(c.exchange),
        _ => None,
    })
}

async fn act(
    peer: &PeerNodeHarness,
    thread: &ThreadId,
    action: BotExchangeActionKnown,
    leg: Option<String>,
) -> CommandValue {
    let card = card(peer, thread).unwrap();
    let frame = ClientFrame::BotExchangeAction {
        req_id: "act".into(),
        client_request_id: format!("act-{action:?}"),
        thread_id: thread.clone(),
        exchange_id: card.exchange_id,
        action,
        revision: Some(card.revision),
        leg_id: leg,
        machine: None,
    };
    peer.host.command(frame).await.unwrap()
}

#[tokio::test]
async fn the_count_goes_on_across_machines() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "hop one").await);
    let cb = reads(&p.b, &p.bot_b, "hop one").await;
    unwrap_ok(send(&p.b, &cb, ("peer-a", &p.bot_a), "hop two").await);
    reads(&p.a, &p.bot_a, "hop two").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "hop three").await);
    reads(&p.b, &p.bot_b, "hop three").await;
    unwrap_ok(send(&p.b, &cb, ("peer-a", &p.bot_a), "hop four").await);
    reads(&p.a, &p.bot_a, "hop four").await;
    let fifth = send(&p.a, &ca, ("peer-b", &p.bot_b), "hop five").await;
    assert_eq!(reason(&fifth), "hop_limit", "{fifth:?}");
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn a_result_comes_back_from_the_other_machine_once() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    assert!(p.a.fake.finish_turn(&p.bot_a, "I asked the other machine."));
    reads(&p.b, &p.bot_b, "look up the price").await;
    until("the request on the card", || {
        card(&p.a, &p.bot_a).is_some_and(|c| c.state == BotExchangeState::Active)
    })
    .await;
    let to = card(&p.a, &p.bot_a).unwrap().latest_leg.unwrap().to;
    assert_eq!(
        (to.machine.as_deref(), &to.thread_id),
        (Some("peer-b"), &p.bot_b)
    );
    assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
    reads(&p.a, &p.bot_a, "It costs 42.").await;
    until("an answered request", || {
        card(&p.a, &p.bot_a).is_some_and(|c| {
            c.latest_leg
                .is_some_and(|l| l.state == BotExchangeLegState::Answered)
        })
    })
    .await;
    let results = (p.a.host.store().read_after(&p.bot_a, 0).unwrap().iter())
        .filter(
            |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("It costs 42.")),
        )
        .count();
    assert_eq!(results, 1);
    assert!(
        card(&p.b, &p.bot_b).is_none(),
        "the card is only where it started"
    );
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn stop_reaches_the_other_machine() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    reads(&p.b, &p.bot_b, "look up the price").await;
    until("a card", || card(&p.a, &p.bot_a).is_some()).await;
    act(&p.a, &p.bot_a, BotExchangeActionKnown::Stop, None).await;
    until("the run on the other machine ended", || {
        p.b.host
            .runtime_of(&p.bot_b)
            .is_none_or(|rt| rt.active_run.is_none())
    })
    .await;
    until("a stopped card", || {
        card(&p.a, &p.bot_a).is_some_and(|c| c.state == BotExchangeState::Stopped)
    })
    .await;
    let again = send(&p.a, &ca, ("peer-b", &p.bot_b), "once more").await;
    assert_eq!(reason(&again), "exchange_stopped");
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}
