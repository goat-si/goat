//! Bug report 2026-12-18 (bot-host-noreply-harden): `[GOAT watchdog: SILENT_DEATH]` woke a bot for
//! every run of a worker that ended its turn on purpose to wait: a worker waiting on children it
//! started (its completion wake is held while they run, and only its newest run's wake is ever
//! sent), or one that sent a `progress` / `needs_input` report. Such a run is no silent death while
//! it waits, and a later run of the worker supersedes it. A run that ended without waiting keeps
//! its own watch (each_run_waits_for_its_own_report and the tests around it).

use super::*;

/// A pure ledger: a run marked waiting is not due before its time, and is superseded once its
/// worker has a later entry (a live run, or a later ended run watched in its place).
#[test]
fn a_run_that_ended_to_wait_is_not_due_and_a_later_run_supersedes_it() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "orchestrate", "t1", T0);
    l.ended(&thread("t1"), false, T0 + MIN);
    assert!(l.waiting(&thread("t1"), None, T0 + 30 * MIN));
    assert!(
        !l.waiting(&thread("t1"), None, T0 + 10 * MIN),
        "an earlier time does not move it back"
    );
    assert!(scan(&mut l, T0 + 3 * MIN).is_empty(), "waiting: not due");
    assert!(scan(&mut l, T0 + 29 * MIN).is_empty());
    // The worker went on (its children reported and woke it): the waiting run leaves at once.
    l.observe_worker(&bot("b"), "orchestrate", &thread("t1"), None, T0 + 29 * MIN);
    assert_eq!(
        l.entries
            .iter()
            .filter(|e| e.state == WorkState::Ended)
            .count(),
        0,
        "superseded"
    );
    assert!(scan(&mut l, T0 + 45 * MIN).is_empty());
    // Its next run waits again and then ends quietly too, before any tick saw it run: the
    // later ended run supersedes the earlier one, and only the newest is watched.
    l.ended(&thread("t1"), false, T0 + 2 * HOUR);
    l.waiting(&thread("t1"), None, T0 + 2 * HOUR + 5 * MIN);
    l.observe_worker(
        &bot("b"),
        "orchestrate",
        &thread("t1"),
        None,
        T0 + 2 * HOUR + MIN,
    );
    l.ended(&thread("t1"), false, T0 + 2 * HOUR + 2 * MIN);
    let alerts = scan(&mut l, T0 + 2 * HOUR + 4 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { ended_at_ms, .. }] if *ended_at_ms == T0 + 2 * HOUR + 2 * MIN),
        "only the newest, unmarked run is a silent death: {alerts:?}"
    );
}

/// A pure ledger: a waiting run whose worker never comes back is still reported once its wait
/// is over.
#[test]
fn a_waiting_run_whose_worker_never_goes_on_is_reported_when_the_wait_ends() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    l.ended(&thread("t1"), false, T0 + MIN);
    l.waiting(&thread("t1"), None, T0 + 20 * MIN);
    assert!(scan(&mut l, T0 + 20 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 20 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { ended_at_ms, .. }] if *ended_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    // Marking a run of another worker, or another run, changes nothing here.
    started(&mut l, "b", "w2", "t2", T0);
    l.ended(&thread("t2"), false, T0 + MIN);
    assert!(!l.waiting(&thread("t9"), None, T0 + HOUR));
    assert_eq!(scan(&mut l, T0 + 3 * MIN).len(), 1);
}

/// A thread launched by the bot that started a registered child of its own and ended its run to
/// wait for it: no silent death while the child is unreported, none when its next run reports.
#[tokio::test]
async fn a_launched_worker_waiting_on_its_own_child_is_no_silent_death() {
    use crate::api::OriginReportStatus::Completed;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (bot_thread, orchestrator) = launched(&host, "Orchestrate");
    let grandchild = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "Subtask".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: orchestrator.id.clone(),
                by_item_id: ItemId::new("item-subtask"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    host.append(
        &orchestrator.id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: grandchild.id.clone(),
            task: "Subtask".into(),
            by_item_id: ItemId::new("item-subtask"),
        })],
    )
    .unwrap();
    tick_ms().await;
    let run1 = running_since_now(&orchestrator, "run-1");
    watchdog::observe(&host, &run1, T0);
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Completed), T0 + MIN);
    let mut alerts = Vec::new();
    for at in [3, 10, 30, 60] {
        alerts.extend(watchdog::tick(&host, T0 + at * MIN));
    }
    assert!(alerts.is_empty(), "waiting on its child: {alerts:?}");

    // Its child reported and woke it: run 2 reports the result.
    host.append(
        &orchestrator.id,
        vec![LogEvent::ChildReported(ChildReported {
            child_thread_id: grandchild.id.clone(),
            child_run_id: Some(RunId::new("run-sub")),
            status: ChildResultStatus::Completed,
            summary: "done".into(),
            child_cursor: ThreadCursor {
                epoch: host.store().thread_epoch(&grandchild.id).unwrap(),
                seq: 1,
            },
        })],
    )
    .unwrap();
    tick_ms().await;
    let run2 = running_since_now(&orchestrator, "run-2");
    watchdog::observe(&host, &run2, T0 + 61 * MIN);
    tick_ms().await;
    child_report(&host, &bot_thread, &orchestrator.id, Completed, None).await;
    watchdog::observe(
        &host,
        &ended(&run2, LatestRunOutcome::Completed),
        T0 + 62 * MIN,
    );
    for at in [63, 70, 120] {
        alerts.extend(watchdog::tick(&host, T0 + at * MIN));
    }
    assert!(alerts.is_empty(), "{alerts:?}");
    assert!(
        work_ledger::with(&host, |l| l.entry_for_thread(&orchestrator.id).is_none()),
        "settled"
    );
    host.shutdown().await;
}

/// A launched worker that sent `progress` and ended its run is given the stall window from that
/// report before its silence is reported (it is still reported then).
#[tokio::test]
async fn a_launched_worker_that_reported_progress_gets_the_stall_window() {
    use crate::api::OriginReportStatus::Progress;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (bot_thread, waiter) = launched(&host, "Waiter");
    tick_ms().await;
    let card = running_since_now(&waiter, "run-w");
    // Real clock here: the report's time on the launcher's log is the real one.
    let now = chrono::Utc::now().timestamp_millis();
    tick_ms().await;
    watchdog::observe(&host, &card, now);
    child_report(&host, &bot_thread, &waiter.id, Progress, None).await;
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), now + MIN);
    assert!(
        watchdog::tick(&host, now + 3 * MIN).is_empty(),
        "said it waits: not silent yet"
    );
    assert!(watchdog::tick(&host, now + 15 * MIN).is_empty());
    let alerts = watchdog::tick(&host, now + 25 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &waiter.id),
        "{alerts:?}"
    );
    host.shutdown().await;
}
