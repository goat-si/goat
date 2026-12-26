//! A result from another machine, next to other work of the bot that waits for it or gives it.

use goat2_contracts::{BotExchangeActionKnown, BotExchangeLegState, BotRole};

use super::bot_exchange::*;
use super::*;

fn second_bot(peer: &PeerNodeHarness) -> ThreadId {
    let main = (peer.host.bots_snapshot().into_iter())
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let model = main.default_model_selection.clone();
    let (name, about) = ("Scout".into(), "help".into());
    goat2_host::bot::registry::create_bot(
        &peer.host,
        name,
        about,
        main.face,
        model,
        BotRole::Member,
    )
    .unwrap()
    .session_thread_id
}

/// The result comes while the bot works for another one, whose exchange is stopped.
#[tokio::test]
async fn stop_leaves_a_result_of_another_machine_alone() {
    let p = pair().await;
    let scout = second_bot(&p.a);
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    assert!(p.a.fake.finish_turn(&p.bot_a, "I asked."));
    reads(&p.b, &p.bot_b, "look up the price").await;
    person(&p.a, &scout, "is it in stock").await;
    let cs = reads(&p.a, &scout, "is it in stock").await;
    let args = serde_json::json!({"threadId": p.bot_a, "text": "look up the stock", "clientRequestId": "s"});
    let sent = (p.a.host.mcp()).thread_send(&cs, serde_json::from_value(args).unwrap());
    unwrap_ok(sent.await);
    reads(&p.a, &p.bot_a, "look up the stock").await;
    assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
    until("the result", || {
        inputs_with(&p.a, &p.bot_a, "It costs 42.") == 1
    })
    .await;
    until("a card", || card(&p.a, &scout).is_some()).await;
    act(&p.a, &scout, BotExchangeActionKnown::Stop, None).await;
    reads(&p.a, &p.bot_a, "It costs 42.").await;
    let active = || p.a.host.runtime_of(&p.bot_a).and_then(|rt| rt.active_run);
    let run = active();
    tokio::time::sleep(Duration::from_secs(1)).await; // discipline-allow: test-fixed-sleep the assertion is that the run goes on in this window
    assert!(run.is_some() && active() == run, "Stop took the result");
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// The other bot first ends work of its own person and then answers at once. The wait names only the thread.
#[tokio::test]
async fn a_remote_wait_by_thread_does_not_take_another_reply_for_the_result() {
    let p = pair().await;
    person(&p.b, &p.bot_b, "sort my mail").await;
    reads(&p.b, &p.bot_b, "sort my mail").await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    let args = serde_json::json!({"threadId": p.bot_b, "host": "peer-b", "text": "look up the price", "clientRequestId": "q", "mode": "followup"});
    let sent = (p.a.host.mcp()).thread_send(&ca, serde_json::from_value(args).unwrap());
    unwrap_ok(sent.await);
    let args = serde_json::json!({"threadId": p.bot_b, "host": "peer-b", "returnReply": true});
    let mcp = p.a.host.mcp();
    let (waited, ()) = tokio::join!(
        mcp.thread_wait(&ca, serde_json::from_value(args).unwrap()),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await; // discipline-allow: test-fixed-sleep gives the wait time to begin; nothing is read back after it
            assert!(p.b.fake.finish_turn(&p.bot_b, "Your mail is sorted."));
            reads(&p.b, &p.bot_b, "look up the price").await;
            assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
        }
    );
    let told = format!("{waited:?}").contains("It costs 42.");
    assert!(p.a.fake.finish_turn(&p.bot_a, "Done."));
    if !told {
        until("the result", || {
            inputs_with(&p.a, &p.bot_a, "It costs 42.") == 1
        })
        .await;
    }
    // The other machine names its bot, so the quote never has a machine for an author.
    let shown = leg_when(&p.a, &p.bot_a, BotExchangeLegState::Answered).await;
    let bots = p.b.host.bots_snapshot();
    let bot = (bots.iter())
        .find(|b| b.session_thread_id == p.bot_b)
        .unwrap();
    let quote = shown.latest_leg.unwrap().result.unwrap();
    assert_eq!(quote.author_label.as_deref(), Some(bot.name.as_str()));
    assert_eq!(quote.source_machine_id.as_deref(), Some("peer-b"));
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}
