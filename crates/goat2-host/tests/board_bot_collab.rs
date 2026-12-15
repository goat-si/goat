//! Bot-to-bot board collaboration on the fake engine (C04, P0-05): a hand-off between bots is
//! internal work (its input marked before it is sent, nothing sent when the mark cannot be stored),
//! reaches no person's chat, channel or notes, owes the person's message it carried a reply that
//! survives a restart, and passes its flow's hop cap, ring, crossing and boundary checks.
//!
//! Internal work starts the way a board delivery starts it ([board_collab::open_root]: the flow's
//! root and the input's internal mark are stored before an agent input is sent, the B3 hand-off
//! contract); from there the bots talk through `thread.send`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    Actor, BotRole, ClientFrame, InputMode, InputSource, LogEvent, NotifyKind, RunId, ThreadId,
};
use goat2_host::api::{
    BotNotesChangeArgs, Caller, McpHost, SurfaceResult, ThreadSendArgs, UserSendArgs, WsHost,
};
use goat2_host::bot::board_collab::{self, FLOWS_FILE, Ledger};
use goat2_host::bot::guards::GuardOptions;
use goat2_host::bot::guards::reply_sink::{self, MARKS_FILE, OWED_REPLY_WAKE, ReplySink};
use goat2_host::bot::registry;
use goat2_host::core::actor::{Msg, NewInput};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

struct T {
    host: Host,
    fake: FakeEngine,
    dir: tempfile::TempDir,
}

fn options(path: std::path::PathBuf, generation: u64) -> HostOptions {
    HostOptions {
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        idle_stop: Duration::from_secs(30),
        // Guard timers far beyond the test: no host ack or fixed line lands on a loaded machine.
        bot_guards: GuardOptions {
            ack_after: Duration::from_secs(300),
            fixed_after: Duration::from_secs(600),
            check_every: Duration::from_millis(50),
            expiry_tick: Duration::from_millis(100),
            ..Default::default()
        },
        ..HostOptions::new(path, generation, "ui-token".into(), "/tmp".into())
    }
}

async fn setup() -> T {
    setup_with(|_| {}).await
}

async fn setup_with(change: impl FnOnce(&mut HostOptions)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts = options(path, 1);
    change(&mut opts);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T { host, fake, dir }
}

async fn reopen(t: T) -> T {
    let T { host, fake, dir } = t;
    host.shutdown().await;
    drop(host);
    let path = dir.path().to_path_buf();
    let (store, report) = LaneAStore::open(&path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        options(path, 2),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T { host, fake, dir }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
}

/// The main bot and two member bots: their session threads.
fn bots(t: &T) -> (ThreadId, ThreadId, ThreadId) {
    let main = t
        .host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let member = |name: &str| {
        registry::create_bot(
            &t.host,
            name.into(),
            "help".into(),
            main.face.clone(),
            main.default_model_selection.clone(),
            BotRole::Member,
        )
        .unwrap()
        .session_thread_id
    };
    (
        main.session_thread_id.clone(),
        member("Scout"),
        member("Critic"),
    )
}

fn active_run(t: &T, id: &ThreadId) -> Option<RunId> {
    t.host.runtime_of(id).and_then(|rt| rt.active_run)
}

/// The MCP caller of the run `id` is running now (its session's token, once the engine started).
async fn caller(t: &T, id: &ThreadId) -> Caller {
    eventually("a run", || {
        active_run(t, id).is_some() && t.fake.active_turn(id).is_some()
    })
    .await;
    let token = || {
        t.fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
    };
    eventually("the session's engine start", || token().is_some()).await;
    let grant = t.host.mcp().grant(&token().unwrap()).unwrap();
    let start = Instant::now();
    loop {
        if let Ok(c) = t.host.mcp().caller(&grant).await
            && Some(&c.run_id) == active_run(t, id).as_ref()
        {
            return c;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no caller for {id}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
}

/// Board work reaches `id` the way a board delivery sends it: the flow's root and the input's
/// internal mark are stored first, then an agent input goes in.
async fn board_delivery(t: &T, id: &ThreadId, key: &str, text: &str) {
    let root = board_collab::open_root(&t.host, id, key)
        .unwrap()
        .expect("a bot's conversation");
    let ack = goat2_host::core::commands::ask(&t.host, id, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: None,
                creation_source: None,
                text: text.to_owned(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: key.to_owned(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    root.sent(&ack.input_id);
}

async fn send(
    t: &T,
    from: &Caller,
    to: &ThreadId,
    key: &str,
    mode: Option<InputMode>,
) -> SurfaceResult {
    t.host
        .mcp()
        .thread_send(
            from,
            ThreadSendArgs {
                thread_id: to.clone(),
                host: None,
                text: format!("hand-off {key}"),
                mode,
                client_request_id: Some(key.into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await
}

fn refused(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn ok(result: &SurfaceResult) {
    assert!(matches!(result, SurfaceResult::Ok { .. }), "{result:?}");
}

/// The delivery key a hand-off of `from` keyed `key` gets.
fn delivery(from: &Caller, key: &str) -> String {
    format!("mcp:{}:send:{key}", from.thread_id)
}

fn flows(t: &T) -> Ledger {
    Ledger::load(&t.dir.path().join(FLOWS_FILE)).unwrap()
}

fn taken(t: &T, delivery: &str) -> bool {
    flows(t)
        .flows
        .iter()
        .flat_map(|f| f.hops.iter())
        .any(|h| h.delivery == delivery && h.taken)
}

/// Every line a person (or a channel mirroring the chat) could read on `id`.
fn person_lines(t: &T, id: &ThreadId) -> Vec<(NotifyKind, String)> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) => Some((n.kind, n.text)),
            _ => None,
        })
        .collect()
}

fn inputs_with(t: &T, id: &ThreadId, text: &str) -> usize {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains(text)))
        .count()
}

async fn finish(t: &T, id: &ThreadId, answer: &str) {
    assert!(t.fake.finish_turn(id, answer));
    eventually("the run ended", || active_run(t, id).is_none()).await;
}

/// P0-05: bot A's board work hands work to bot B. A mark that cannot be stored sends nothing; a
/// sent hand-off runs B internally, and neither run delivers a line to a person's chat (which a
/// connected channel mirrors), nor writes B's notes.
#[tokio::test]
async fn a_board_hand_off_reaches_no_person_and_an_unstored_mark_sends_nothing() {
    let t = setup().await;
    let (a, b, _) = bots(&t);
    board_delivery(&t, &a, "board-1", "coordinate the release with Scout").await;
    let ca = caller(&t, &a).await;
    assert_eq!(
        reply_sink::run_sink(&t.host, &ca.run_id),
        ReplySink::InternalBoard
    );

    // The marks file cannot be written: the hand-off is refused and nothing reaches B.
    let marks = t.dir.path().join(MARKS_FILE);
    let _ = std::fs::remove_file(&marks);
    std::fs::create_dir(&marks).unwrap();
    let blocked = send(&t, &ca, &b, "s-1", None).await;
    assert_eq!(refused(&blocked), "board_state_unavailable");
    assert_eq!(inputs_with(&t, &b, "hand-off s-1"), 0, "nothing was sent");
    assert!(
        flows(&t)
            .flows
            .iter()
            .flat_map(|f| f.hops.iter())
            .all(|h| h.delivery != delivery(&ca, "s-1")),
        "the refused hop was taken back"
    );
    std::fs::remove_dir(&marks).unwrap();

    ok(&send(&t, &ca, &b, "s-2", None).await);
    let cb = caller(&t, &b).await;
    assert_eq!(
        reply_sink::run_sink(&t.host, &cb.run_id),
        ReplySink::InternalBoard
    );
    // B's internal run cannot message the person, nor change its notes.
    let ack = t
        .host
        .mcp()
        .user_send(
            &cb,
            UserSendArgs {
                kind: NotifyKind::Ack,
                text: "On it!".into(),
            },
        )
        .await;
    assert_eq!(refused(&ack), "internal_board_run");
    let notes = t
        .host
        .mcp()
        .bot_notes_change(
            &cb,
            BotNotesChangeArgs {
                note: "release is friday".into(),
                replaces: None,
                client_request_id: Some("n-1".into()),
            },
        )
        .await;
    assert!(matches!(notes, SurfaceResult::Error { .. }), "{notes:?}");
    // Nor use a connected channel.
    for result in [
        t.host
            .mcp()
            .telegram_tool(&cb, "telegram.send", serde_json::json!({"text": "hi"}))
            .await,
        t.host
            .mcp()
            .discord_tool(&cb, "discord.send", serde_json::json!({"content": "hi"}))
            .await,
        t.host
            .mcp()
            .slack_tool(&cb, "slack.reply", serde_json::json!({"text": "hi"}))
            .await,
    ] {
        assert_eq!(refused(&result), "internal_board_run");
    }
    finish(&t, &b, "internal: checked the release checklist").await;
    finish(&t, &a, "internal: Scout has it").await;
    assert!(
        person_lines(&t, &b).is_empty(),
        "{:?}",
        person_lines(&t, &b)
    );
    assert!(
        person_lines(&t, &a).is_empty(),
        "{:?}",
        person_lines(&t, &a)
    );
    assert_eq!(
        reply_sink::owed(&t.host, &a) + reply_sink::owed(&t.host, &b),
        0
    );
    let ledger = flows(&t);
    assert_eq!(ledger.flows.len(), 1);
    // The board delivery (hop 0) and A's hand-off to B (hop 1), both taken.
    let hops: Vec<(u32, bool)> = ledger.flows[0]
        .hops
        .iter()
        .map(|h| (h.hop, h.taken))
        .collect();
    assert_eq!(hops, vec![(0, true), (1, true)]);
    t.host.shutdown().await;
}

/// A person's message steered into B's internal run is owed a reply; the reply comes from its own
/// wake after the internal work, survives a restart, and is delivered exactly once.
#[tokio::test]
async fn a_persons_message_during_board_work_is_answered_after_it_across_a_restart() {
    let t = setup().await;
    let (_, b, _) = bots(&t);
    board_delivery(&t, &b, "board-2", "review the plan for Critic").await;
    let cb = caller(&t, &b).await;
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-p1".into(),
            client_request_id: "p-1".into(),
            thread_id: b.clone(),
            text: "are you there?".into(),
            mode: InputMode::Steer,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap();
    let steered = || {
        t.fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Steer {
                thread_id,
                turn_id,
                input_ids,
                texts,
            } if thread_id == b && texts.iter().any(|x| x.contains("are you there?")) => {
                Some((turn_id, input_ids))
            }
            _ => None,
        })
    };
    eventually("the person's message steered into the internal run", || {
        steered().is_some()
    })
    .await;
    // The engine reads the steer into the internal turn.
    let (turn_id, input_ids) = steered().unwrap();
    t.fake.emit(
        &b,
        goat2_host::engine::EngineEvent::SteerUpdated {
            turn_id,
            input_ids: input_ids.into_iter().map(Into::into).collect(),
            status: goat2_host::engine::SteerStatus::Completed,
        },
    );
    assert_eq!(active_run(&t, &b), Some(cb.run_id.clone()));
    finish(&t, &b, "internal: plan reviewed").await;
    assert!(
        person_lines(&t, &b).is_empty(),
        "the internal answer is withheld"
    );
    assert_eq!(
        reply_sink::owed(&t.host, &b),
        1,
        "the person's reply is owed"
    );
    // The wake reaches B; the host restarts before the wake run answers.
    eventually("the owed-reply wake run", || {
        t.fake.active_turn(&b).is_some()
            && t.fake
                .turn_texts(&b)
                .iter()
                .any(|x| x.contains(OWED_REPLY_WAKE))
    })
    .await;
    let t = reopen(t).await;
    eventually("the wake again after the restart", || {
        active_run(&t, &b).is_some() && t.fake.active_turn(&b).is_some()
    })
    .await;
    assert_eq!(
        reply_sink::owed(&t.host, &b),
        1,
        "still owed after the restart"
    );
    finish(&t, &b, "Yes, I'm here. The plan looks good.").await;
    eventually("the owed reply settled", || {
        reply_sink::owed(&t.host, &b) == 0
    })
    .await;
    let lines = person_lines(&t, &b);
    let results: Vec<_> = lines
        .iter()
        .filter(|(k, _)| *k == NotifyKind::Result)
        .collect();
    assert_eq!(results.len(), 1, "answered exactly once: {lines:?}");
    assert!(results[0].1.contains("I'm here"));
    assert!(
        lines.iter().all(|(_, x)| !x.contains("internal:")),
        "{lines:?}"
    );
    t.host.shutdown().await;
}

/// Three bots: hops 1 to 4 pass and the fifth stops the flow; A to B to C back to A is a ring; a
/// message that crosses the other bot's unread one in the same flow is refused, while another
/// flow between the same bots passes.
#[tokio::test]
async fn hop_cap_ring_and_crossed_messages_between_three_bots() {
    let t = setup().await;
    let (a, b, c) = bots(&t);
    board_delivery(&t, &a, "board-3", "plan the launch with Scout and Critic").await;
    let ca = caller(&t, &a).await;

    // Hop 1: A to B.
    ok(&send(&t, &ca, &b, "h1", None).await);
    let cb = caller(&t, &b).await;
    eventually("B took hop 1", || taken(&t, &delivery(&ca, "h1"))).await;
    // B answers A (hop 2), queued behind A's running turn: it has not reached A yet.
    ok(&send(&t, &cb, &a, "h2-reply", Some(InputMode::Followup)).await);
    // A sends B again before reading B's answer: the messages cross.
    assert_eq!(
        refused(&send(&t, &ca, &b, "cross", None).await),
        "board_crossed_message"
    );
    // Another flow between the same bots is untouched: Critic's own board work reaches A.
    board_delivery(&t, &c, "board-4", "a separate question for the main bot").await;
    let cc0 = caller(&t, &c).await;
    ok(&send(&t, &cc0, &a, "other-flow", Some(InputMode::Followup)).await);
    finish(&t, &c, "internal: asked").await;

    // Hop 2 of the first flow: B to C, then C back to A is a ring.
    ok(&send(&t, &cb, &c, "h2", None).await);
    let cc = caller(&t, &c).await;
    eventually("C took hop 2", || taken(&t, &delivery(&cb, "h2"))).await;
    assert_eq!(
        refused(&send(&t, &cc, &a, "ring", None).await),
        "board_ring_detected"
    );
    // C answers B (hop 3) and B answers C (hop 4), each steered into the other's running turn.
    ok(&send(&t, &cc, &b, "h3", None).await);
    eventually("B took hop 3", || taken(&t, &delivery(&cc, "h3"))).await;
    ok(&send(&t, &cb, &c, "h4", None).await);
    eventually("C took hop 4", || taken(&t, &delivery(&cb, "h4"))).await;
    // Hop 5 is refused and the flow stays stopped.
    assert_eq!(
        refused(&send(&t, &cc, &b, "h5", None).await),
        "board_hop_limit_exceeded"
    );
    assert_eq!(
        refused(&send(&t, &cb, &c, "h5-again", None).await),
        "board_hop_limit_exceeded"
    );
    assert!(flows(&t).flows.iter().any(|f| f.halted));
    for (id, key) in [(&b, "h5"), (&c, "h5-again"), (&a, "ring"), (&b, "cross")] {
        assert_eq!(
            inputs_with(&t, id, &format!("hand-off {key}")),
            0,
            "{key} was sent"
        );
    }
    for id in [&a, &b, &c] {
        assert!(
            person_lines(&t, id).is_empty(),
            "{id}: {:?}",
            person_lines(&t, id)
        );
    }
    t.host.shutdown().await;
}

/// A worker that board work starts reports back internally: the run that takes its report is
/// internal and stands where the starting run stood (answering the bot that sent the work is
/// hop 2, not a ring), and no line, fallback included, reaches the person.
#[tokio::test]
async fn a_worker_started_by_board_work_reports_back_internally() {
    // Fast guard timers: a fallback line for the worker's report would land within the test.
    let t = setup_with(|o| {
        o.bot_guards.ack_after = Duration::from_millis(100);
        o.bot_guards.fixed_after = Duration::from_millis(300);
    })
    .await;
    let (a, b, _) = bots(&t);
    board_delivery(&t, &a, "board-5", "ask Scout to run the checks").await;
    let ca = caller(&t, &a).await;
    ok(&send(&t, &ca, &b, "w1", None).await);
    let cb = caller(&t, &b).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &cb,
            goat2_host::api::thread_start_input("Run the release checks"),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("the worker running", || {
        t.fake.active_turn(&worker).is_some()
    })
    .await;
    finish(&t, &b, "internal: started the checks").await;
    // The worker reports; its report wakes B in a new run.
    assert!(t.fake.finish_turn(&worker, "All checks passed."));
    let report = caller(&t, &b).await;
    assert_ne!(report.run_id, cb.run_id);
    assert_eq!(
        reply_sink::run_sink(&t.host, &report.run_id),
        ReplySink::InternalBoard
    );
    let at = board_collab::run_cursor(&t.host, &report.run_id).expect("in the flow");
    assert_eq!(at.hop, 1);
    // B answers A, which sent it the work: hop 2.
    ok(&send(&t, &report, &a, "w-reply", Some(InputMode::Followup)).await);
    let hop = flows(&t)
        .flows
        .iter()
        .flat_map(|f| f.hops.iter())
        .find(|h| h.delivery == delivery(&report, "w-reply"))
        .map(|h| h.hop);
    assert_eq!(hop, Some(2));
    finish(&t, &b, "internal: the checks passed").await;
    // Well past the guard timers: nothing reached the person, no fallback either.
    tokio::time::sleep(Duration::from_millis(1_500)).await; // discipline-allow: test-fixed-sleep bounded wait past the guard timers before asserting nothing landed
    assert!(
        person_lines(&t, &b).is_empty(),
        "{:?}",
        person_lines(&t, &b)
    );
    assert!(
        person_lines(&t, &a).is_empty(),
        "{:?}",
        person_lines(&t, &a)
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn an_internal_steer_withholds_the_scheduled_result() {
    use goat2_host::scheduled_tasks::{CreateTaskRequest, LastRunStatus};

    let t = setup_with(|opts| {
        opts.scheduler_runner = Some(Arc::new(goat2_host_scheduler::SchedulerDispatch));
    })
    .await;
    let (a, b, _) = bots(&t);
    let task = t
        .host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Report".into(),
            prompt: "Report progress".into(),
            bound_thread_id: Some(b.to_string()),
            ..Default::default()
        })
        .unwrap();
    let task_id = task.scheduled_task_id;
    t.host.run_scheduled_task_now(&task_id, None).await.unwrap();
    let routine = caller(&t, &b).await;
    board_delivery(&t, &a, "board-review", "Coordinate with Scout").await;
    let from = caller(&t, &a).await;
    ok(&send(&t, &from, &b, "internal-review", Some(InputMode::Steer)).await);
    eventually("board hand-off bound to the routine", || {
        reply_sink::run_sink(&t.host, &routine.run_id) == ReplySink::InternalBoard
    })
    .await;
    assert_eq!(active_run(&t, &b), Some(routine.run_id.clone()));
    finish(&t, &b, "Internal board answer").await;
    let view = || {
        t.host
            .scheduled_tasks()
            .get_task_view(&task_id)
            .unwrap()
            .unwrap()
    };
    eventually("scheduled settlement", || {
        view().last_run_status == LastRunStatus::Succeeded
    })
    .await;
    assert!(
        person_lines(&t, &b).is_empty(),
        "internal answer reached the person"
    );
    assert_eq!(view().last_run.unwrap().notification_suppressed, Some(true));
    t.host.shutdown().await;
}
