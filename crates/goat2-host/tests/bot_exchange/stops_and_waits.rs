//! What a wait takes, what Stop leaves alone, and how a request ends in a conversation that goes silent.

use goat2_contracts::{ClientFrame, LogEvent, ThreadId};
use goat2_host::api::{McpHost, SurfaceResult, WsHost};
use goat2_host::bot::board_collab;
use goat2_host::engine::EngineEvent;
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::json;

use super::common::{asked, results, within};
use super::world::{World, eventually, ok, outcome};

async fn stop(w: &World, thread: &ThreadId) {
    let card = board_collab::list(&w.host, thread).exchanges.remove(0);
    let stop: ClientFrame = serde_json::from_value(json!({"type":"bot_exchange_action","reqId":thread,"clientRequestId":thread,"threadId":thread,"exchangeId":card.exchange_id,"action":"stop"})).unwrap();
    w.host.command(stop).await.unwrap();
}

/// The bot waits for its request by input id and does not ask for the text (returnReply is off by default).
#[tokio::test]
async fn a_wait_without_the_text_does_not_lose_the_result() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let input = w.inputs(&b, "look up the price").remove(0);
    let wait = serde_json::from_value(json!({"threadId": b, "inputId": input})).unwrap();
    let mcp = w.host.mcp();
    let (waited, ()) = tokio::join!(mcp.thread_wait(&ca, wait), async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await; // discipline-allow: test-fixed-sleep gives the wait time to begin; nothing is read back after it
        w.finish(&b, "It costs 42.").await;
    });
    let told = format!("{waited:?}").contains("It costs 42.");
    w.finish(&a, "Done.").await;
    let woken = within(5, || {
        results(&w, &a).iter().any(|t| t.contains("It costs 42."))
    })
    .await;
    assert!(told || woken, "nobody gave the asker the result");
}

/// The same wait by thread, with the text and without the input id.
#[tokio::test]
async fn a_wait_by_thread_brings_the_result_once() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let wait = serde_json::from_value(json!({"threadId": b, "returnReply": true})).unwrap();
    let mcp = w.host.mcp();
    let (waited, ()) = tokio::join!(mcp.thread_wait(&ca, wait), async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await; // discipline-allow: test-fixed-sleep gives the wait time to begin; nothing is read back after it
        w.finish(&b, "It costs 42.").await;
    });
    let told = format!("{waited:?}").contains("It costs 42.");
    let woken = within(4, || !results(&w, &a).is_empty()).await;
    assert!(told != woken, "told {told}, woken {woken}");
}

/// B works in one run for two exchanges. The person stops the first one.
#[tokio::test]
async fn stop_leaves_the_request_of_another_exchange_alone() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &b).await;
    w.person(&c, "is it in stock").await;
    ok(&w.send(&w.caller(&c).await, &b, "look up the stock").await);
    w.finish(&c, "I asked Scout.").await;
    w.read(&b, "look up the stock").await;
    let run = w.active_run(&b);
    assert_eq!(board_collab::list(&w.host, &c).exchanges.len(), 1);
    stop(&w, &a).await;
    w.settle().await;
    assert_eq!(
        w.active_run(&b),
        run,
        "Stop ended the work of the other exchange"
    );
}

/// B reached its usage limit and is then archived.
#[tokio::test]
async fn a_limited_bot_that_is_archived_ends_the_request() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let turn = w.fake.active_turn(&b).unwrap();
    w.fake.emit(
        &b,
        EngineEvent::UsageLimited {
            turn_id: Some(turn.clone()),
            message: "limit".into(),
            reset_at: None,
        },
    );
    w.fake.emit(
        &b,
        EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: goat2_host::engine::TurnOutcome::Failed {
                reason: "limit".into(),
            },
        },
    );
    eventually("limited", || w.active_run(&b).is_none()).await;
    let bot = (w.host.bots_snapshot().into_iter())
        .find(|x| x.session_thread_id == b)
        .unwrap();
    let archive: ClientFrame = serde_json::from_value(
        json!({"type":"archive_bot","reqId":"x","clientRequestId":"x","botId":bot.bot_id}),
    )
    .unwrap();
    w.host.command(archive).await.unwrap();
    assert!(w.host.store().card(&b).unwrap().archived_at.is_some());
    let came = within(10, || !results(&w, &a).is_empty()).await;
    assert!(came, "the asker is never told");
}

/// B holds private connector output and sends its answer back itself. The card shows no line of it.
async fn private_line(sends: bool) -> String {
    use goat2_contracts::BotMessagePurposeKnown as Purpose;
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let marks = goat2_host_ports::google_disconnect::PurgeHost::connectors(&w.host).unwrap();
    marks.mark_private_output([b.as_str()]);
    assert!(w.host.holds_private_output(&b));
    if sends {
        ok(&w
            .send_for(
                &w.caller(&b).await,
                &a,
                Purpose::Answer,
                "The salary is 4200.",
            )
            .await);
        w.finish(&b, "Sent.").await;
    } else {
        w.finish(&b, "The salary is 4200.").await;
    }
    eventually("answered", || {
        w.leg_states(&a) == [goat2_contracts::BotExchangeLegState::Answered]
    })
    .await;
    w.settle().await;
    let lines = w.host.store().read_after(&a, 0).unwrap();
    let cards: Vec<_> = lines
        .iter()
        .filter(|l| matches!(l.event, LogEvent::BotExchangeChanged(_)))
        .collect();
    serde_json::to_string(&cards).unwrap()
}

#[tokio::test]
async fn a_private_answer_is_not_on_the_card() {
    let card = private_line(false).await;
    assert!(!card.contains("salary"), "{card}");
}

#[tokio::test]
async fn a_private_answer_sent_back_is_not_on_the_card() {
    let card = private_line(true).await;
    assert!(!card.contains("salary"), "{card}");
}

/// The person stopped the exchange. The watch the same message set up brings a comment after the host forgot it.
#[tokio::test]
async fn a_stopped_exchange_does_not_open_again() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "look after the pull request").await;
    w.tool(
        &w.caller(&a).await,
        "pull_request.watch",
        json!({"url": super::prs::URL}),
    )
    .await;
    ok(&w.send(&w.caller(&a).await, &b, "look too").await);
    w.read(&b, "look too").await;
    stop(&w, &a).await;
    w.finish(&a, "Stopped.").await;
    w.settle().await;
    let World {
        host,
        fake,
        prs,
        dir,
        generation,
    } = w;
    host.shutdown().await;
    drop(host);
    let path = dir.path().join(board_collab::FLOWS_FILE);
    let mut ledger = board_collab::Ledger::load(&path).unwrap();
    for flow in &mut ledger.flows {
        flow.updated_at_ms -= 30 * 60 * 60 * 1000;
        flow.over_at_ms = Some(flow.updated_at_ms + 24 * 60 * 60 * 1000);
    }
    ledger.save(&path).unwrap();
    let w = World::open(dir, fake, prs, generation + 1).await;
    w.prs.comment("Rename the flag.");
    let start = std::time::Instant::now();
    while w.inputs(&a, "Rename the flag.").is_empty() {
        assert!(start.elapsed().as_secs() < 20);
        w.host.sweep_pr_watch().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
    w.read(&a, "Rename the flag.").await;
    let sent = outcome(&w.send(&w.caller(&a).await, &b, "rename it").await);
    assert_ne!(sent, "sent");
}

/// A bot is archived while a request waits in its queue.
#[tokio::test]
async fn an_archived_bot_ends_a_queued_request() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&b, "stay busy").await;
    w.caller(&b).await;
    w.person(&a, "what does it cost").await;
    ok(&w.queue(&w.caller(&a).await, &b, "look up the price").await);
    w.finish(&a, "I asked.").await;
    let bot = (w.host.bots_snapshot().into_iter())
        .find(|x| x.session_thread_id == b)
        .unwrap();
    let archive: ClientFrame = serde_json::from_value(
        json!({"type":"archive_bot","reqId":"x","clientRequestId":"x","botId":bot.bot_id}),
    )
    .unwrap();
    w.host.command(archive).await.unwrap();
    assert!(w.host.store().card(&b).unwrap().archived_at.is_some());
    assert!(within(10, || !results(&w, &a).is_empty()).await);
}

/// B works for A. C only told it something in passing. Stop ends B's run.
#[tokio::test]
async fn a_note_does_not_keep_stopped_work_alive() {
    use goat2_contracts::BotMessagePurposeKnown as Purpose;
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &b).await;
    w.person(&c, "tell Scout the shop is open").await;
    ok(&w
        .send_for(&w.caller(&c).await, &b, Purpose::Status, "the shop is open")
        .await);
    w.finish(&c, "Told.").await;
    w.read(&b, "the shop is open").await;
    stop(&w, &a).await;
    assert!(
        within(5, || w.active_run(&b).is_none()).await,
        "the stopped work goes on, card {:?}",
        w.leg_states(&a)
    );
}

/// B already answered C, and still works for A. Stop ends B's run.
#[tokio::test]
async fn an_answered_request_does_not_keep_stopped_work_alive() {
    use goat2_contracts::BotMessagePurposeKnown as Purpose;
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &b).await;
    w.person(&c, "is it in stock").await;
    ok(&w.send(&w.caller(&c).await, &b, "look up the stock").await);
    w.finish(&c, "I asked Scout.").await;
    w.read(&b, "look up the stock").await;
    ok(&w
        .send_for(&w.caller(&b).await, &c, Purpose::Answer, "It is in stock.")
        .await);
    w.read(&c, "It is in stock.").await;
    w.settle().await;
    let answered = goat2_contracts::BotExchangeLegState::Answered;
    assert_eq!(
        w.leg_states(&c),
        [answered],
        "the answer belongs to the bot that asked"
    );
    stop(&w, &a).await;
    assert!(
        within(5, || w.active_run(&b).is_none()).await,
        "the stopped work goes on, card {:?}",
        w.leg_states(&a)
    );
}

/// The wait by thread moves to the background when the person writes.
#[tokio::test]
async fn a_wait_by_thread_in_the_background_brings_the_result_once() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let wait = serde_json::from_value(json!({"threadId": b, "returnReply": true})).unwrap();
    let mcp = w.host.mcp();
    let (waited, ()) = tokio::join!(mcp.thread_wait(&ca, wait), async {
        eventually("the wait moves", || {
            w.host
                .promote_inflight_waits(&a, &ca.run_id, goat2_contracts::InputId::new("in_x"))
                > 0
        })
        .await;
    });
    ok(&waited);
    w.finish(&a, "Hello.").await;
    w.finish(&b, "It costs 42.").await;
    w.settle().await;
    w.settle().await;
    let keys: Vec<_> = w
        .host
        .store()
        .read_after(&a, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) if i.text.contains("It costs 42.") => {
                Some(i.client_request_id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(keys.len(), 1, "{keys:?}");
}

/// B starts a worker while it works for A and C. The person stops A's exchange.
#[tokio::test]
async fn stop_leaves_the_worker_of_a_shared_run() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &b).await;
    w.person(&c, "is it in stock").await;
    ok(&w.send(&w.caller(&c).await, &b, "look up the stock").await);
    w.finish(&c, "I asked Scout.").await;
    w.read(&b, "look up the stock").await;
    let started = w
        .host
        .mcp()
        .thread_start(
            &w.caller(&b).await,
            goat2_host::api::thread_start_input("count the stock"),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    w.caller(&worker).await;
    let run = w.active_run(&worker);
    stop(&w, &a).await;
    w.settle().await;
    assert_eq!(
        w.active_run(&worker),
        run,
        "Stop ended the worker the other exchange needs"
    );
    // Nobody needs it any more once the other exchange is stopped too.
    stop(&w, &c).await;
    eventually("the worker ends", || w.active_run(&worker).is_none()).await;
}
