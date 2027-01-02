// discipline-allow: test-bloat-ratio three cases cover every way a routine starts while macOS asks, whose code is in six files
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use goat2_contracts::{AppEventAttemptOutcome, AppEventProvider, BotRole, LogEvent, ThreadId};
use goat2_engine_api::macos_asks::test_support::ask_about;
use goat2_host_ports::scheduled_tasks::{
    CreateTaskRequest, DISABLED_OWNER_NOTICE_INTERVAL_MS, FAILURE_STREAK_AUTO_DISABLE_THRESHOLD,
    LastRunRecord, LastRunStatus, OverrunPolicy, RoutineResilience, RunSettlement, ScheduleClock,
    ScheduleError, ScheduledTaskService, StoredNotificationPolicy, StoredSchedule,
    UpdateTaskRequest, format_rfc3339_ms,
};

use crate::api::ThreadLive;
use crate::app_event_tests as app_event;
use crate::core::Host;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::gateway::store::GatewayStore;
use crate::runner::ServiceRunnerTestExt as _;
use crate::semantic_webhook_tests as webhook;
use crate::tests::{host_without_scheduler, open_test_host, start_user_thread};
use crate::webhook_durability_tests::{delivery, eventually};

const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MIN_MS;
const BASE_MS: i64 = 1_796_153_400_000;

fn persistent_service(dir: &Path, now: &Arc<AtomicI64>) -> Arc<ScheduledTaskService> {
    let read = Arc::clone(now);
    let clock: ScheduleClock = Arc::new(move || read.load(Ordering::SeqCst));
    ScheduledTaskService::open(dir, Some(clock)).unwrap()
}

fn state(svc: &ScheduledTaskService, id: &str) -> RoutineResilience {
    svc.resilience_state(id).unwrap().unwrap()
}

fn due_ms(svc: &ScheduledTaskService, id: &str) -> i64 {
    svc.get_task(id).unwrap().unwrap().next_run_at_ms.unwrap()
}

async fn fire_next(svc: &Arc<ScheduledTaskService>, host: &Host, now: &AtomicI64, id: &str) {
    let due = due_ms(svc, id);
    now.store(due, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(host, due).await, 1);
}

fn interval_req(
    title: &str,
    prompt: &str,
    bound: Option<&str>,
    every_ms: u64,
) -> CreateTaskRequest {
    CreateTaskRequest {
        project_id: "default".to_owned(),
        title: title.to_owned(),
        prompt: prompt.to_owned(),
        enabled: true,
        bound_thread_id: bound.map(str::to_owned),
        fresh_session: false,
        schedule: StoredSchedule::Interval { every_ms },
        notification_policy: StoredNotificationPolicy::AllRuns,
        ..Default::default()
    }
}

async fn await_run_started(
    live_rx: &mut tokio::sync::broadcast::Receiver<ThreadLive>,
    fake: &FakeEngine,
    tid: &ThreadId,
) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(tid).is_none() {
            match live_rx.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    })
    .await
    .expect("scheduled turn did not start in time");
}

async fn await_settled(svc: &ScheduledTaskService, id: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = svc.get_task(id).unwrap().unwrap().last_run_status;
            if !matches!(status, LastRunStatus::Running | LastRunStatus::Never) {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("scheduled run did not settle in time");
}

fn auto_disable_notices(host: &Host, thread: &ThreadId) -> Vec<String> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::UserNotified(n) if n.text.contains("auto-disabled") => Some(n.text),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn failure_streak_persists_across_restart_auto_disables_at_ten_and_throttles_daily_owner_notices()
 {
    let (_dir, host, _fake) = open_test_host(true).await;
    let db_dir = tempfile::tempdir().unwrap();
    let main_bot_tid = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .expect("main bot present")
        .session_thread_id;

    let now = Arc::new(AtomicI64::new(BASE_MS));
    let svc = persistent_service(db_dir.path(), &now);
    let task_id = svc
        .create_task(interval_req(
            "Broken Digest",
            "Build daily digest",
            Some("thr_missing_target"),
            (24 * HOUR_MS) as u64,
        ))
        .unwrap()
        .scheduled_task_id;

    for expected in 1..=6_u32 {
        fire_next(&svc, &host, &now, &task_id).await;
        assert_eq!(state(&svc, &task_id).consecutive_failures, expected);
        assert!(svc.get_task(&task_id).unwrap().unwrap().enabled);
    }
    drop(svc);

    let svc = persistent_service(db_dir.path(), &now);
    assert_eq!(state(&svc, &task_id).consecutive_failures, 6);

    for expected in 7..=FAILURE_STREAK_AUTO_DISABLE_THRESHOLD {
        fire_next(&svc, &host, &now, &task_id).await;
        assert_eq!(state(&svc, &task_id).consecutive_failures, expected);
    }

    let disabled_task = svc.get_task(&task_id).unwrap().unwrap();
    assert!(!disabled_task.enabled);
    assert_eq!(disabled_task.next_run_at_ms, None);
    let res = state(&svc, &task_id);
    assert_eq!(
        res.consecutive_failures,
        FAILURE_STREAK_AUTO_DISABLE_THRESHOLD
    );
    assert!(res.auto_disabled_at_ms.is_some());
    assert!(res.last_failure_notice_at_ms.is_some());
    assert_eq!(auto_disable_notices(&host, &main_bot_tid).len(), 1);

    // Within 24h (even across a restart), no duplicate daily notice is emitted.
    let after_12h = now.load(Ordering::SeqCst) + 12 * HOUR_MS;
    now.store(after_12h, Ordering::SeqCst);
    drop(svc);
    let svc = persistent_service(db_dir.path(), &now);
    assert_eq!(svc.notify_auto_disabled_for_test(&host), 0);
    assert_eq!(auto_disable_notices(&host, &main_bot_tid).len(), 1);

    // After 24h, at most one daily notice is emitted.
    let after_25h = after_12h + DISABLED_OWNER_NOTICE_INTERVAL_MS;
    now.store(after_25h, Ordering::SeqCst);
    assert_eq!(svc.notify_auto_disabled_for_test(&host), 1);
    assert_eq!(svc.notify_auto_disabled_for_test(&host), 0);
    assert_eq!(auto_disable_notices(&host, &main_bot_tid).len(), 2);

    host.shutdown().await;
}

#[tokio::test]
async fn prior_failure_summary_injects_into_next_prompt_and_resets_only_on_completion_or_quiet_check()
 {
    let (dir, host, fake) = open_test_host(false).await;
    let db_dir = tempfile::tempdir().unwrap();
    let tid = start_user_thread(&host, "prior-fail").await;
    let mut live_rx = host.watch(&tid).0;
    let now = Arc::new(AtomicI64::new(BASE_MS));
    let svc = persistent_service(db_dir.path(), &now);

    let mut req = interval_req(
        "Health Watch",
        "Check service health",
        Some(tid.as_str()),
        (10 * MIN_MS) as u64,
    );
    req.creator_runtime_mode = Some(goat2_contracts::RuntimeMode::FullAccess);
    req.creator_cwd = Some(dir.path().display().to_string());
    let task_id = svc.create_task(req).unwrap().scheduled_task_id;

    // Two engine failures persist across SQLite reopen.
    for expected in 1..=2_u32 {
        fire_next(&svc, &host, &now, &task_id).await;
        await_run_started(&mut live_rx, &fake, &tid).await;
        assert!(fake.crash(&tid, "upstream timeout 504"));
        await_settled(&svc, &task_id).await;
        assert_eq!(state(&svc, &task_id).consecutive_failures, expected);
    }
    drop(svc);

    // Restart preserves streak; non-completion edits do not reset it.
    let svc = persistent_service(db_dir.path(), &now);
    svc.update_task(UpdateTaskRequest {
        id: task_id.clone(),
        title: Some("Health Watch v2".to_owned()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(state(&svc, &task_id).consecutive_failures, 2);

    // Next firing injects the concise prior-failure summary into the prompt.
    fire_next(&svc, &host, &now, &task_id).await;
    await_run_started(&mut live_rx, &fake, &tid).await;
    let inputs = fake.turn_inputs(&tid);
    let injected = &inputs
        .last()
        .and_then(|turn| turn.first())
        .expect("prompt sent to engine")
        .text;
    assert!(injected.starts_with("Check service health"), "{injected}");
    assert!(injected.contains("<prior-failure-summary-"), "{injected}");
    assert!(
        injected.contains("Consecutive failures: 2/10"),
        "{injected}"
    );
    assert!(injected.contains("upstream timeout 504"), "{injected}");

    // Eligible completion resets the failure streak to 0.
    assert!(fake.finish_turn(&tid, "All healthy now"));
    await_settled(&svc, &task_id).await;
    assert_eq!(state(&svc, &task_id).consecutive_failures, 0);

    // Next failure starts streak at 1; cancelled and duplicate settlements keep streak at 1.
    fire_next(&svc, &host, &now, &task_id).await;
    await_run_started(&mut live_rx, &fake, &tid).await;
    assert!(fake.crash(&tid, "transient error"));
    await_settled(&svc, &task_id).await;
    assert_eq!(state(&svc, &task_id).consecutive_failures, 1);

    {
        let mut store = svc.store().lock().unwrap();
        let ts = now.load(Ordering::SeqCst) + 500;
        let running = LastRunRecord {
            firing_id: "fire_cancelled".to_owned(),
            run_id: None,
            thread_id: Some(tid.as_str().to_owned()),
            status: "running".to_owned(),
            dispatch_status: "accepted".to_owned(),
            requested_at: format_rfc3339_ms(ts),
            dispatched_at: Some(format_rfc3339_ms(ts)),
            completed_at: None,
            error: None,
            notification_suppressed: None,
            nothing_to_do: None,
        };
        store
            .record_dispatch_started(&task_id, ts, None, running)
            .unwrap();
        for (offset, err, counts_as_failure) in
            [(500, "cancelled", false), (600, "duplicate", true)]
        {
            store
                .record_run_settled(
                    &task_id,
                    "fire_cancelled",
                    None,
                    RunSettlement {
                        succeeded: false,
                        nothing_to_do: false,
                        finished_at_ms: ts + offset,
                        error: Some(err.into()),
                        notification_suppressed: Some(true),
                        counts_as_failure,
                    },
                )
                .unwrap();
        }
    }
    assert_eq!(state(&svc, &task_id).consecutive_failures, 1);

    // Quiet check (`gate_script` exit 1 -> gate_skipped) resets streak to 0.
    svc.update_task(UpdateTaskRequest {
        id: task_id.clone(),
        gate_script: Some(Some("exit 1".to_owned())),
        ..Default::default()
    })
    .unwrap();
    fire_next(&svc, &host, &now, &task_id).await;
    assert_eq!(state(&svc, &task_id).consecutive_failures, 0);

    host.shutdown().await;
}

#[tokio::test]
async fn overrun_policy_skip_next_run_and_coalesce_one_handle_overlaps_and_persist_across_restart()
{
    let (_dir, host, fake) = open_test_host(false).await;
    let db_dir = tempfile::tempdir().unwrap();
    let tid_skip = start_user_thread(&host, "overrun-skip").await;
    let tid_coal = start_user_thread(&host, "overrun-coal").await;
    let mut skip_rx = host.watch(&tid_skip).0;
    let mut coal_rx = host.watch(&tid_coal).0;
    let now = Arc::new(AtomicI64::new(BASE_MS));
    let svc = persistent_service(db_dir.path(), &now);

    let skip_id = svc
        .create_task(interval_req(
            "Skip Overlap",
            "Run skip check",
            Some(tid_skip.as_str()),
            MIN_MS as u64,
        ))
        .unwrap()
        .scheduled_task_id;
    let coal_id = svc
        .create_task(interval_req(
            "Coalesce Overlap",
            "Run coalesce check",
            Some(tid_coal.as_str()),
            MIN_MS as u64,
        ))
        .unwrap()
        .scheduled_task_id;
    assert_eq!(
        state(&svc, &skip_id).overrun_policy,
        OverrunPolicy::SkipNextRun
    );
    let updated_coal = svc
        .set_overrun_policy(&coal_id, None, OverrunPolicy::CoalesceOne)
        .unwrap();
    assert_eq!(
        updated_coal.overrun_policy,
        Some(OverrunPolicy::CoalesceOne)
    );

    // Reopen SQLite to confirm persisted overrun_policy survives restart.
    drop(svc);
    let svc = persistent_service(db_dir.path(), &now);
    assert_eq!(
        state(&svc, &coal_id).overrun_policy,
        OverrunPolicy::CoalesceOne
    );

    // Start both routines at T+1m (in flight; auto_finish = false).
    let t1 = BASE_MS + MIN_MS;
    now.store(t1, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, t1).await, 2);
    await_run_started(&mut skip_rx, &fake, &tid_skip).await;
    await_run_started(&mut coal_rx, &fake, &tid_coal).await;
    assert_eq!(fake.turn_inputs(&tid_skip).len(), 1);
    assert_eq!(fake.turn_inputs(&tid_coal).len(), 1);

    // Two overlapping ticks while both runs remain in flight.
    for tick in [t1 + MIN_MS, t1 + 2 * MIN_MS] {
        now.store(tick, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, tick).await, 2);
    }
    assert_eq!(fake.turn_inputs(&tid_skip).len(), 1);
    assert_eq!(fake.turn_inputs(&tid_coal).len(), 1);

    let skip_state = state(&svc, &skip_id);
    assert_eq!(skip_state.skipped_overrun_count, 2);
    assert_eq!(skip_state.consecutive_failures, 0);
    let skip_rec = skip_state.last_overrun_skip.expect("skip telemetry");
    assert_eq!(skip_rec.policy, OverrunPolicy::SkipNextRun);
    assert_eq!(skip_rec.reason, "in_flight_run_active");
    assert!(skip_rec.active_firing_id.is_some());

    let coal_state = state(&svc, &coal_id);
    assert!(coal_state.coalesced_pending_at_ms.is_some());
    assert_eq!(coal_state.skipped_overrun_count, 1);
    let coal_rec = coal_state
        .last_overrun_skip
        .expect("second overlap skipped");
    assert_eq!(coal_rec.policy, OverrunPolicy::CoalesceOne);
    assert_eq!(coal_rec.reason, "coalesce_one_slot_occupied");

    // Finish both in-flight runs at T+3m10s (before the regular T+4m slot).
    let settle_at = t1 + 2 * MIN_MS + 10_000;
    now.store(settle_at, Ordering::SeqCst);
    assert!(fake.finish_turn(&tid_skip, "done skip 1"));
    assert!(fake.finish_turn(&tid_coal, "done coal 1"));
    await_settled(&svc, &skip_id).await;
    await_settled(&svc, &coal_id).await;

    assert!(due_ms(&svc, &skip_id) > settle_at);
    assert_eq!(due_ms(&svc, &coal_id), settle_at);
    assert_eq!(state(&svc, &coal_id).coalesced_pending_at_ms, None);

    // Firing at `settle_at` dispatches ONLY the single coalesced catch-up run.
    assert_eq!(svc.fire_due_for_test(&host, settle_at).await, 1);
    await_run_started(&mut coal_rx, &fake, &tid_coal).await;
    assert_eq!(fake.turn_inputs(&tid_skip).len(), 1);
    assert_eq!(fake.turn_inputs(&tid_coal).len(), 2);
    assert!(fake.finish_turn(&tid_coal, "done coal catchup"));
    await_settled(&svc, &coal_id).await;
    assert_eq!(svc.fire_due_for_test(&host, settle_at).await, 0);

    // Telemetry persists and a crash-stranded coalesced slot promotes on restart.
    {
        let mut store = svc.store().lock().unwrap();
        let _ = store
            .record_overrun(
                &coal_id,
                settle_at + 1000,
                Some(settle_at + 1000),
                None,
                true,
            )
            .unwrap();
    }
    drop(svc);
    let restart_at = settle_at + 2000;
    now.store(restart_at, Ordering::SeqCst);
    let svc = persistent_service(db_dir.path(), &now);
    assert_eq!(state(&svc, &skip_id).skipped_overrun_count, 2);
    assert_eq!(state(&svc, &coal_id).skipped_overrun_count, 1);
    assert_eq!(state(&svc, &coal_id).coalesced_pending_at_ms, None);
    assert_eq!(due_ms(&svc, &coal_id), restart_at);

    host.shutdown().await;
}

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
    // It can take days until a person answers, and that is no fault of the routine.
    for _ in 0..=FAILURE_STREAK_AUTO_DISABLE_THRESHOLD {
        let due = routines.iter().filter_map(|id| task(id).next_run_at_ms);
        let fired = tasks.fire_due_for_test(&host, due.max().unwrap()).await;
        assert_eq!(fired, routines.len());
    }
    for id in routines.iter().chain([&hook]) {
        let task = task(id);
        let why = task.last_run.unwrap().error.unwrap();
        assert!(why.contains("macOS asks"), "{}: {why}", task.title);
        assert_eq!(task.recent_runs.len(), 1, "{} fails once", task.title);
        assert_eq!(state(tasks, id).consecutive_failures, 0, "{}", task.title);
        assert!(task.enabled, "{}", task.title);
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
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), start)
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
