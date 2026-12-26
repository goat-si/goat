//! Every way a request can end tells the asker once, and Stop leaves nothing behind.

use goat2_contracts::{BotMessagePurposeKnown as Purpose, ClientFrame, ThreadId};
use goat2_host::api::WsHost;
use goat2_host::bot::board_collab::{FLOWS_FILE, Ledger, Return};
use goat2_host::engine::{EngineEvent, TurnOutcome};
use serde_json::json;

use super::common::{asked, results, within};
use super::world::{World, eventually, ok};

/// GOAT ends after Stop was stored and before the queued request was taken back.
async fn queue_after_restart() -> bool {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&b, "sort my mail").await;
    w.caller(&b).await;
    w.person(&a, "what does it cost").await;
    ok(&w.queue(&w.caller(&a).await, &b, "look up the price").await);
    w.finish(&a, "I asked Scout.").await;
    let World {
        host,
        fake,
        prs,
        dir,
        generation,
    } = w;
    host.shutdown().await;
    drop(host);
    let path = dir.path().join(FLOWS_FILE);
    let mut ledger = Ledger::load(&path).unwrap();
    for flow in &mut ledger.flows {
        flow.stopped_at_ms = Some(flow.updated_at_ms);
        for hop in &mut flow.hops {
            hop.ret = Return::Dropped;
        }
    }
    ledger.save(&path).unwrap();
    let w = World::open(dir, fake, prs, generation + 1).await;
    w.settle().await;
    w.person(&b, "are you there").await;
    within(8, || {
        w.fake
            .turn_texts(&b)
            .iter()
            .any(|t| t.contains("are you there"))
    })
    .await
}

/// B tells C something in passing and answers while C still reads it.
#[tokio::test]
async fn a_note_to_a_third_bot_does_not_hold_the_result() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &b).await;
    ok(&w
        .send_for(
            &w.caller(&b).await,
            &c,
            Purpose::Status,
            "prices are being checked",
        )
        .await);
    w.read(&c, "prices are being checked").await;
    w.finish(&b, "It costs 42.").await;
    w.settle().await;
    w.finish(&c, "Good to know.").await;
    let came = within(6, || !results(&w, &a).is_empty()).await;

    assert!(came, "the asker never got the result");
}

/// B reaches its usage limit, the run is retried, and then it answers.
#[tokio::test]
async fn the_answer_after_a_usage_limit_is_the_result() {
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
            outcome: TurnOutcome::Failed {
                reason: "limit".into(),
            },
        },
    );
    eventually("limited", || w.active_run(&b).is_none()).await;
    w.settle().await;

    let retry: ClientFrame = serde_json::from_value(
        json!({"type":"retry_thread","reqId":"r","clientRequestId":"r","threadId":b}),
    )
    .unwrap();
    w.host.command(retry).await.unwrap();
    w.caller(&b).await;
    w.finish(&b, "It costs 42.").await;
    let came = within(6, || {
        results(&w, &a).iter().any(|t| t.contains("It costs 42."))
    })
    .await;

    assert!(came, "the answer after the retry never came");
}

#[tokio::test]
async fn a_queue_goes_on_after_a_restart_inside_stop() {
    assert!(
        queue_after_restart().await,
        "the person's message never runs"
    );
}

/// Stop was stored, GOAT ended, and the withdrawn request is still first in the queue of an idle bot.
#[tokio::test]
async fn every_message_after_a_restart_inside_stop_is_read() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&b, "sort my mail").await;
    w.caller(&b).await;
    w.person(&a, "what does it cost").await;
    ok(&w.queue(&w.caller(&a).await, &b, "look up the price").await);
    w.finish(&a, "I asked Scout.").await;
    let World {
        host,
        fake,
        prs,
        dir,
        generation,
    } = w;
    host.shutdown().await;
    drop(host);
    let path = dir.path().join(FLOWS_FILE);
    let mut ledger = Ledger::load(&path).unwrap();
    for flow in &mut ledger.flows {
        flow.stopped_at_ms = Some(flow.updated_at_ms);
        for hop in &mut flow.hops {
            hop.ret = Return::Dropped;
        }
    }
    ledger.save(&path).unwrap();
    let w = World::open(dir, fake, prs, generation + 1).await;
    w.settle().await;

    for n in 1..=3 {
        let text = format!("question {n}");
        w.person(&b, &text).await;
        let ran = within(5, || {
            w.fake.turn_texts(&b).iter().any(|t| t.contains(&text))
        })
        .await;

        assert!(ran, "{text} never runs");
        w.finish(&b, "Here.").await;
    }
}

/// GOAT ended inside Stop. What another bot or the host sends to the same conversation afterwards.
async fn after_stop_and_restart(ordinary: bool) -> (bool, bool) {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let target = if ordinary {
        w.ordinary_thread("notes").await
    } else {
        b.clone()
    };
    w.person(&target, "sort my mail").await;
    w.caller(&target).await;
    w.person(&a, "what does it cost").await;
    ok(&w
        .queue(&w.caller(&a).await, &target, "look up the price")
        .await);
    w.finish(&a, "I asked.").await;
    let World {
        host,
        fake,
        prs,
        dir,
        generation,
    } = w;
    host.shutdown().await;
    drop(host);
    let path = dir.path().join(FLOWS_FILE);
    let mut ledger = Ledger::load(&path).unwrap();
    for flow in &mut ledger.flows {
        flow.stopped_at_ms = Some(flow.updated_at_ms);
        for hop in &mut flow.hops {
            hop.ret = Return::Dropped;
        }
    }
    ledger.save(&path).unwrap();
    let w = World::open(dir, fake, prs, generation + 1).await;
    w.settle().await;
    w.person(&target, "first question").await;
    let person = within(4, || {
        w.fake
            .turn_texts(&target)
            .iter()
            .any(|t| t.contains("first question"))
    })
    .await;
    if person {
        w.finish(&target, "Here.").await;
    }
    w.wake(&target, "the build is done").await;
    let wake = within(4, || {
        w.fake
            .turn_texts(&target)
            .iter()
            .any(|t| t.contains("the build is done"))
    })
    .await;

    (person, wake)
}

#[tokio::test]
async fn a_bot_goes_on_after_a_restart_inside_stop() {
    assert_eq!(after_stop_and_restart(false).await, (true, true));
}

#[tokio::test]
async fn an_ordinary_thread_goes_on_after_a_restart_inside_stop() {
    assert_eq!(after_stop_and_restart(true).await, (true, true));
}

/// Control for the two-machine case: the waiting run is cut off by a restart after it read the result.
#[tokio::test]
async fn a_result_read_by_a_run_that_was_cut_off_comes_again() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    let (sent, ()) = tokio::join!(w.send_with(&ca, &b, "look up the price", true), async {
        w.read(&b, "look up the price").await;
        w.finish(&b, "It costs 42.").await;
    });
    ok(&sent);
    let w = w.restart().await;
    let came = within(6, || !results(&w, &a).is_empty()).await;

    assert!(came);
}

/// The conversation a request waits in is deleted.
#[tokio::test]
async fn a_deleted_conversation_ends_the_request() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let _ = b;
    let thread = w.ordinary_thread("notes").await;
    w.person(&thread, "take more notes").await;
    w.caller(&thread).await;
    w.person(&a, "what does it cost").await;
    ok(&w
        .queue(&w.caller(&a).await, &thread, "look up the price")
        .await);
    w.finish(&a, "I asked.").await;
    w.host.delete_thread(&thread).await.unwrap();
    let came = within(6, || !results(&w, &a).is_empty()).await;

    let w = w.restart().await;
    let after = within(4, || !results(&w, &a).is_empty()).await;

    assert!(came || after, "the asker is never told");
}

/// The waiting run is told that there is no answer, and is woken with the same.
#[tokio::test]
async fn a_missing_answer_is_told_once() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    let (_, ()) = tokio::join!(w.send_with(&ca, &b, "look up the price", true), async {
        w.read(&b, "look up the price").await;
        let turn = w.fake.active_turn(&b).unwrap();
        w.fake.emit(
            &b,
            EngineEvent::TurnFinished {
                turn_id: turn,
                outcome: TurnOutcome::Failed {
                    reason: "broken".into(),
                },
            },
        );
    });
    w.settle().await;

    assert!(results(&w, &a).is_empty());
}

/// B's run carries the person's own message and A's request. B starts a worker for the person. Then A's exchange is stopped.
#[tokio::test]
async fn stop_leaves_the_worker_of_a_run_with_the_persons_message_alone() {
    use goat2_host::api::{McpHost, SurfaceResult};
    use goat2_host_mcp_dispatch::HostMcp as _;
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    w.person(&b, "sort my mail").await;
    w.caller(&b).await;
    ok(&w.send(&w.caller(&a).await, &b, "look up the price").await);
    w.read(&b, "look up the price").await;
    let started = w
        .host
        .mcp()
        .thread_start(
            &w.caller(&b).await,
            goat2_host::api::thread_start_input("sort the mail of the person"),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    w.caller(&worker).await;
    let run = w.active_run(&worker);
    let card = goat2_host::bot::board_collab::list(&w.host, &a)
        .exchanges
        .remove(0);
    let stop: ClientFrame = serde_json::from_value(json!({"type":"bot_exchange_action","reqId":"s","clientRequestId":"s","threadId":a,"exchangeId":card.exchange_id,"action":"stop"})).unwrap();
    w.host.command(stop).await.unwrap();
    w.settle().await;

    assert_eq!(w.active_run(&worker), run, "Stop ended the person's work");
}
