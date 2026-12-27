//! What a person sees of an exchange, and what they can do with it: the card in the conversation where it started, Stop,
//! and Continue after the limit.

use goat2_contracts::{
    BotExchangeAction, BotExchangeActionKnown, BotExchangeLegState, BotExchangeReason,
    BotExchangeState, BotExchangeSummary, ClientFrame, CommandValue, LogEvent, ThreadId,
};
use goat2_host::api::{McpHost as _, SurfaceResult, WsHost};
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::json;

use super::world::{World, eventually, ok, outcome};

/// Every state of the exchanges shown in `thread`, the oldest first, with the `seq` of its line.
fn lines(w: &World, thread: &ThreadId) -> Vec<(u64, Option<u64>, BotExchangeSummary)> {
    (w.host.store().read_after(thread, 0).unwrap().into_iter())
        .filter_map(|l| match l.event {
            LogEvent::BotExchangeChanged(c) => Some((l.seq, c.first_seq, c.exchange)),
            _ => None,
        })
        .collect()
}

async fn card_in(w: &World, thread: &ThreadId, state: BotExchangeState) -> BotExchangeSummary {
    eventually(&format!("a card that says {state:?}"), || {
        (lines(w, thread).last()).is_some_and(|(_, _, card)| card.state == state)
    })
    .await;
    lines(w, thread).pop().unwrap().2
}

async fn act(
    w: &World,
    thread: &ThreadId,
    card: &BotExchangeSummary,
    action: BotExchangeActionKnown,
    key: &str,
) -> Result<CommandValue, String> {
    let act = ClientFrame::BotExchangeAction {
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        exchange_id: card.exchange_id.clone(),
        action,
        revision: Some(card.revision),
        leg_id: None,
        machine: None,
    };
    w.host.command(act).await.map_err(|e| e.reason)
}

#[tokio::test]
async fn one_card_shows_the_exchange_from_request_to_result() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "what does it cost").await;
    ok(&w.send(&w.caller(&a).await, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    eventually("a request at work", || {
        (lines(&w, &a).last()).is_some_and(|(_, _, card)| {
            card.latest_leg.as_ref().map(|l| &l.state) == Some(&BotExchangeLegState::Working)
        })
    })
    .await;
    let card = lines(&w, &a).pop().unwrap().2;
    assert_eq!(card.state, BotExchangeState::Active);
    assert_eq!((card.hop, card.max_hops, card.leg_count), (1, 4, 1));
    assert_eq!(card.origin.thread_id, a);
    assert_eq!(card.participant_count, 2);
    assert_eq!(card.actions, [BotExchangeAction::Stop]);
    let leg = card.latest_leg.unwrap();
    assert_eq!(
        (leg.subject.as_str(), &leg.to.thread_id),
        ("look up the price", &b)
    );
    w.finish(&a, "I asked Scout.").await;
    w.finish(&b, "It costs 42.").await;
    w.read(&a, "It costs 42.").await;
    let card = card_in(&w, &a, BotExchangeState::Completed).await;
    assert_eq!(
        card.latest_leg.unwrap().state,
        BotExchangeLegState::Answered
    );
    assert!(card.actions.is_empty());
    // One place in the conversation, and every change is a new revision.
    let all = lines(&w, &a);
    assert_eq!(all[0].1, None);
    assert!(
        all[1..]
            .iter()
            .all(|(_, first, _)| *first == Some(all[0].0))
    );
    assert!(
        all.windows(2)
            .all(|two| two[0].2.revision < two[1].2.revision)
    );
    assert!(
        lines(&w, &b).is_empty(),
        "the card is only where it started"
    );
    w.host.shutdown().await;
}

/// Stop reaches every bot that works for the exchange and nobody else.
#[tokio::test]
async fn stop_ends_the_work_of_the_exchange_and_not_the_persons() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&c, "sort my mail").await;
    w.caller(&c).await;
    w.person(&a, "compare the prices").await;
    ok(&w.send(&w.caller(&a).await, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let cb = w.caller(&b).await;
    ok(&w.queue(&cb, &c, "check the price").await);
    let (run_a, run_c) = (w.active_run(&a), w.active_run(&c));
    let card = card_in(&w, &a, BotExchangeState::Active).await;
    act(&w, &a, &card, BotExchangeActionKnown::Stop, "stop")
        .await
        .unwrap();
    let card = card_in(&w, &a, BotExchangeState::Stopped).await;
    assert!(card.actions.is_empty());
    assert_eq!(w.active_run(&b), None, "the bot that worked for it stopped");
    assert_eq!((w.active_run(&a), w.active_run(&c)), (run_a, run_c));
    let ca = w.caller(&a).await;
    assert_eq!(
        outcome(&w.send(&ca, &b, "once more").await),
        "exchange_stopped"
    );
    // The queued request is gone, and the person's work goes on to its end.
    w.finish(&c, "Your mail is sorted.").await;
    eventually("the person's answer", || {
        w.person_reads(&c) == ["Your mail is sorted."]
    })
    .await;
    assert!(!(w.fake.turn_texts(&c).iter()).any(|t| t.contains("check the price")));
    // A new message of the person starts a new exchange.
    w.finish(&a, "Stopped.").await;
    w.person(&a, "ask Scout again").await;
    w.read(&a, "ask Scout again").await;
    ok(&w.send(&w.caller(&a).await, &b, "look it up again").await);
    w.host.shutdown().await;
}

/// A run that also carries the person's own message is theirs. It goes on, and hands nothing on in the stopped exchange.
#[tokio::test]
async fn stop_leaves_a_run_with_the_persons_message_alone() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    w.person(&b, "sort my mail").await;
    w.caller(&b).await;
    ok(&w.send(&w.caller(&a).await, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let run = w.active_run(&b);
    let card = card_in(&w, &a, BotExchangeState::Active).await;
    act(&w, &a, &card, BotExchangeActionKnown::Stop, "stop")
        .await
        .unwrap();
    assert_eq!(w.active_run(&b), run);
    assert_eq!(
        outcome(&w.send(&w.caller(&b).await, &a, "it costs 42").await),
        "exchange_stopped"
    );
    w.finish(&b, "Your mail is sorted.").await;
    eventually("the person's answer", || {
        w.person_reads(&b) == ["Your mail is sorted."]
    })
    .await;
    card_in(&w, &a, BotExchangeState::Stopped).await;
    // The late result wakes nobody.
    assert!(w.inputs(&a, "Your mail is sorted.").is_empty());
    w.host.shutdown().await;
}

async fn four_hand_offs(w: &World, a: &ThreadId, b: &ThreadId) {
    w.person(a, "compare the prices").await;
    let ca = w.caller(a).await;
    ok(&w.send(&ca, b, "hop one").await);
    w.read(b, "hop one").await;
    let cb = w.caller(b).await;
    ok(&w.send(&cb, a, "hop two").await);
    w.read(a, "hop two").await;
    ok(&w.send(&ca, b, "hop three").await);
    w.read(b, "hop three").await;
    ok(&w.send(&cb, a, "hop four").await);
    w.read(a, "hop four").await;
    assert_eq!(outcome(&w.send(&ca, b, "hop five").await), "hop_limit");
    w.finish(b, "Done.").await;
    w.finish(a, "Done.").await;
}

#[tokio::test]
async fn continue_allows_four_more_hand_offs_and_wakes_the_bot_that_was_refused() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    four_hand_offs(&w, &a, &b).await;
    let card = card_in(&w, &a, BotExchangeState::LimitReached).await;
    assert_eq!(card.reason, Some(BotExchangeReason::HopLimit));
    assert_eq!(card.actions, [BotExchangeAction::Continue]);
    assert_eq!(
        card.latest_leg.as_ref().unwrap().state,
        BotExchangeLegState::NotSent
    );
    let mut old = card.clone();
    old.revision -= 1;
    let act = |card: BotExchangeSummary, key: &'static str| {
        let (w, a) = (&w, &a);
        async move { act(w, a, &card, BotExchangeActionKnown::Continue, key).await }
    };
    assert_eq!(act(old, "old").await.unwrap_err(), "stale_revision");
    act(card, "go-on").await.unwrap();
    w.read(&a, "[GOAT] The person lets").await;
    ok(&w.send(&w.caller(&a).await, &b, "hop five again").await);
    eventually("a higher limit on the card", || {
        lines(&w, &a)
            .last()
            .is_some_and(|(_, _, card)| (card.hop, card.max_hops) == (5, 8))
    })
    .await;
    w.host.shutdown().await;
}

/// The bots stopped by a person stay stopped.
#[tokio::test]
async fn a_stopped_exchange_cannot_continue() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    ok(&w.send(&w.caller(&a).await, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let card = card_in(&w, &a, BotExchangeState::Active).await;
    act(&w, &a, &card, BotExchangeActionKnown::Stop, "stop")
        .await
        .unwrap();
    let card = card_in(&w, &a, BotExchangeState::Stopped).await;
    let refused = act(&w, &a, &card, BotExchangeActionKnown::Continue, "go-on").await;
    assert_eq!(refused.unwrap_err(), "not_available");
    w.host.shutdown().await;
}

#[tokio::test]
async fn an_exchange_is_listed_and_read_where_it_started() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "price in the shop").await);
    ok(&w.send(&ca, &c, "price on the web").await);
    let ask = |kind: &str, thread: &ThreadId, exchange: Option<&str>| {
        let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": format!("{kind} {thread}"), "threadId": thread});
        if let Some(id) = exchange {
            frame["exchangeId"] = json!(id);
        }
        serde_json::from_value::<ClientFrame>(frame).unwrap()
    };
    let listed = w
        .host
        .command(ask("bot_exchange_list", &a, None))
        .await
        .unwrap();
    let listed = listed.bot_exchanges.unwrap().exchanges;
    assert_eq!(listed.len(), 1);
    let id = listed[0].exchange_id.clone();
    let page = w
        .host
        .command(ask("bot_exchange_read", &a, Some(&id)))
        .await
        .unwrap();
    let page = page.bot_exchange_page.unwrap();
    let subjects: Vec<_> = page.legs.iter().map(|l| l.subject.as_str()).collect();
    assert_eq!(subjects, ["price in the shop", "price on the web"]);
    assert_eq!(page.next, None);
    let elsewhere = w
        .host
        .command(ask("bot_exchange_read", &b, Some(&id)))
        .await;
    assert_eq!(elsewhere.unwrap_err().reason, "not_found");
    w.host.shutdown().await;
}

/// An exchange that starts in a thread that is no bot's is counted and has no card.
#[tokio::test]
async fn an_ordinary_thread_shows_no_card() {
    let w = World::new().await;
    let (_, b, _) = w.bots();
    let thread = w.ordinary_thread("notes").await;
    w.person(&thread, "ask Scout").await;
    w.read(&thread, "ask Scout").await;
    ok(&w
        .send(&w.caller(&thread).await, &b, "look up the price")
        .await);
    w.read(&b, "look up the price").await;
    w.finish(&b, "It costs 42.").await;
    w.read(&thread, "It costs 42.").await;
    assert!(lines(&w, &thread).is_empty() && lines(&w, &b).is_empty());
    w.host.shutdown().await;
}

/// The host was off for two days with a request open. The asker still hears how it ended, and may go on.
#[tokio::test]
async fn an_open_request_outlives_the_age_of_an_exchange() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "what does it cost").await;
    ok(&w.send(&w.caller(&a).await, &b, "look up the price").await);
    w.finish(&a, "I asked Scout.").await;
    w.read(&b, "look up the price").await;
    card_in(&w, &a, BotExchangeState::Active).await;
    let w = w.restart_after(48).await;
    w.read(&a, "ended without an answer").await;
    ok(&w.send(&w.caller(&a).await, &c, "then you look it up").await);
    assert_eq!(w.flows().len(), 1, "one exchange and one count");
    w.host.shutdown().await;
}

/// The host forgets an exchange after a day. Its card then offers nothing that cannot be done any more.
#[tokio::test]
async fn the_card_of_an_old_exchange_has_no_buttons() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let (ca, text) = (w.caller(&a).await, ["one", "two", "three", "four"]);
    for (turn, text) in text.into_iter().enumerate() {
        let (from, to) = if turn % 2 == 0 { (&a, &b) } else { (&b, &a) };
        ok(&w.send(&w.caller(from).await, to, text).await);
        w.read(to, text).await;
    }
    assert_eq!(outcome(&w.send(&ca, &b, "five").await), "hop_limit");
    w.finish(&b, "Done.").await;
    w.finish(&a, "Done.").await;
    let card = card_in(&w, &a, BotExchangeState::LimitReached).await;
    assert_eq!(card.actions, [BotExchangeAction::Continue]);
    let w = w.restart_after(48).await;
    eventually("a card without buttons", || {
        (lines(&w, &a).last()).is_some_and(|(_, _, card)| card.actions.is_empty())
    })
    .await;
    w.host.shutdown().await;
}

/// The card quotes messages to other bots. An agent that reads the conversation does not get them.
#[tokio::test]
async fn an_agent_that_reads_the_conversation_does_not_see_the_card() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "what does it cost").await;
    ok(&w
        .send(&w.caller(&a).await, &b, "look up the secret price")
        .await);
    w.read(&b, "look up the secret price").await;
    card_in(&w, &a, BotExchangeState::Active).await;
    w.person(&c, "read the chat").await;
    let read = serde_json::from_value(serde_json::json!({"threadId": a, "limit": 100})).unwrap();
    let read = w.host.mcp().thread_read(&w.caller(&c).await, read).await;
    let SurfaceResult::Ok { value, .. } = read else {
        panic!("{read:?}")
    };
    assert!(value["lines"].as_array().is_some_and(|l| !l.is_empty()));
    assert!(!value.to_string().contains("bot_exchange.changed"));
}
