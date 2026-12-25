//! Bot-to-bot conversations started by a person (docs/design/devlog/2026-12-25-bot-to-bot-ux.md): bots cannot message
//! each other without end by any route, an answer stays visible in the chat, and a result comes back exactly once.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[path = "bot_exchange/world.rs"]
mod world;

use goat2_contracts::ThreadId;
use goat2_host::api::{Caller, McpHost, SurfaceResult};
use goat2_host_mcp_dispatch::HostMcp as _;
use world::{World, eventually, ok, outcome};

/// The bot `parent` runs starts a worker.
async fn worker_of(w: &World, parent: &Caller, task: &str) -> ThreadId {
    let started = (w.host.mcp())
        .thread_start(parent, goat2_host::api::thread_start_input(task))
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

/// Two bots answer each other with plain `thread.send`: four hand-offs pass and the fifth is refused.
#[tokio::test]
async fn the_fifth_plain_send_between_two_bots_is_refused() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "hop one").await);
    w.read(&b, "hop one").await;
    let cb = w.caller(&b).await;
    ok(&w.send(&cb, &a, "hop two").await);
    w.read(&a, "hop two").await;
    ok(&w.send(&ca, &b, "hop three").await);
    w.read(&b, "hop three").await;
    ok(&w.send(&cb, &a, "hop four").await);
    w.read(&a, "hop four").await;
    assert_eq!(outcome(&w.send(&ca, &b, "hop five").await), "hop_limit");
    assert!(w.inputs(&b, "hop five").is_empty(), "the fifth was sent");
    w.host.shutdown().await;
}

/// Counting a conversation must not hide it: both bots' answers stay in their chats.
#[tokio::test]
async fn answers_of_a_conversation_stay_visible() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "what does the plan cost").await);
    w.read(&b, "what does the plan cost").await;
    w.finish(&b, "It costs 42 dollars.").await;
    eventually("the answer in Scout's chat", || {
        w.person_reads(&b) == ["It costs 42 dollars."]
    })
    .await;
    w.finish(&a, "Scout is checking the price.").await;
    eventually("the answer in the main chat", || {
        (w.person_reads(&a).iter()).any(|x| x == "Scout is checking the price.")
    })
    .await;
    w.host.shutdown().await;
}

/// The asker ended its run before the answer: the answer wakes it once, also after a restart.
#[tokio::test]
async fn a_result_comes_back_exactly_once() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "what does the plan cost").await);
    w.read(&b, "what does the plan cost").await;
    w.finish(&a, "Scout is checking the price.").await;
    w.finish(&b, "It costs 42 dollars.").await;
    eventually("the result in the main bot's thread", || {
        !w.inputs(&a, "It costs 42 dollars.").is_empty()
    })
    .await;
    w.read(&a, "It costs 42 dollars.").await;
    w.finish(&a, "The plan costs 42 dollars.").await;
    let w = w.restart().await;
    w.person(&a, "thanks").await;
    w.read(&a, "thanks").await;
    assert_eq!(w.inputs(&a, "It costs 42 dollars.").len(), 1);
    w.host.shutdown().await;
}

/// The bot sent its answer back itself and then ended with a remark. The asker gets the answer, once, and no remark.
#[tokio::test]
async fn an_answer_sent_back_is_the_result_and_is_not_repeated() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "what does the plan cost").await);
    // A second question whose result does come back by itself: once it is here, a repeat of the first would be too.
    ok(&w.send(&ca, &c, "is the plan still sold").await);
    w.read(&b, "what does the plan cost").await;
    w.read(&c, "is the plan still sold").await;
    w.finish(&a, "Both are checking.").await;
    let cb = w.caller(&b).await;
    ok(&w.send(&cb, &a, "It costs 42 dollars.").await);
    w.finish(&b, "I sent the price.").await;
    w.finish(&c, "It is still sold.").await;
    eventually("the other result", || {
        !w.inputs(&a, "It is still sold.").is_empty()
    })
    .await;
    assert_eq!(w.inputs(&a, "It costs 42 dollars.").len(), 1);
    assert!(w.inputs(&a, "I sent the price.").is_empty());
    w.host.shutdown().await;
}

/// A run that waited for the answer has it. It does not wake the asker again.
#[tokio::test]
async fn a_result_read_by_a_waiting_run_does_not_wake_it_again() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    let (sent, ()) = tokio::join!(
        w.send_with(&ca, &b, "what does the plan cost", true),
        async {
            w.read(&b, "what does the plan cost").await;
            w.finish(&b, "It costs 42 dollars.").await;
        }
    );
    ok(&sent);
    ok(&w.send(&ca, &c, "is the plan still sold").await);
    w.read(&c, "is the plan still sold").await;
    w.finish(&c, "It is still sold.").await;
    eventually("the other result", || {
        !w.inputs(&a, "It is still sold.").is_empty()
    })
    .await;
    assert!(w.inputs(&a, "It costs 42 dollars.").is_empty());
    w.host.shutdown().await;
}

/// The bot gave the work to its worker and said so. Only the answer after the worker's report is the result.
#[tokio::test]
async fn interim_text_is_not_the_result_while_a_worker_is_at_work() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "what does the plan cost").await);
    w.read(&b, "what does the plan cost").await;
    w.finish(&a, "Scout is checking.").await;
    let worker = worker_of(&w, &w.caller(&b).await, "read the price list").await;
    w.finish(&b, "Started, I will report back.").await;
    w.finish(&worker, "The list says 42.").await;
    w.read(&b, "The list says 42.").await;
    w.finish(&b, "It costs 42 dollars.").await;
    eventually("the result", || {
        !w.inputs(&a, "It costs 42 dollars.").is_empty()
    })
    .await;
    assert!(w.inputs(&a, "I will report back").is_empty());
    w.host.shutdown().await;
}

/// `waitForReply` hands the answer to the same run. That run may not ask without end either.
#[tokio::test]
async fn answers_taken_inside_a_run_raise_its_hop() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    for n in 1..=4 {
        let (question, answer) = (format!("question {n}"), format!("answer {n}"));
        let (sent, ()) = tokio::join!(w.send_with(&ca, &b, &question, true), async {
            w.read(&b, &question).await;
            w.finish(&b, &answer).await;
        });
        let SurfaceResult::Ok { value, .. } = sent else {
            panic!("question {n}: {sent:?}")
        };
        assert!(value["reply"].to_string().contains(&answer), "{value}");
    }
    assert_eq!(outcome(&w.send(&ca, &b, "question 5").await), "hop_limit");
    w.host.shutdown().await;
}

/// The workers of two bots message each other. Neither thread is a bot's chat, and it still counts.
#[tokio::test]
async fn workers_of_two_bots_are_counted() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    w.person(&b, "watch the prices").await;
    let wa = worker_of(&w, &w.caller(&a).await, "collect prices").await;
    let wb = worker_of(&w, &w.caller(&b).await, "check prices").await;
    let (ca, cb) = (w.caller(&wa).await, w.caller(&wb).await);
    ok(&w.send(&ca, &wb, "hop one").await);
    w.read(&wb, "hop one").await;
    ok(&w.send(&cb, &wa, "hop two").await);
    w.read(&wa, "hop two").await;
    ok(&w.send(&ca, &wb, "hop three").await);
    w.read(&wb, "hop three").await;
    ok(&w.send(&cb, &wa, "hop four").await);
    w.read(&wa, "hop four").await;
    assert_eq!(outcome(&w.send(&ca, &wb, "hop five").await), "hop_limit");
    w.host.shutdown().await;
}
