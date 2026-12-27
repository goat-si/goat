//! Routines and engine work: who asked for them decides how they count and whether their answers are seen.

use goat2_contracts::{
    BoardEventKind, BoardMembersInput, BoardPostInput, BoardTrustPartition, ClientFrame, ThreadId,
};
use goat2_host::api::{McpHost, SurfaceResult, WsHost};
use goat2_host::bot::board_collab;
use goat2_host::engine::EngineEvent;
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_ports::board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardService as _, BoardStore as _,
};
use serde_json::json;

use super::common::within;
use super::world::{World, eventually, ok, outcome};

fn args(key: &str, prompt: &str) -> goat2_host::mcp::schedule::ScheduleCreateArgs {
    serde_json::from_value(
        json!({"prompt": prompt, "title": key, "bindToCurrentThread": true, "clientRequestId": key,
        "schedule": {"type": "interval", "everyMs": 86400000}}),
    )
    .unwrap()
}

async fn routine(w: &World, thread: &ThreadId, prompt: &str) -> String {
    let made = (w.host.mcp())
        .schedule_create(&w.caller(thread).await, args("k", prompt))
        .await;
    let SurfaceResult::Ok { value, .. } = &made else {
        panic!("{made:?}")
    };
    value["scheduledTaskId"].as_str().unwrap().to_owned()
}

async fn internal_run(w: &World, bot: &ThreadId) {
    let store = w.host.board().store();
    let board = (store.create_board(
        bot,
        BoardTrustPartition::Personal,
        BoardEffectiveWakePolicy::Always,
    ))
    .unwrap()
    .board_id;
    let owner = store
        .members(
            &AuthenticatedPrincipal::Person,
            &BoardMembersInput {
                board_id: board.clone(),
                include_inactive: false,
            },
        )
        .unwrap()
        .members
        .remove(0)
        .member_id;
    let post = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board,
        kind: BoardEventKind::Instruction,
        text: "review the plan".into(),
        to: vec![owner],
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: vec![],
        client_request_id: "review".into(),
    };
    (w.host.board().service())
        .post(&AuthenticatedPrincipal::Person, post)
        .await
        .unwrap();
    eventually("the board wake", || {
        !w.inputs(bot, "[board wake]").is_empty() && w.active_run(bot).is_some()
    })
    .await;
    w.caller(bot).await;
}

/// A person asks once for a routine. From then on only the bot acts: each firing asks the other bot and starts a command,
/// and the run the command wakes starts the routine again.
#[tokio::test]
async fn a_routine_and_a_command_do_not_start_a_new_count() {
    const ROUNDS: usize = 70;
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&b, "stay busy").await;
    w.caller(&b).await;
    w.person(&a, "compare the prices").await;
    let id = routine(&w, &a, "look again").await;
    let run_now = |n: usize| {
        serde_json::from_value(json!({"taskId": id, "clientRequestId": format!("r{n}")})).unwrap()
    };
    ok(&w
        .host
        .mcp()
        .schedule_run(&w.caller(&a).await, run_now(0))
        .await);
    w.finish(&a, "Later.").await;
    let mut sent = 0;
    for n in 0..ROUNDS {
        eventually("a firing", || {
            w.inputs(&a, "look again").len() == n + 1 && w.active_run(&a).is_some()
        })
        .await;
        let c = w.caller(&a).await;
        let answer = w.queue(&c, &b, &format!("message {n}.")).await;
        if outcome(&answer) != "sent" {
            break;
        }
        sent += 1;
        let command = json!({"command": format!("sleep 0.3; echo done{n}."), "clientRequestId": format!("c{n}")});
        w.tool(&c, "process.run", command).await;
        w.finish(&a, "Asked.").await;
        eventually("the command wakes it", || {
            !w.inputs(&a, &format!("done{n}.")).is_empty() && w.active_run(&a).is_some()
        })
        .await;
        let again = (w.host.mcp())
            .schedule_run(&w.caller(&a).await, run_now(n + 1))
            .await;
        if outcome(&again) != "sent" {
            break;
        }
        w.finish(&a, "Again.").await;
    }
    assert!(
        sent < ROUNDS,
        "{sent} hand-offs after one message of a person, no limit"
    );
}

/// A routine of the person is touched by hidden board work. Its next answer still belongs in the chat.
async fn reminder(touched: bool) -> bool {
    let w = World::new().await;
    let (a, _, _) = w.bots();
    w.person(&a, "remind me to call").await;
    let id = routine(&w, &a, "say the reminder").await;
    w.finish(&a, "I will.").await;
    if touched {
        internal_run(&w, &a).await;
        let update =
            serde_json::from_value(json!({"scheduledTaskId": id, "enabled": true})).unwrap();
        let done = (w.host.mcp())
            .schedule_update(&w.caller(&a).await, update)
            .await;
        ok(&done);
        w.finish(&a, "The plan is fine.").await;
    }
    w.host.run_scheduled_task_now(&id, None).await.unwrap();
    w.read(&a, "say the reminder").await;
    w.finish(&a, "Call your mother.").await;
    within(4, || {
        w.person_reads(&a).contains(&"Call your mother.".to_owned())
    })
    .await
}

#[tokio::test]
async fn a_reminder_is_seen() {
    assert!(reminder(false).await);
}

#[tokio::test]
async fn a_reminder_touched_by_board_work_is_seen() {
    assert!(
        reminder(true).await,
        "the answer to the person's routine is hidden"
    );
}

/// The person's work goes on in the engine. Hidden board work runs in between, and then the engine goes on by itself.
async fn build(between: bool) -> bool {
    let w = World::new().await;
    let (a, _, _) = w.bots();
    w.person(&a, "build it in the background").await;
    w.caller(&a).await;
    w.finish(&a, "It builds.").await;
    if between {
        internal_run(&w, &a).await;
        w.finish(&a, "The plan is fine.").await;
    }
    w.fake.emit(
        &a,
        EngineEvent::ContinuationRequested {
            key: "c1".into(),
            text: "background work finished".into(),
        },
    );
    w.caller(&a).await;
    w.finish(&a, "The build is green.").await;
    within(4, || {
        w.person_reads(&a)
            .contains(&"The build is green.".to_owned())
    })
    .await
}

#[tokio::test]
async fn what_the_engine_goes_on_with_is_seen() {
    assert!(build(false).await);
}

#[tokio::test]
async fn what_the_engine_goes_on_with_after_board_work_is_seen() {
    assert!(
        build(true).await,
        "the answer to the person's work is hidden"
    );
}

/// Another bot is asked to switch the person's routine on. It fires a day later and may still ask a bot.
async fn next_day(touched: bool) -> String {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "ask for the price every day").await;
    let id = routine(&w, &a, "the daily question").await;
    if touched {
        ok(&w
            .send(&w.caller(&a).await, &b, "switch my routine on")
            .await);
        w.read(&b, "switch my routine on").await;
        let update =
            serde_json::from_value(json!({"scheduledTaskId": id, "enabled": true})).unwrap();
        ok(&w
            .host
            .mcp()
            .schedule_update(&w.caller(&b).await, update)
            .await);
        w.finish(&a, "I asked Scout.").await;
        w.finish(&b, "It is on.").await;
        w.read(&a, "It is on.").await;
    }
    w.finish(&a, "Good.").await;
    w.settle().await;
    assert!(w.active_run(&a).is_none());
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
    w.host.run_scheduled_task_now(&id, None).await.unwrap();
    w.read(&a, "the daily question").await;
    outcome(&w.send(&w.caller(&a).await, &c, "what is the price").await)
}

#[tokio::test]
async fn a_routine_of_the_person_asks_the_next_day() {
    assert_eq!(next_day(false).await, "sent");
}

#[tokio::test]
async fn a_routine_another_bot_switched_on_asks_the_next_day() {
    assert_eq!(next_day(true).await, "sent");
}

async fn go_on(w: &World, a: &ThreadId, key: &str) {
    w.fake.emit(
        a,
        EngineEvent::ContinuationRequested {
            key: key.into(),
            text: "background work finished".into(),
        },
    );
    w.caller(a).await;
}

/// The person has a routine. A run whose cause is in doubt starts it and a command. The command wakes a run of the same
/// kind, and so on. No person writes.
#[tokio::test]
async fn a_run_whose_cause_is_in_doubt_gives_a_routine_no_new_count() {
    const ROUNDS: usize = 90;
    let w = World::new().await;
    let (a, b, _) = w.bots();
    w.person(&b, "stay busy").await;
    w.caller(&b).await;
    w.person(&a, "compare the prices").await;
    let id = routine(&w, &a, "look again").await;
    w.finish(&a, "Later.").await;
    internal_run(&w, &a).await;
    w.finish(&a, "The plan is fine.").await;
    go_on(&w, &a, "c1").await;
    let mut sent = 0;
    for n in 0..ROUNDS {
        let c = w.caller(&a).await;
        let refused = outcome(&w.send(&c, &b, &format!("direct {n}")).await);
        assert_ne!(refused, "sent", "a run in doubt hands nothing on itself");
        let gate = w.folder().join(format!("gate{n}"));
        let command = json!({"command": format!("while [ ! -e {} ]; do sleep 0.05; done; echo done{n}.", gate.display()), "clientRequestId": format!("c{n}")});
        w.tool(&c, "process.run", command).await;
        let run = serde_json::from_value(json!({"taskId": id, "clientRequestId": format!("r{n}")}))
            .unwrap();
        let again = w.host.mcp().schedule_run(&c, run).await;
        if outcome(&again) != "sent" {
            break;
        }
        w.finish(&a, "Again.").await;
        eventually("a firing", || {
            w.inputs(&a, "look again").len() == n + 1 && w.active_run(&a).is_some()
        })
        .await;
        let answer = w
            .queue(&w.caller(&a).await, &b, &format!("message {n}."))
            .await;
        if outcome(&answer) != "sent" {
            break;
        }
        sent += 1;
        w.finish(&a, "Asked.").await;
        std::fs::write(&gate, "").unwrap();
        eventually("the command wakes it", || {
            !w.inputs(&a, &format!("done{n}.")).is_empty() && w.active_run(&a).is_some()
        })
        .await;
    }
    assert_eq!(sent, 0, "a run in doubt gave its routine a new count");
}

/// The person asks on a board for a reminder. When it fires, they can read it.
#[tokio::test]
async fn a_reminder_asked_for_on_a_board_is_seen() {
    let w = World::new().await;
    let (a, _, _) = w.bots();
    internal_run(&w, &a).await;
    let id = routine(&w, &a, "say the reminder").await;
    w.finish(&a, "It is set.").await;
    w.host.run_scheduled_task_now(&id, None).await.unwrap();
    w.read(&a, "say the reminder").await;
    w.finish(&a, "Call your mother.").await;
    assert!(
        within(4, || w
            .person_reads(&a)
            .contains(&"Call your mother.".to_owned()))
        .await
    );
}

/// The bot asks Scout for the best time and then moves the person's routine. A day later the person edits it themselves.
async fn moved(edited: bool) -> String {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "ask for the price every day").await;
    let id = routine(&w, &a, "the daily question").await;
    w.finish(&a, "Done.").await;
    w.person(&a, "ask Scout for the best time and move it")
        .await;
    ok(&w.send(&w.caller(&a).await, &b, "what time is best").await);
    w.finish(&a, "I asked Scout.").await;
    w.read(&b, "what time is best").await;
    w.finish(&b, "Every two days.").await;
    w.read(&a, "Every two days.").await;
    let update = serde_json::from_value(
        json!({"scheduledTaskId": id, "schedule": {"type": "interval", "everyMs": 172800000}}),
    )
    .unwrap();
    ok(&w
        .host
        .mcp()
        .schedule_update(&w.caller(&a).await, update)
        .await);
    w.finish(&a, "Moved.").await;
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
    if edited {
        let edit: ClientFrame = serde_json::from_value(
            json!({"type": "update_scheduled_task", "reqId": "e", "clientRequestId": "e",
            "scheduledTaskId": id, "schedule": {"type": "interval", "everyMs": 86400000}}),
        )
        .unwrap();
        w.host.command(edit).await.unwrap();
    }
    w.host.run_scheduled_task_now(&id, None).await.unwrap();
    w.read(&a, "the daily question").await;
    outcome(&w.send(&w.caller(&a).await, &c, "what is the price").await)
}

#[tokio::test]
async fn a_moved_routine_asks_after_a_day() {
    assert_eq!(moved(false).await, "sent");
}

#[tokio::test]
async fn a_moved_routine_the_person_edited_asks_after_a_day() {
    assert_eq!(moved(true).await, "sent");
}

/// Nobody knows why this thread wakes. All that shares one exchange until a person writes, and its own routine is no person.
#[tokio::test]
async fn a_routine_does_not_renew_the_exchange_of_an_ordinary_thread() {
    let w = World::new().await;
    let (_, b, _) = w.bots();
    w.person(&b, "stay busy").await;
    w.caller(&b).await;
    let t = w.ordinary_thread("notes").await;
    let mut id = None;
    for n in 0..3 {
        let text = format!("something {n}.");
        w.wake(&t, &text).await;
        w.read(&t, &text).await;
        let c = w.caller(&t).await;
        ok(&w.queue(&c, &b, &format!("check {n}.")).await);
        if id.is_none() {
            id = Some(routine(&w, &t, "look again").await);
        }
        let now = json!({"taskId": id, "clientRequestId": format!("r{n}")});
        let now = serde_json::from_value(now).unwrap();
        ok(&w.host.mcp().schedule_run(&c, now).await);
        w.finish(&t, "Asked.").await;
        eventually("the firing", || {
            w.inputs(&t, "look again").len() == n + 1 && w.active_run(&t).is_some()
        })
        .await;
        w.finish(&t, "Looked.").await;
    }
    assert_eq!(w.flows().len(), 1);
}
