//! What starts by itself while macOS asks a person about the program.
// discipline-allow: test-bloat-ratio three cases cover every way a routine starts, whose code is in six files

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::{AppEventAttemptOutcome, AppEventProvider, BotRole, ThreadId};
use goat2_engine_api::macos_asks::test_support::ask_about;

use crate::app_event_tests as app_event;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::gateway::store::GatewayStore;
use crate::runner::ServiceRunnerTestExt as _;
use crate::scheduled_tasks::{ScheduleError, StoredSchedule};
use crate::semantic_webhook_tests as webhook;
use crate::tests::{host_without_scheduler, open_test_host};
use crate::webhook_durability_tests::{delivery, eventually};

const TEAM: &str = r#"goat-team-routine/v1
id = "one-step"
name = "One step"
[schedule]
type = "interval"
everyMs = 3600000
[[steps]]
id = "only"
prompt = "Check in"
"#;

/// Nobody looks at the screen when a schedule or a webhook fires, so its run would wait for the answer.
#[tokio::test]
async fn only_by_hand_a_routine_starts_a_program_that_macos_asks_about() {
    let (dir, host, fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let thread = webhook::start_thread(&host, "asks", &cwd).await;
    let program = dir.path().join("codex");
    fake.set_checked_program(&program);
    let asks = ask_about(&program);
    let classified = webhook::install(&host, Ok(webhook::verdict(true, 0.9)));
    let hook = webhook::create_task(
        &host,
        "Hook",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook::webhook_schedule(None),
        Some(webhook::semantic("anything", 0.5)),
        &cwd,
    );
    let hourly = |title: &str, prompt: &str, bound: Option<&ThreadId>| {
        let every_ms = 3_600_000;
        let schedule = StoredSchedule::Interval { every_ms };
        let bound = bound.map(ThreadId::as_str);
        webhook::create_task(&host, title, prompt, bound, schedule, None, &cwd)
    };
    let bots = host.bots_snapshot();
    let bot = bots.iter().find(|bot| bot.role == BotRole::Main).unwrap();
    let routines = [
        hourly("New thread", "Check in", None),
        hourly("Bot", "Check in", Some(&bot.session_thread_id)),
        hourly("Team", TEAM, None),
    ];
    let tasks = host.scheduled_tasks();
    let task = |id: &str| tasks.get_task(id).unwrap().unwrap();

    // No check of the providers has run yet, so the first firing waits for it.
    let at = u64::try_from(crate::app_events::now_ms()).unwrap();
    let waits = delivery(&hook, "whdel-asks", r#"{"status":"x"}"#, at);
    for _ in 0..2 {
        let refused = tasks.accept_webhook(&host, &waits).await.unwrap_err();
        assert!(matches!(refused, ScheduleError::Held(_)), "{refused:?}");
    }
    let outcome = || webhook::delivery_row(&host, &hook, "whdel-asks").outcome;
    assert_eq!(outcome(), "pending");
    assert_eq!(classified.load(Ordering::SeqCst), 0);
    assert_eq!(task(&hook).recent_runs.len(), 1, "a delivery fails once");
    let due = routines.iter().filter_map(|id| task(id).next_run_at_ms);
    let fired = tasks.fire_due_for_test(&host, due.max().unwrap()).await;
    assert_eq!(fired, routines.len());
    for id in routines.iter().chain([&hook]) {
        let why = task(id).last_run.unwrap().error.unwrap();
        assert!(why.contains("macOS asks"), "{}: {why}", task(id).title);
    }
    let last = task(&routines[0]).last_run.unwrap();
    assert_eq!(last.thread_id, None, "no empty thread is left behind");
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());

    // With the policy on, the bot has a rule of its own for a model that cannot run.
    crate::bot::model_policy::set_enabled(&host, true);
    let said = host.store().last_seq(&bot.session_thread_id);
    let of_team = tasks.dispatch_claimed_for_test(&host, task(&routines[2]));
    of_team.await.unwrap_err();
    assert!(host.store().last_seq(&bot.session_thread_id) > said);
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());

    tasks.run_now(&host, &routines[0], None).await.unwrap();
    let start = async {
        while fake.calls().is_empty() {
            // discipline-allow: test-fixed-sleep bounded poll step (10 s deadline) for the start of the run
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), start)
        .await
        .expect("a person asked for this run");

    drop(asks);
    webhook::accept(&host, &waits).await;
    assert_eq!(outcome(), "accepted");
    assert_eq!(classified.load(Ordering::SeqCst), 1);
    host.shutdown().await;
}

/// It can take days until a person answers. If each delivery waited its time after the one before it, they would fill the outbox.
#[tokio::test]
async fn deliveries_wait_side_by_side_while_macos_asks_about_the_program() {
    let (dir, host, fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let thread = webhook::start_thread(&host, "asks", &cwd).await;
    let program = dir.path().join("codex");
    fake.set_checked_program(&program);
    let asks = ask_about(&program);
    let schedule = webhook::webhook_schedule(None);
    let hook = webhook::create_task(
        &host,
        "Hook",
        "Go",
        Some(thread.as_str()),
        schedule,
        None,
        &cwd,
    );
    let gateway = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let now = u64::try_from(crate::app_events::now_ms()).unwrap();
    for (id, minutes) in [("first", 40), ("second", 20), ("new", 0)] {
        let at = now - minutes * 60_000;
        let sent = delivery(&hook, id, "{}", at);
        assert!(gateway.enqueue_webhook(&sent, &[], at, at).unwrap());
    }
    let tasks = host.scheduled_tasks();
    tasks.start_webhook_consumer(&host, Arc::clone(&gateway));
    let outcomes = || {
        let mut rows = tasks.list_deliveries(&hook, None).unwrap();
        rows.sort_by(|a, b| a.received_at.cmp(&b.received_at));
        let outcomes = rows.into_iter().map(|row| row.outcome);
        outcomes.collect::<Vec<_>>()
    };
    eventually("the two old ones to be given up", || {
        outcomes() == ["dispatch_failed", "dispatch_failed", "pending"]
    })
    .await;
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());

    drop(asks);
    eventually("the new one to run", || {
        outcomes() == ["dispatch_failed", "dispatch_failed", "accepted"]
    })
    .await;
    host.shutdown().await;
}

/// Nothing brings an event again, so the queue keeps it until a person has answered.
#[tokio::test]
async fn an_event_waits_while_macos_asks_about_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        ..FakeScript::default()
    });
    let host = host_without_scheduler(dir.path(), fake.clone()).await;
    let program = dir.path().join("codex");
    fake.set_checked_program(&program);
    let asks = ask_about(&program);
    let (mail, relay) = (AppEventProvider::Email, "relay-1");
    app_event::install(&host, true, vec![app_event::catalog_item(mail, relay)]);
    let id = app_event::create(&host, mail, relay, app_event::strict_email()).await;
    let sent = app_event::email_delivery("d9", relay, "ops@example.com", true);
    let event = crate::app_events::gateway_envelope(&sent, true).unwrap();
    let svc = host.scheduled_tasks();
    svc.admit_app_event(event, None).unwrap();
    let runner = svc.runner();
    let kept = || {
        let in_a_minute = crate::app_events::now_ms() + 60_000;
        let mut store = svc.store().lock().unwrap();
        let due = store.claim_due_app_event_batches(in_a_minute, "epoch-1", 8);
        due.unwrap()
    };
    for batch in kept() {
        runner.run_batch(&host, batch).await;
    }
    // A batch that the last host had begun.
    for batch in kept() {
        runner.reconcile_batch(&host, batch).await;
    }
    let started = (AppEventAttemptOutcome::Started, None);
    assert_eq!(app_event::attempts(&host, &id), [started]);
    let task = svc.get_task(&id).unwrap().unwrap();
    assert!(task.last_run.unwrap().error.unwrap().contains("macOS asks"));
    assert_eq!(task.recent_runs.len(), 1, "an event fails once");
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());

    drop(asks);
    for batch in kept() {
        runner.run_batch(&host, batch).await;
    }
    let last = svc.get_task(&id).unwrap().unwrap().last_run.unwrap();
    assert_eq!(last.error, None);
    assert!(kept().is_empty(), "the event is done");
    host.shutdown().await;
}
