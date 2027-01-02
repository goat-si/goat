use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use goat2_contracts::{BotRole, LogEvent, ThreadId};
use goat2_host_ports::scheduled_tasks::{
    CreateTaskRequest, DISABLED_OWNER_NOTICE_INTERVAL_MS, FAILURE_STREAK_AUTO_DISABLE_THRESHOLD,
    LastRunStatus, OverrunPolicy, RunSettlement, ScheduleClock, ScheduledTaskService,
    StoredNotificationPolicy, StoredSchedule, UpdateTaskRequest,
};

use crate::api::ThreadLive;
use crate::core::Host;
use crate::engine::fake::FakeEngine;
use crate::runner::ServiceRunnerTestExt as _;
use crate::tests::{open_test_host, start_user_thread};

const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MIN_MS;
const BASE_MS: i64 = 1_796_153_400_000;

fn persistent_service(
    dir: &Path,
    now: &Arc<AtomicI64>,
) -> Arc<ScheduledTaskService> {
    let read = Arc::clone(now);
    let clock: ScheduleClock = Arc::new(move || read.load(Ordering::SeqCst));
    ScheduledTaskService::open(dir, Some(clock)).unwrap()
}

fn interval_req(title: &str, prompt: &str, bound: Option<&str>, every_ms: u64) -> CreateTaskRequest {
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
    if fake.active_turn(tid).is_some() {
        return;
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match live_rx.recv().await {
                Ok(ThreadLive::Line(line)) if matches!(line.event, LogEvent::RunStarted(_)) => {
                    if fake.active_turn(tid).is_some() {
                        return;
                    }
                }
                Ok(_) => {
                    if fake.active_turn(tid).is_some() {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if fake.active_turn(tid).is_some() {
                        return;
                    }
                }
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
async fn failure_streak_persists_across_restart_auto_disables_at_ten_and_throttles_daily_owner_notices() {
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
        let due = svc.get_task(&task_id).unwrap().unwrap().next_run_at_ms.unwrap();
        now.store(due, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
        let state = svc.resilience_state(&task_id).unwrap().unwrap();
        assert_eq!(state.consecutive_failures, expected);
        assert!(svc.get_task(&task_id).unwrap().unwrap().enabled);
    }
    drop(svc);

    let svc = persistent_service(db_dir.path(), &now);
    assert_eq!(
        svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
        6
    );

    for expected in 7..=FAILURE_STREAK_AUTO_DISABLE_THRESHOLD {
        let due = svc.get_task(&task_id).unwrap().unwrap().next_run_at_ms.unwrap();
        now.store(due, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
        let state = svc.resilience_state(&task_id).unwrap().unwrap();
        assert_eq!(state.consecutive_failures, expected);
    }

    let disabled_task = svc.get_task(&task_id).unwrap().unwrap();
    assert!(!disabled_task.enabled);
    assert_eq!(disabled_task.next_run_at_ms, None);
    let state = svc.resilience_state(&task_id).unwrap().unwrap();
    assert_eq!(state.consecutive_failures, FAILURE_STREAK_AUTO_DISABLE_THRESHOLD);
    assert!(state.auto_disabled_at_ms.is_some());
    assert!(state.last_failure_notice_at_ms.is_some());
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
async fn prior_failure_summary_injects_into_next_prompt_and_resets_only_on_completion_or_quiet_check() {
    let (dir, host, fake) = open_test_host(false).await;
    let db_dir = tempfile::tempdir().unwrap();
    let tid = start_user_thread(&host, "prior-fail").await;
    let mut live_rx = host.watch(&tid).0;
    let now = Arc::new(AtomicI64::new(BASE_MS));
    let svc = persistent_service(db_dir.path(), &now);

    let mut req = interval_req("Health Watch", "Check service health", Some(tid.as_str()), (10 * MIN_MS) as u64);
    req.creator_runtime_mode = Some(goat2_contracts::RuntimeMode::FullAccess);
    req.creator_cwd = Some(dir.path().display().to_string());
    let task_id = svc.create_task(req).unwrap().scheduled_task_id;

    // Two engine failures persist across SQLite reopen.
    for expected in 1..=2_u32 {
        let due = svc.get_task(&task_id).unwrap().unwrap().next_run_at_ms.unwrap();
        now.store(due, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
        await_run_started(&mut live_rx, &fake, &tid).await;
        assert!(fake.crash(&tid, "upstream timeout 504"));
        await_settled(&svc, &task_id).await;
        assert_eq!(
            svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
            expected
        );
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
    assert_eq!(
        svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
        2
    );

    // Next firing injects the concise prior-failure summary into the prompt.
    let due = svc.get_task(&task_id).unwrap().unwrap().next_run_at_ms.unwrap();
    now.store(due, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
    await_run_started(&mut live_rx, &fake, &tid).await;
    let inputs = fake.turn_inputs(&tid);
    let injected = &inputs
        .last()
        .and_then(|turn| turn.first())
        .expect("prompt sent to engine")
        .text;
    assert!(injected.starts_with("Check service health"), "{injected}");
    assert!(injected.contains("<prior-failure-summary-"), "{injected}");
    assert!(injected.contains("Consecutive failures: 2/10"), "{injected}");
    assert!(injected.contains("upstream timeout 504"), "{injected}");

    // Eligible completion resets the failure streak to 0.
    assert!(fake.finish_turn(&tid, "All healthy now"));
    await_settled(&svc, &task_id).await;
    assert_eq!(
        svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
        0
    );

    // Next failure starts streak at 1; a 0-token quiet gate check resets it to 0.
    let due = svc.get_task(&task_id).unwrap().unwrap().next_run_at_ms.unwrap();
    now.store(due, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
    await_run_started(&mut live_rx, &fake, &tid).await;
    assert!(fake.crash(&tid, "transient error"));
    await_settled(&svc, &task_id).await;
    assert_eq!(
        svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
        1
    );

    // Non-failure settlement (cancelled/stopped) and duplicate settlement keep streak at 1.
    {
        let mut store = svc.store().lock().unwrap();
        let ts = now.load(Ordering::SeqCst) + 500;
        let running = goat2_host_ports::scheduled_tasks::LastRunRecord {
            firing_id: "fire_cancelled".to_owned(),
            run_id: None,
            thread_id: Some(tid.as_str().to_owned()),
            status: "running".to_owned(),
            dispatch_status: "accepted".to_owned(),
            requested_at: goat2_host_ports::scheduled_tasks::format_rfc3339_ms(ts),
            dispatched_at: Some(goat2_host_ports::scheduled_tasks::format_rfc3339_ms(ts)),
            completed_at: None,
            error: None,
            notification_suppressed: None,
            nothing_to_do: None,
        };
        store
            .record_dispatch_started(&task_id, ts, None, running)
            .unwrap();
        store
            .record_run_settled(
                &task_id,
                "fire_cancelled",
                None,
                RunSettlement {
                    succeeded: false,
                    nothing_to_do: false,
                    finished_at_ms: ts + 500,
                    error: Some("cancelled".into()),
                    notification_suppressed: Some(true),
                    counts_as_failure: false,
                },
            )
            .unwrap();
        // Duplicate settlement for an already-settled firing must be idempotent.
        store
            .record_run_settled(
                &task_id,
                "fire_cancelled",
                None,
                RunSettlement {
                    succeeded: false,
                    nothing_to_do: false,
                    finished_at_ms: ts + 600,
                    error: Some("duplicate".into()),
                    notification_suppressed: Some(true),
                    counts_as_failure: true,
                },
            )
            .unwrap();
    }
    assert_eq!(
        svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
        1
    );

    // Quiet check (`gate_script` exit 1 -> gate_skipped) resets streak to 0.
    svc.update_task(UpdateTaskRequest {
        id: task_id.clone(),
        gate_script: Some(Some("exit 1".to_owned())),
        ..Default::default()
    })
    .unwrap();
    let due = svc.get_task(&task_id).unwrap().unwrap().next_run_at_ms.unwrap();
    now.store(due, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
    assert_eq!(
        svc.resilience_state(&task_id).unwrap().unwrap().consecutive_failures,
        0
    );

    host.shutdown().await;
}

#[tokio::test]
async fn overrun_policy_skip_next_run_and_coalesce_one_handle_overlaps_and_persist_across_restart() {
    let (_dir, host, fake) = open_test_host(false).await;
    let db_dir = tempfile::tempdir().unwrap();
    let tid_skip = start_user_thread(&host, "overrun-skip").await;
    let tid_coal = start_user_thread(&host, "overrun-coal").await;
    let mut skip_rx = host.watch(&tid_skip).0;
    let mut coal_rx = host.watch(&tid_coal).0;
    let now = Arc::new(AtomicI64::new(BASE_MS));
    let svc = persistent_service(db_dir.path(), &now);

    // Periodic routines default to `skip_next_run`.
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
        svc.resilience_state(&skip_id).unwrap().unwrap().overrun_policy,
        OverrunPolicy::SkipNextRun
    );
    let updated_coal = svc
        .set_overrun_policy(&coal_id, None, OverrunPolicy::CoalesceOne)
        .unwrap();
    assert_eq!(updated_coal.overrun_policy, Some(OverrunPolicy::CoalesceOne));

    // Reopen SQLite to confirm persisted overrun_policy survives restart.
    drop(svc);
    let svc = persistent_service(db_dir.path(), &now);
    assert_eq!(
        svc.resilience_state(&coal_id).unwrap().unwrap().overrun_policy,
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

    // Neither routine admitted a second concurrent input while in flight.
    assert_eq!(fake.turn_inputs(&tid_skip).len(), 1);
    assert_eq!(fake.turn_inputs(&tid_coal).len(), 1);

    let skip_state = svc.resilience_state(&skip_id).unwrap().unwrap();
    assert_eq!(skip_state.skipped_overrun_count, 2);
    assert_eq!(skip_state.consecutive_failures, 0);
    let skip_rec = skip_state.last_overrun_skip.expect("skip telemetry recorded");
    assert_eq!(skip_rec.policy, OverrunPolicy::SkipNextRun);
    assert_eq!(skip_rec.reason, "in_flight_run_active");
    assert!(skip_rec.active_firing_id.is_some());

    let coal_state = svc.resilience_state(&coal_id).unwrap().unwrap();
    assert!(coal_state.coalesced_pending_at_ms.is_some());
    assert_eq!(coal_state.skipped_overrun_count, 1);
    let coal_rec = coal_state.last_overrun_skip.expect("second overlap skipped");
    assert_eq!(coal_rec.policy, OverrunPolicy::CoalesceOne);
    assert_eq!(coal_rec.reason, "coalesce_one_slot_occupied");

    // Finish both in-flight runs at T+3m10s (before the regular T+4m slot).
    let settle_at = t1 + 2 * MIN_MS + 10_000;
    now.store(settle_at, Ordering::SeqCst);
    assert!(fake.finish_turn(&tid_skip, "done skip 1"));
    assert!(fake.finish_turn(&tid_coal, "done coal 1"));
    await_settled(&svc, &skip_id).await;
    await_settled(&svc, &coal_id).await;

    // `skip_next_run` stays on its regular future slot; `coalesce_one` promotes one immediate run.
    let skip_next = svc.get_task(&skip_id).unwrap().unwrap().next_run_at_ms.unwrap();
    assert!(skip_next > settle_at);
    let coal_next = svc.get_task(&coal_id).unwrap().unwrap().next_run_at_ms.unwrap();
    assert_eq!(coal_next, settle_at);
    assert_eq!(
        svc.resilience_state(&coal_id).unwrap().unwrap().coalesced_pending_at_ms,
        None
    );

    // Firing at `settle_at` dispatches ONLY the single coalesced catch-up run.
    assert_eq!(svc.fire_due_for_test(&host, settle_at).await, 1);
    await_run_started(&mut coal_rx, &fake, &tid_coal).await;
    assert_eq!(fake.turn_inputs(&tid_skip).len(), 1);
    assert_eq!(fake.turn_inputs(&tid_coal).len(), 2);
    assert!(fake.finish_turn(&tid_coal, "done coal catchup"));
    await_settled(&svc, &coal_id).await;
    assert_eq!(svc.fire_due_for_test(&host, settle_at).await, 0);

    // Telemetry and policy persist after reopening SQLite; a coalesced slot left by a crash
    // mid-dispatch is promoted on restart rather than stranded.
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
    assert_eq!(
        svc.resilience_state(&skip_id).unwrap().unwrap().skipped_overrun_count,
        2
    );
    assert_eq!(
        svc.resilience_state(&coal_id).unwrap().unwrap().skipped_overrun_count,
        1
    );
    assert_eq!(
        svc.resilience_state(&coal_id).unwrap().unwrap().coalesced_pending_at_ms,
        None
    );
    assert_eq!(
        svc.get_task(&coal_id).unwrap().unwrap().next_run_at_ms,
        Some(restart_at)
    );

    host.shutdown().await;
}
