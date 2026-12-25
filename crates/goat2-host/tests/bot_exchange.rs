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

/// The host does not know what caused this run. It may work and answer, and it hands nothing to another bot until a
/// person writes.
#[tokio::test]
async fn a_run_of_unknown_origin_hands_nothing_on() {
    let w = World::new().await;
    let (_, b, c) = w.bots();
    w.wake(&b, "something finished").await;
    let cb = w.caller(&b).await;
    assert_eq!(
        outcome(&w.send(&cb, &c, "please check it").await),
        "unknown_origin"
    );
    assert!(w.inputs(&c, "please check it").is_empty());
    w.finish(&b, "It finished.").await;
    eventually("its answer in the chat", || {
        w.person_reads(&b) == ["It finished."]
    })
    .await;
    w.person(&b, "ask Critic").await;
    w.read(&b, "ask Critic").await;
    let cb = w.caller(&b).await;
    ok(&w.send(&cb, &c, "please check it again").await);
    w.host.shutdown().await;
}

/// A worker carries on what its bot was asked. Its bot's request is where its own messages count from.
#[tokio::test]
async fn a_worker_goes_on_with_the_count_of_the_run_that_started_it() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "hop one").await);
    w.read(&b, "hop one").await;
    let worker = worker_of(&w, &w.caller(&b).await, "ask around").await;
    let cw = w.caller(&worker).await;
    ok(&w.send(&cw, &c, "hop two").await);
    w.read(&c, "hop two").await;
    let cc = w.caller(&c).await;
    ok(&w.send(&cc, &worker, "hop three").await);
    w.read(&worker, "hop three").await;
    ok(&w.send(&cw, &c, "hop four").await);
    w.read(&c, "hop four").await;
    assert_eq!(
        outcome(&w.send(&cc, &worker, "hop five").await),
        "hop_limit"
    );
    w.host.shutdown().await;
}

/// Runs live in memory and the count does not: a wake after a restart cannot start again at the first hop.
#[tokio::test]
async fn a_restart_does_not_reset_the_count() {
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
    // Both runs end first. A run the restart cuts off would hold the queue for the person instead.
    w.finish(&b, "Done here.").await;
    w.finish(&a, "Done too.").await;
    let w = w.restart().await;
    w.wake(&a, "go on").await;
    w.read(&a, "go on").await;
    let ca = w.caller(&a).await;
    let sent = outcome(&w.send(&ca, &b, "hop five").await);
    assert!(
        ["hop_limit", "unknown_origin"].contains(&sent.as_str()),
        "{sent}"
    );
    w.host.shutdown().await;
}

/// The bot of `caller` waits for a file. When it appears, the host wakes the bot.
async fn wait_for_file(w: &World, caller: &Caller, path: &std::path::Path) {
    let waiting = (w.host.mcp())
        .bot_wait_until(
            caller,
            goat2_host::api::BotWaitUntilArgs {
                condition: goat2_host::api::WaitCondition::FileExists {
                    path: path.display().to_string(),
                },
                ttl_seconds: None,
                label: Some("the price list".into()),
                client_request_id: None,
            },
        )
        .await;
    ok(&waiting);
}

/// A person asked for work that has to wait. When the wait ends, the bot may still ask another bot.
#[tokio::test]
async fn a_wait_a_person_asked_for_may_hand_work_on() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let list = w.folder().join("prices.txt");
    w.person(&a, "tell Scout when the list is there").await;
    wait_for_file(&w, &w.caller(&a).await, &list).await;
    w.finish(&a, "I will tell Scout.").await;
    std::fs::write(&list, "42").unwrap();
    w.read(&a, "(file_exists) ended").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "the list is there").await);
    w.host.shutdown().await;
}

/// A wait keeps the count of the run that started it, so waiting is no way back to the first hop.
#[tokio::test]
async fn a_wait_goes_on_with_the_count_of_its_run() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    let list = w.folder().join("prices.txt");
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "hop one").await);
    w.read(&b, "hop one").await;
    wait_for_file(&w, &w.caller(&b).await, &list).await;
    w.finish(&b, "I will look when it is there.").await;
    std::fs::write(&list, "42").unwrap();
    w.read(&b, "(file_exists) ended").await;
    let cb = w.caller(&b).await;
    ok(&w.send(&cb, &c, "hop two").await);
    w.read(&c, "hop two").await;
    let cc = w.caller(&c).await;
    ok(&w.send(&cc, &b, "hop three").await);
    w.read(&b, "hop three").await;
    ok(&w.send(&cb, &c, "hop four").await);
    w.read(&c, "hop four").await;
    assert_eq!(outcome(&w.send(&cc, &b, "hop five").await), "hop_limit");
    w.host.shutdown().await;
}

/// Everything one message of a person leads to shares one exchange, so a bot that keeps setting up waits gets no fresh
/// budget.
#[tokio::test]
async fn waits_of_one_request_share_one_exchange() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    let (first, second) = (w.folder().join("first"), w.folder().join("second"));
    w.person(&a, "watch both lists").await;
    wait_for_file(&w, &w.caller(&a).await, &first).await;
    w.finish(&a, "I am watching.").await;
    std::fs::write(&first, "1").unwrap();
    w.read(&a, "(file_exists) ended").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "the first is there").await);
    wait_for_file(&w, &ca, &second).await;
    w.finish(&a, "One is there.").await;
    std::fs::write(&second, "2").unwrap();
    eventually("the second wake", || {
        w.inputs(&a, "(file_exists) ended").len() == 2
    })
    .await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &c, "the second is there").await);
    let flows = w.flows();
    assert_eq!(flows.len(), 1, "{flows:?}");
    assert_eq!(flows[0].hops.len(), 2, "{flows:?}");
    w.host.shutdown().await;
}
