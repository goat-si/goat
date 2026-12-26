//! Work that starts by itself goes on from the run that began it.

use goat2_contracts::{ClientFrame, InputId, LogEvent};
use goat2_host::api::WsHost;
use goat2_host::bot::board_collab::{FLOWS_FILE, Ledger};
use goat2_host::engine::EngineEvent;
use serde_json::json;

use super::common::{asked, results, within};
use super::world::{World, eventually, ok, outcome};

use goat2_host::api::{McpHost, SurfaceResult};
use goat2_host_mcp_dispatch::HostMcp as _;
/// A wait for a reply moves to the background when the person writes.
#[tokio::test]
async fn a_wait_that_moved_to_the_background_brings_the_result_once() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    let (_, ()) = tokio::join!(w.send_with(&ca, &b, "look up the price", true), async {
        w.read(&b, "look up the price").await;
        w.person(&a, "also say hello").await;
    });

    w.finish(&a, "Hello, Scout is looking.").await;
    if w.fake.active_turn(&a).is_some() {
        w.finish(&a, "Hello.").await;
    }
    w.finish(&b, "It costs 42.").await;
    w.settle().await;
    w.settle().await;
    let all: Vec<_> = (w.host.store().read_after(&a, 0).unwrap().into_iter())
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) if i.text.contains("It costs 42.") => {
                Some(i.client_request_id)
            }
            _ => None,
        })
        .collect();

    let _ = c;
    assert_eq!(all.len(), 1, "the result came more than once");
}

/// The engine goes on by itself after its own background work.
#[tokio::test]
async fn what_the_engine_goes_on_with_belongs_to_the_request() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    asked(&w, &a, &b).await;
    w.fake.emit(
        &b,
        EngineEvent::ContinuationRequested {
            key: "c1".into(),
            text: "background work finished".into(),
        },
    );
    eventually("queued", || {
        !w.host.store().fold(&b).unwrap().queued_inputs.is_empty()
    })
    .await;
    w.finish(&b, "I am still comparing.").await;
    w.settle().await;
    assert!(results(&w, &a).is_empty(), "an interim word is no result");
    ok(&w.send(&w.caller(&b).await, &c, "check it").await);
    w.finish(&b, "I asked for a check.").await;
    w.read(&c, "check it").await;
    w.finish(&c, "It is right.").await;
    w.read(&b, "It is right.").await;
    w.finish(&b, "It costs 42.").await;
    eventually("the result", || !results(&w, &a).is_empty()).await;
    let all = results(&w, &a);
    assert!(all.len() == 1 && all[0].contains("It costs 42."), "{all:?}");
}

/// Stop, and then the engine goes on by itself.
#[tokio::test]
async fn stop_takes_back_what_the_engine_goes_on_with() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    asked(&w, &a, &b).await;
    w.fake.emit(
        &b,
        EngineEvent::ContinuationRequested {
            key: "c1".into(),
            text: "background work finished".into(),
        },
    );
    eventually("queued", || {
        !w.host.store().fold(&b).unwrap().queued_inputs.is_empty()
    })
    .await;
    let card = goat2_host::bot::board_collab::list(&w.host, &a)
        .exchanges
        .remove(0);
    let stop: ClientFrame = serde_json::from_value(json!({"type":"bot_exchange_action","reqId":"s","clientRequestId":"s","threadId":a,"exchangeId":card.exchange_id,"action":"stop"})).unwrap();
    w.host.command(stop).await.unwrap();
    let runs = within(4, || w.active_run(&b).is_some()).await;

    assert!(!runs, "work goes on after Stop");
}

fn schedule_args(key: &str, prompt: &str) -> goat2_host::mcp::schedule::ScheduleCreateArgs {
    serde_json::from_value(
        json!({"prompt": prompt, "title": key, "bindToCurrentThread": true, "clientRequestId": key,
        "schedule": {"type": "interval", "everyMs": 86400000}}),
    )
    .unwrap()
}

/// Two bots go on through routines they set up themselves.
#[tokio::test]
async fn routines_of_bots_go_on_with_the_count() {
    use goat2_host::api::McpHost;
    use goat2_host_mcp_dispatch::HostMcp as _;
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&a, "compare the prices").await;
    let mut hops = Vec::new();
    for n in 0..6 {
        let (from, to) = if n % 2 == 0 { (&a, &b) } else { (&b, &a) };
        let c = w.caller(from).await;
        let made = w
            .host
            .mcp()
            .schedule_create(&c, schedule_args(&format!("k{n}"), &format!("fire {n}")))
            .await;
        let SurfaceResult::Ok { value, .. } = &made else {
            println!("t12 create {n}: {made:?}");
            break;
        };
        let id = ["scheduledTaskId", "taskId", "id"]
            .iter()
            .find_map(|k| {
                value[*k]
                    .as_str()
                    .or(value["task"][*k].as_str())
                    .or(value["scheduledTask"][*k].as_str())
            })
            .map(str::to_owned);
        let Some(id) = id else {
            println!("t12 id? {value}");
            break;
        };
        let ran = w
            .host
            .mcp()
            .schedule_run(
                &c,
                serde_json::from_value(json!({"taskId": id, "clientRequestId": format!("r{n}")}))
                    .unwrap(),
            )
            .await;
        if !matches!(ran, SurfaceResult::Ok { .. }) {
            println!("t12 run {n}: {ran:?}");
            break;
        }
        w.finish(from, "Later.").await;
        w.read(from, &format!("fire {n}")).await;
        let c = w.caller(from).await;
        let text = format!("message {n}");
        let sent = outcome(&w.send(&c, to, &text).await);

        hops.push(sent.clone());
        if sent != "sent" {
            break;
        }
        w.read(to, &text).await;
        w.finish(from, "Sent.").await;
    }

    assert!(
        hops.len() < 6 || hops.iter().any(|h| h != "sent"),
        "six hand-offs in a row and no limit"
    );
}

/// Work that a finished conversation of another machine left behind (a pull request watch, a launched thread) wakes the bot after the host forgot the exchange.
async fn reply_seen(flow: &str) -> bool {
    let w = World::new().await;
    let (_, b, _) = w.bots();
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
    let at = goat2_host::bot::board_collab::Cursor {
        flow: flow.into(),
        hop: 1,
        parent: Some("remote:x".into()),
    };
    ledger.start_work(
        "wait_x",
        at,
        &b,
        None,
        chrono::Utc::now().timestamp_millis(),
    );
    ledger.save(&path).unwrap();
    let w = World::open(dir, fake, prs, generation + 1).await;
    let wake = goat2_host::core::actor::NewInput::system(
        "the build is green".into(),
        "bot-wait:wait_x:matched".into(),
    );
    goat2_host::core::commands::ask(&w.host, &b, |tx| {
        goat2_host::core::actor::Msg::Wake(wake, tx)
    })
    .await
    .unwrap();
    w.caller(&b).await;
    w.finish(&b, "Your build is green.").await;
    within(4, || {
        w.person_reads(&b)
            .iter()
            .any(|t| t == "Your build is green.")
    })
    .await
}

#[tokio::test]
async fn a_reply_after_a_forgotten_exchange_of_this_machine_is_seen() {
    assert!(reply_seen("root_in_1").await);
}

#[tokio::test]
async fn a_reply_after_a_forgotten_exchange_of_another_machine_is_seen() {
    assert!(
        reply_seen("peer_node-a_root_in_1").await,
        "the reply is hidden"
    );
}

/// A wait of the main bot for an ordinary thread moves to the background. Its wake is the person's work, so the bot may ask
/// another one.
#[tokio::test]
async fn the_wake_of_a_background_wait_may_ask_a_bot() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let notes = w.ordinary_thread("notes").await;
    w.person(&notes, "build it").await;
    w.caller(&notes).await;
    w.person(&a, "watch the build").await;
    let ca = w.caller(&a).await;
    let wait = serde_json::from_value(json!({"threadId": notes, "returnReply": true})).unwrap();
    let (waited, ()) = tokio::join!(w.host.mcp().thread_wait(&ca, wait), async {
        // What a new message of the person does to the waits of the run, once this one has begun.
        eventually("the wait moves to the background", || {
            let message = InputId::new("in_hello");
            (w.host).promote_inflight_waits(&a, &ca.run_id, message) > 0
        })
        .await;
    });
    ok(&waited);
    w.finish(&a, "Hello.").await;
    w.finish(&notes, "The build is green.").await;
    w.read(&a, "The build is green.").await;
    let sent = w.send(&w.caller(&a).await, &b, "check the build").await;
    assert_eq!(outcome(&sent), "sent");
}
