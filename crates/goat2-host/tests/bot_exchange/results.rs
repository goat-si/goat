//! When a request is answered. An interim word is not the result, and neither is a question back.

use goat2_contracts::{
    BotExchangeLegState, BotMessagePurposeKnown as Purpose, ClientFrame, LogEvent, ThreadId,
};
use goat2_host::api::WsHost;
use serde_json::json;

use super::wakes::wait_for_file;
use super::world::{World, eventually, ok};

/// The results `thread` was given, one per wake.
fn results(w: &World, thread: &ThreadId) -> usize {
    w.inputs(thread, "[GOAT] ").len()
}

/// `b` works on a request of `a`, whose run has ended.
async fn asked(w: &World, a: &ThreadId, b: &ThreadId) {
    w.person(a, "what does it cost").await;
    ok(&w.send(&w.caller(a).await, b, "look up the price").await);
    w.finish(a, "I asked Scout.").await;
    w.read(b, "look up the price").await;
    w.caller(b).await;
}

#[tokio::test]
async fn a_background_command_keeps_the_request_open_until_its_wake_is_answered() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let command = json!({"command": "sleep 2; echo compared", "clientRequestId": "compare"});
    w.tool(&w.caller(&b).await, "process.run", command).await;
    w.finish(&b, "I am comparing the shops.").await;
    w.read(&b, "compared").await;
    assert_eq!(
        results(&w, &a),
        0,
        "an interim word was handed over as the result"
    );
    w.finish(&b, "It costs 42.").await;
    w.read(&a, "It costs 42.").await;
    assert_eq!(results(&w, &a), 1);
    w.host.shutdown().await;
}

/// The wake of the command waits behind the person's own work.
#[tokio::test]
async fn a_queued_wake_keeps_the_request_open() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let command = json!({"command": "sleep 1; echo compared", "clientRequestId": "compare"});
    w.tool(&w.caller(&b).await, "process.run", command).await;
    w.finish(&b, "I am comparing the shops.").await;
    w.person(&b, "sort my mail").await;
    w.read(&b, "sort my mail").await;
    eventually("the wake in the queue", || {
        !w.inputs(&b, "compared").is_empty()
    })
    .await;
    assert_eq!(results(&w, &a), 0);
    w.finish(&b, "Your mail is sorted.").await;
    w.read(&b, "compared").await;
    assert_eq!(
        results(&w, &a),
        0,
        "the person's answer went to the other bot"
    );
    w.finish(&b, "It costs 42.").await;
    w.read(&a, "It costs 42.").await;
    assert!(w.inputs(&a, "Your mail is sorted.").is_empty());
    w.host.shutdown().await;
}

#[tokio::test]
async fn a_wait_keeps_the_request_open() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let list = w.folder().join("prices.txt");
    wait_for_file(&w, &w.caller(&b).await, &list).await;
    w.finish(&b, "I am waiting for the list.").await;
    std::fs::write(&list, "42").unwrap();
    w.read(&b, "(file_exists) ended").await;
    assert_eq!(results(&w, &a), 0);
    w.finish(&b, "It costs 42.").await;
    w.read(&a, "It costs 42.").await;
    assert_eq!(results(&w, &a), 1);
    w.host.shutdown().await;
}

/// A server that keeps running does not hold back an answer, and stopping a command lets the request settle.
#[tokio::test]
async fn a_stopped_command_no_longer_keeps_the_request_open() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let cb = w.caller(&b).await;
    let command = json!({"command": "sleep 600", "clientRequestId": "serve"});
    let started = w.tool(&cb, "process.run", command).await;
    let id = started["process"]["processId"].clone();
    w.tool(
        &cb,
        "process.stop",
        json!({"processId": id, "clientRequestId": "end"}),
    )
    .await;
    w.finish(&b, "It costs 42.").await;
    w.read(&a, "It costs 42.").await;
    w.host.shutdown().await;
}

#[tokio::test]
async fn an_answer_settles_the_request_at_once_and_comes_once() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let cb = w.caller(&b).await;
    ok(&w.send_for(&cb, &a, Purpose::Answer, "it costs 42").await);
    w.read(&a, "it costs 42").await;
    eventually("an answered request while its run goes on", || {
        w.leg_states(&a) == [BotExchangeLegState::Answered]
    })
    .await;
    w.finish(&b, "I told GOAT the price.").await;
    w.finish(&a, "It costs 42.").await;
    w.settle().await;
    assert_eq!(results(&w, &a), 0, "the result came twice");
    w.host.shutdown().await;
}

#[tokio::test]
async fn a_question_back_is_no_answer() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    let cb = w.caller(&b).await;
    ok(&w
        .send_for(&cb, &a, Purpose::Question, "which currency")
        .await);
    w.read(&a, "which currency").await;
    w.finish(&b, "I asked back.").await;
    w.finish(&a, "In euro.").await;
    w.read(&b, "In euro.").await;
    assert!(
        w.inputs(&a, "I asked back.").is_empty(),
        "the question passed for the result"
    );
    w.finish(&b, "It costs 42 euro.").await;
    w.read(&a, "It costs 42 euro.").await;
    w.host.shutdown().await;
}

#[tokio::test]
async fn a_status_message_brings_nothing_back() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "tell Scout that I am back").await;
    ok(&w
        .send_for(
            &w.caller(&a).await,
            &b,
            Purpose::Status,
            "the person is back",
        )
        .await);
    w.finish(&a, "Told.").await;
    w.read(&b, "the person is back").await;
    w.finish(&b, "Good to know.").await;
    w.settle().await;
    assert_eq!(results(&w, &a), 0);
    assert_eq!(w.leg_states(&a), [BotExchangeLegState::Sent]);
    w.host.shutdown().await;
}

/// The person takes the waiting request back. The bot that asked is told, and does not wait for ever.
#[tokio::test]
async fn a_request_taken_from_the_queue_is_reported_as_not_sent() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&b, "sort my mail").await;
    w.caller(&b).await;
    w.person(&a, "what does it cost").await;
    ok(&w.queue(&w.caller(&a).await, &b, "look up the price").await);
    w.finish(&a, "I asked Scout.").await;
    let input =
        (w.host.store().read_after(&b, 0).unwrap().into_iter()).find_map(|l| match l.event {
            LogEvent::InputAccepted(i) if i.text.contains("look up the price") => Some(i.input_id),
            _ => None,
        });
    let cancel = json!({
        "type": "cancel_queued", "reqId": "c", "clientRequestId": "c", "threadId": b, "inputId": input.unwrap()
    });
    let cancel: ClientFrame = serde_json::from_value(cancel).unwrap();
    w.host.command(cancel).await.unwrap();
    w.read(&a, "did not start on the request").await;
    assert_eq!(w.leg_states(&a), [BotExchangeLegState::NotSent]);
    w.host.shutdown().await;
}
