//! A bot that two others ask at the same time. It works for one of them at a time, so the answer, the count and a stop of
//! one never reach the other.

use goat2_contracts::{BotExchangeLegState as State, ThreadId};
use goat2_host::api::{Caller, McpHost, SurfaceResult};
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::json;

use super::common::{asked, results, within};
use super::stops_and_waits::stop;
use super::world::{World, eventually, ok, outcome};

/// B works for A, and C has asked it too.
async fn two_askers(w: &World) -> (ThreadId, ThreadId, ThreadId) {
    let (a, b, c) = w.bots();
    asked(w, &a, &b).await;
    w.person(&c, "is it in stock").await;
    ok(&w.send(&w.caller(&c).await, &b, "look up the stock").await);
    w.finish(&c, "I asked Scout.").await;
    w.settle().await;
    (a, b, c)
}

/// A command of `caller` that ends once the returned file exists.
async fn command(w: &World, caller: &Caller) -> std::path::PathBuf {
    let gate = w.folder().join("gate");
    let run = format!(
        "while [ ! -e {} ]; do sleep 0.05; done; echo counted",
        gate.display()
    );
    w.tool(
        caller,
        "process.run",
        json!({"command": run, "clientRequestId": "c"}),
    )
    .await;
    gate
}

async fn worker(w: &World, caller: &Caller) -> ThreadId {
    let input = goat2_host::api::thread_start_input("count the stock");
    let started = w.host.mcp().thread_start(caller, input).await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    w.caller(&worker).await;
    worker
}

#[tokio::test]
async fn each_asker_gets_its_own_answer() {
    let w = World::new().await;
    let (a, b, c) = two_askers(&w).await;
    w.finish(&b, "It costs 42.").await;
    w.read(&b, "look up the stock").await;
    w.finish(&b, "There are seven.").await;
    eventually("both results", || {
        !results(&w, &a).is_empty() && !results(&w, &c).is_empty()
    })
    .await;
    let (for_a, for_c) = (results(&w, &a), results(&w, &c));
    assert!(
        for_a.len() == 1 && for_a[0].contains("It costs 42."),
        "{for_a:?}"
    );
    assert!(
        for_c.len() == 1 && for_c[0].contains("There are seven."),
        "{for_c:?}"
    );
}

#[tokio::test]
async fn stop_ends_the_work_for_one_asker_only() {
    let w = World::new().await;
    let (a, b, c) = two_askers(&w).await;
    let helper = worker(&w, &w.caller(&b).await).await;
    stop(&w, &a).await;
    eventually("the worker ends", || w.active_run(&helper).is_none()).await;
    w.read(&b, "look up the stock").await;
    w.finish(&b, "There are seven.").await;
    eventually("the other asker is told", || {
        w.leg_states(&c) == [State::Answered]
    })
    .await;
    assert_eq!(w.leg_states(&a), [State::Stopped]);
}

/// What B says before its command ends is no result, also when C's request comes in between.
#[tokio::test]
async fn a_command_holds_the_request_it_is_for() {
    let w = World::new().await;
    let (a, b, c) = two_askers(&w).await;
    let gate = command(&w, &w.caller(&b).await).await;
    w.finish(&b, "I am counting.").await;
    w.read(&b, "look up the stock").await;
    w.finish(&b, "There are seven.").await;
    eventually("C has its answer", || !results(&w, &c).is_empty()).await;
    w.settle().await;
    assert_eq!(results(&w, &a), Vec::<String>::new());
    std::fs::write(&gate, "").unwrap();
    w.read(&b, "[Background process").await;
    w.finish(&b, "It costs 42.").await;
    eventually("A has its answer", || !results(&w, &a).is_empty()).await;
    assert!(results(&w, &a)[0].contains("It costs 42."));
}

/// A asks twice, and one run of B works on both. Its command and its worker are for both.
#[tokio::test]
async fn work_of_a_run_holds_every_request_the_run_took() {
    for with_worker in [false, true] {
        let w = World::new().await;
        let (a, b, _) = w.bots();
        w.person(&a, "what does it cost, and is it in stock").await;
        let ca = w.caller(&a).await;
        ok(&w.send(&ca, &b, "look up the price").await);
        w.read(&b, "look up the price").await;
        let run = w.active_run(&b);
        ok(&w.send(&ca, &b, "look up the stock").await);
        w.read(&b, "look up the stock").await;
        assert_eq!(w.active_run(&b), run, "one asker, one run");
        w.finish(&a, "I asked Scout.").await;
        let cb = w.caller(&b).await;
        let (helper, gate) = match with_worker {
            true => (Some(worker(&w, &cb).await), None),
            false => (None, Some(command(&w, &cb).await)),
        };
        w.finish(&b, "I am counting.").await;
        w.settle().await;
        assert_eq!(
            results(&w, &a),
            Vec::<String>::new(),
            "worker {with_worker}"
        );
        if let Some(helper) = helper {
            w.finish(&helper, "Seven.").await;
            w.read(&b, "Seven.").await;
        }
        if let Some(gate) = gate {
            std::fs::write(gate, "").unwrap();
            w.read(&b, "[Background process").await;
        }
        w.finish(&b, "It costs 42, and there are seven.").await;
        eventually("answered", || {
            w.leg_states(&a) == [State::Answered, State::Answered]
        })
        .await;
        let told = results(&w, &a);
        assert!(
            !told.is_empty() && told.iter().all(|t| t.contains("It costs 42, and")),
            "{told:?}"
        );
    }
}

/// B asks its asker again and again, with another request waiting.
#[tokio::test]
async fn questions_back_reach_the_limit() {
    let w = World::new().await;
    let (_, b, c) = two_askers(&w).await;
    w.finish(&b, "It costs 42.").await;
    w.read(&b, "look up the stock").await;
    let cb = w.caller(&b).await;
    let mut sent = 0;
    for n in 0..8 {
        let text = format!("which one {n}.");
        let (one, ()) = tokio::join!(w.send_with(&cb, &c, &text, true), async {
            if within(6, || !w.inputs(&c, &text).is_empty()).await {
                w.read(&c, &text).await;
                w.finish(&c, &format!("Answer to {text}")).await;
            }
        });
        if outcome(&one) != "sent" {
            break;
        }
        sent += 1;
    }
    assert_eq!(sent, 3, "the request was hop 1 of 4");
}

/// The result a person waits for comes while A works for B. Stopping B's exchange does not take it.
#[tokio::test]
async fn stop_leaves_the_result_a_person_waits_for() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &c).await;
    w.person(&b, "is it in stock").await;
    ok(&w.send(&w.caller(&b).await, &a, "look up the stock").await);
    w.read(&a, "look up the stock").await;
    w.finish(&c, "It costs 42.").await;
    eventually("the result", || !results(&w, &a).is_empty()).await;
    stop(&w, &b).await;
    w.read(&a, "It costs 42.").await;
    let run = w.active_run(&a);
    w.settle().await;
    assert!(run.is_some() && w.active_run(&a) == run);
}
