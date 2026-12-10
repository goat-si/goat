use super::*;

#[tokio::test]
async fn a_held_cursor_waits_for_the_retry_and_a_reset_reconciles() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let head = work_ledger::with(&host, |l| l.card_cursor).unwrap();
    // A failed catch-up holds the cursor until a reconcile succeeds.
    work_ledger::with(&host, |l| l.catch_up_retry = true);
    watchdog::seen(&host, head + 50, now);
    assert_eq!(work_ledger::with(&host, |l| l.card_cursor), Some(head));
    watchdog::tick(&host, now + 1);
    work_ledger::with(&host, |l| {
        assert!(!l.catch_up_retry);
        assert!(l.card_cursor.is_some());
    });

    // A Reset from the cards forwarder makes the live supervisor reconcile. Only a reconcile
    // clears catch_up_retry (seen() never does; the tick is 30 s away), so the flag shows it.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let reconciled = |host: &Host| work_ledger::with(host, |l| !l.catch_up_retry);
    work_ledger::with(&host, |l| l.catch_up_retry = true);
    watchdog::start_supervisor(&host);
    while !reconciled(&host) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "start-up reconcile ran"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    work_ledger::with(&host, |l| l.catch_up_retry = true);
    let _ = host.cards_tx().send(crate::api::CardUpdate::Reset(
        goat2_contracts::ResetReason::EpochChanged,
    ));
    while !reconciled(&host) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reset reconciled"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    host.shutdown().await;
}

#[tokio::test]
async fn one_idle_card_hiding_a_stopped_run_and_a_whole_run_after_it() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let (b, _, card) = worker(&host, "Two runs");
    watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
    tick_ms().await;
    // While the forwarder fell behind: the person stopped run 1, then run 2 ran and failed
    // without a report. One idle card arrives for all of it.
    whole_run(
        &host,
        &card.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    whole_run(
        &host,
        &card.id,
        "run-2",
        finished("run-2", RunOutcome::Failed, false),
    );
    let idle = host.store().card(&card.id).unwrap();
    assert!(idle.active_run_id.is_none());
    watchdog::observe(&host, &idle, now + 1);
    work_ledger::with(&host, |l| {
        assert!(
            l.stopped_until(&b, "two runs", now + 1).is_some(),
            "run 1's stop kept"
        );
        let e = l.entry_for_thread(&card.id).expect("run 2 is watched");
        assert_eq!(e.state, WorkState::Ended);
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
        assert!(l.run_end_seen(&card.id, "run-1") && l.run_end_seen(&card.id, "run-2"));
    });
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &card.id),
        "{alerts:?}"
    );
    host.shutdown().await;
}

#[test]
fn a_run_whose_start_is_gone_is_bounded_by_the_run_before_it() {
    use watchdog::{RunEnd, fill_starts};
    let end = |id: &str, at: i64| RunEnd {
        run_id: id.into(),
        at_ms: at,
        started_at_ms: None,
        by_person: false,
        start_exact: false,
        usage_limited: false,
    };
    let mut ends = vec![end("r1", T0 + 10), end("r2", T0 + 20), end("r3", T0 + 30)];
    let starts = std::collections::HashMap::from([("r2".to_owned(), T0 + 15)]);
    fill_starts(&mut ends, &starts, T0);
    let got: Vec<Option<i64>> = ends.iter().map(|e| e.started_at_ms).collect();
    // r1: no start, nothing before it -> the window; r2: its own; r3: the end of r2.
    assert_eq!(got, [Some(T0), Some(T0 + 15), Some(T0 + 20)]);
}

#[test]
fn only_a_known_start_lets_a_timed_report_count() {
    use watchdog::{RunEnd, fill_starts};
    let mut ends = vec![RunEnd {
        run_id: "r1".into(),
        at_ms: T0 + 10,
        started_at_ms: None,
        by_person: false,
        start_exact: false,
        usage_limited: false,
    }];
    fill_starts(&mut ends, &std::collections::HashMap::new(), T0);
    assert!(!ends[0].start_exact, "inferred");
    fill_starts(
        &mut ends,
        &std::collections::HashMap::from([("r1".to_owned(), T0 + 1)]),
        T0,
    );
    assert!(ends[0].start_exact);
}

#[tokio::test]
async fn an_inferred_start_takes_only_the_run_id_wake_as_the_report() {
    use crate::api::OriginReportStatus::Completed;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (bot_thread, card) = launched(&host, "Uncertain");
    child_report(&host, &bot_thread, &card.id, Completed, None).await;
    child_report(&host, &bot_thread, &card.id, Completed, Some("run-x")).await;
    let reports: Vec<goat2_contracts::InputAccepted> = host
        .store()
        .read_after(&bot_thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(a)
                if matches!(&a.from, InputSource::Child { thread_id } if thread_id == &card.id) =>
            {
                Some(a)
            }
            _ => None,
        })
        .collect();
    let [agent, wake] = &reports[..] else {
        panic!("two reports: {reports:?}");
    };
    let watch = |run: &str, exact: bool| work_ledger::RunWatch {
        run_id: run.into(),
        started_at_ms: Some(T0),
        start_exact: exact,
        until_ms: None,
    };
    assert!(watchdog::is_final_report(
        agent,
        Some(&watch("run-x", true)),
        Some(T0)
    ));
    assert!(
        !watchdog::is_final_report(agent, Some(&watch("run-x", false)), Some(T0)),
        "a timed report is not tied to a run whose start is a guess"
    );
    assert!(watchdog::is_final_report(
        wake,
        Some(&watch("run-x", false)),
        Some(T0)
    ));
    assert!(!watchdog::is_final_report(
        wake,
        Some(&watch("run-y", true)),
        Some(T0)
    ));
    // A report written once the worker's next run had started is that run's.
    let mut bounded = watch("run-x", true);
    bounded.until_ms = Some(T0 + 10);
    assert!(watchdog::is_final_report(
        agent,
        Some(&bounded),
        Some(T0 + 9)
    ));
    assert!(!watchdog::is_final_report(
        agent,
        Some(&bounded),
        Some(T0 + 10)
    ));
    assert!(
        watchdog::is_final_report(wake, Some(&bounded), Some(T0 + 99)),
        "run-id wake"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_failed_log_read_decides_nothing_until_a_retry_reads_it() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let cursor = work_ledger::with(&host, |l| l.card_cursor);
    let (b, _, card) = worker(&host, "Flaky disk");
    watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
    tick_ms().await;
    whole_run(
        &host,
        &card.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    whole_run(
        &host,
        &card.id,
        "run-2",
        finished("run-2", RunOutcome::Failed, false),
    );
    let idle = host.store().card(&card.id).unwrap();
    watchdog::FAIL_LOG_READS
        .lock()
        .unwrap()
        .insert(card.id.clone());
    let untouched = |host: &Host| {
        work_ledger::with(host, |l| {
            let e = l.entry_for_thread(&card.id).expect("still tracked");
            assert_eq!(e.state, WorkState::Running);
            assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-1"));
            assert!(!l.run_end_seen(&card.id, "run-1"));
            assert!(l.stopped_until(&b, "flaky disk", now + 1).is_none());
            assert!(l.catch_up_retry);
        });
    };
    // The live card, then a reconcile and a tick's retry: all fail to read, nothing decided.
    watchdog::observe(&host, &idle, now + 1);
    untouched(&host);
    watchdog::reconcile(&host, now + 2);
    untouched(&host);
    watchdog::tick(&host, now + 3);
    untouched(&host);
    assert_eq!(
        work_ledger::with(&host, |l| l.card_cursor),
        cursor,
        "cursor held"
    );
    // The log reads again: the next tick's retry replays both runs.
    watchdog::FAIL_LOG_READS.lock().unwrap().remove(&card.id);
    watchdog::tick(&host, now + 4);
    work_ledger::with(&host, |l| {
        assert!(!l.catch_up_retry);
        assert!(
            l.stopped_until(&b, "flaky disk", now + 4).is_some(),
            "run 1's stop"
        );
        let e = l.entry_for_thread(&card.id).expect("run 2 watched");
        assert_eq!(e.state, WorkState::Ended);
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
    });
    host.shutdown().await;
}

#[tokio::test]
async fn a_stopped_run_behind_an_ended_runs_idle_card_is_kept_live_and_on_reconcile() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let mut cards = Vec::new();
    for title in ["Live path", "Reconcile path"] {
        let (b, _, card) = worker(&host, title);
        watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
        tick_ms().await;
        // Run 1 ends without a report: watched as Ended during its grace.
        whole_run(
            &host,
            &card.id,
            "run-1",
            finished("run-1", RunOutcome::Failed, false),
        );
        watchdog::observe(&host, &host.store().card(&card.id).unwrap(), now + 1);
        let state = work_ledger::with(&host, |l| l.entry_for_thread(&card.id).map(|e| e.state));
        assert_eq!(state, Some(WorkState::Ended));
        // Inside the grace and a forwarder gap: run 2 starts and the person stops it.
        whole_run(
            &host,
            &card.id,
            "run-2",
            finished("run-2", RunOutcome::Interrupted, true),
        );
        cards.push((b, card));
    }
    let (b, live) = &cards[0];
    watchdog::observe(&host, &host.store().card(&live.id).unwrap(), now + 2);
    let (_, rec) = &cards[1];
    watchdog::reconcile(&host, now + 2);
    work_ledger::with(&host, |l| {
        for (key, card) in [("live path", live), ("reconcile path", rec)] {
            assert!(
                l.stopped_until(b, key, now + 2).is_some(),
                "{key}: run 2's stop"
            );
            assert!(l.run_end_seen(&card.id, "run-2"));
            let e = l.entry_for_thread(&card.id).expect("run 1 still waits");
            assert_eq!(e.state, WorkState::Ended);
        }
    });
    // Run 1's missing report is still reported.
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    assert_eq!(
        alerts
            .iter()
            .filter(|a| matches!(a, WatchdogAlert::SilentDeath { .. }))
            .count(),
        2,
        "{alerts:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn each_run_waits_for_its_own_report() {
    use crate::api::OriginReportStatus::Completed;
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let pending = |host: &Host, t: &ThreadId| {
        work_ledger::with(host, |l| {
            let mut runs: Vec<String> = l
                .entries
                .iter()
                .filter(|e| e.thread_id.as_ref() == Some(t) && e.state == WorkState::Ended)
                .filter_map(|e| e.run.as_ref().map(|r| r.run_id.clone()))
                .collect();
            runs.sort();
            runs
        })
    };
    // Two launched workers; run 1 of each ends without a report (watched during its grace).
    let (bot_thread, a) = launched(&host, "Reported later");
    let (_, b) = launched(&host, "Never reported");
    for card in [&a, &b] {
        watchdog::observe(&host, &running_since_now(card, "run-1"), now);
        tick_ms().await;
        whole_run(
            &host,
            &card.id,
            "run-1",
            finished("run-1", RunOutcome::Completed, false),
        );
        watchdog::observe(&host, &host.store().card(&card.id).unwrap(), now + 1);
        assert_eq!(pending(&host, &card.id), ["run-1"]);
        tick_ms().await;
    }
    // Inside the grace and a forwarder gap: A's run 2 runs and reports; B's run 2 runs and
    // does not. One idle card each.
    started_line(&host, &a.id, "run-2");
    child_report(&host, &bot_thread, &a.id, Completed, None).await;
    host.append(
        &a.id,
        vec![LogEvent::RunFinished(finished(
            "run-2",
            RunOutcome::Completed,
            false,
        ))],
    )
    .unwrap();
    whole_run(
        &host,
        &b.id,
        "run-2",
        finished("run-2", RunOutcome::Completed, false),
    );
    for card in [&a, &b] {
        watchdog::observe(&host, &host.store().card(&card.id).unwrap(), now + 2);
    }
    assert_eq!(
        pending(&host, &a.id),
        ["run-1"],
        "run 2's report is not run 1's"
    );
    assert_eq!(pending(&host, &b.id), ["run-1", "run-2"]);
    // A late report for B now: it is run 2's (written after run 2 started), not run 1's.
    child_report(&host, &bot_thread, &b.id, Completed, None).await;
    assert!(
        watchdog::tick(&host, now + 3).is_empty(),
        "inside the grace"
    );
    assert_eq!(pending(&host, &b.id), ["run-1"]);
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    let mut dead: Vec<ThreadId> = alerts
        .iter()
        .filter_map(|a| match a {
            WatchdogAlert::SilentDeath { thread_id, .. } => Some(thread_id.clone()),
            _ => None,
        })
        .collect();
    dead.sort();
    let mut want = vec![a.id.clone(), b.id.clone()];
    want.sort();
    assert_eq!(dead, want, "both run 1s: {alerts:?}");
    host.shutdown().await;
}

/// Blocker 1: a registered worker's run is settled by the `child.reported` line of that run
/// (`childRunId`), never by its absence from the bot's unreported list.
#[tokio::test]
async fn a_registered_workers_run_is_settled_only_by_its_own_child_reported_line() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();

    // Run 1 reports; run 2 does not. Run 1's line must not settle run 2.
    let (_, bot_thread, stale) = worker(&host, "Stale report");
    let run1 = running_since_now(&stale, "run-1");
    watchdog::observe(&host, &run1, now);
    child_reported(&host, &bot_thread, &stale.id, Some("run-1"));
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Completed), now + 1);
    assert!(
        work_ledger::with(&host, |l| l.entry_for_thread(&stale.id).is_none()),
        "run 1 reported: done"
    );
    tick_ms().await;
    let run2 = running_since_now(&stale, "run-2");
    watchdog::observe(&host, &run2, now + 2);
    watchdog::observe(&host, &ended(&run2, LatestRunOutcome::Completed), now + 3);
    assert_eq!(
        pending_runs(&host, &stale.id),
        ["run-2"],
        "run 1's report is not run 2's"
    );

    // And the other way: run 2's line settles run 2 and leaves run 1 waiting.
    let (_, _, vice) = worker(&host, "Vice versa");
    let run1 = running_since_now(&vice, "run-1");
    watchdog::observe(&host, &run1, now);
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Failed), now + 1);
    assert_eq!(pending_runs(&host, &vice.id), ["run-1"]);
    tick_ms().await;
    let run2 = running_since_now(&vice, "run-2");
    watchdog::observe(&host, &run2, now + 2);
    child_reported(&host, &bot_thread, &vice.id, Some("run-2"));
    watchdog::observe(&host, &ended(&run2, LatestRunOutcome::Completed), now + 3);
    assert!(
        watchdog::tick(&host, now + 4).is_empty(),
        "inside the grace"
    );
    assert_eq!(
        pending_runs(&host, &vice.id),
        ["run-1"],
        "run 2's report is not run 1's"
    );

    // The exact run's line settles its pending run, also when it lands inside the grace.
    let (_, _, exact) = worker(&host, "Exact report");
    let run1 = running_since_now(&exact, "run-1");
    watchdog::observe(&host, &run1, now);
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Completed), now + 1);
    assert_eq!(pending_runs(&host, &exact.id), ["run-1"]);
    child_reported(&host, &bot_thread, &exact.id, Some("run-1"));
    assert!(watchdog::tick(&host, now + 4).is_empty());
    assert!(pending_runs(&host, &exact.id).is_empty(), "settled");

    let alerts = watchdog::tick(&host, now + 3 * MIN);
    let mut want = vec![stale.id.clone(), vice.id.clone()];
    want.sort();
    assert_eq!(silent_deaths(&alerts), want, "{alerts:?}");
    host.shutdown().await;
}

/// Blocker 2: a catch-up judges every unreported run of the gap, each bounded by the next
/// run's start; a newer run (ended and reported, or running now) does not hide an older one.
#[tokio::test]
async fn catch_up_judges_each_unreported_run_of_a_gap() {
    use crate::api::OriginReportStatus::Completed;
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);

    // Unseen: run 1 dies unreported, run 2 runs and reports. One idle card.
    let (bot_thread, idle) = launched(&host, "Idle gap");
    whole_run(
        &host,
        &idle.id,
        "run-1",
        finished("run-1", RunOutcome::Failed, false),
    );
    tick_ms().await;
    whole_run(
        &host,
        &idle.id,
        "run-2",
        finished("run-2", RunOutcome::Completed, false),
    );
    child_report(&host, &bot_thread, &idle.id, Completed, Some("run-2")).await;
    watchdog::observe(&host, &host.store().card(&idle.id).unwrap(), now + 1);
    assert_eq!(
        pending_runs(&host, &idle.id),
        ["run-1"],
        "run 2's report does not hide run 1"
    );

    // A tracked worker: run 1 dies unreported and run 2 is running when its card arrives.
    let (_, busy) = launched(&host, "Active gap");
    watchdog::observe(&host, &running_since_now(&busy, "run-1"), now);
    tick_ms().await;
    whole_run(
        &host,
        &busy.id,
        "run-1",
        finished("run-1", RunOutcome::Failed, false),
    );
    tick_ms().await;
    started_line(&host, &busy.id, "run-2");
    watchdog::observe(&host, &running_since_now(&busy, "run-2"), now + 1);
    assert_eq!(
        pending_runs(&host, &busy.id),
        ["run-1"],
        "the running run 2 does not hide run 1"
    );
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&busy.id).expect("run 2 holds the lane");
        assert_eq!(e.state, WorkState::Running);
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
    });

    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    let mut want = vec![idle.id.clone(), busy.id.clone()];
    want.sort();
    assert_eq!(silent_deaths(&alerts), want, "{alerts:?}");
    host.shutdown().await;
}

/// Blocker 3: with the switch on, a bot's production `task.create` goes through its work ledger
/// (lanes held and freed, maxLanes FIFO, JOINED_NOTE, STOPPED_AGAIN, fan-out pause, keyed
/// retries); with it off nothing changes.
#[tokio::test]
async fn a_bots_task_create_goes_through_its_work_ledger_only_with_the_switch() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let bot_thread = main.session_thread_id.clone();
    let caller = bot_caller(&host, &bot_thread);
    let cwd = dir.path().display().to_string();
    let args = |title: &str, key: &str| -> crate::api::TaskCreateArgs {
        serde_json::from_value(serde_json::json!({
            "task": format!("do {title}"), "title": title, "cwd": cwd, "clientRequestId": key
        }))
        .unwrap()
    };
    let children = |host: &Host| {
        host.store()
            .cards()
            .iter()
            .filter(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == bot_thread))
            .count()
    };
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));

    // Switch off: the ledger is not involved, its lane limit is not enforced.
    for (title, key) in [("Off one", "off-1"), ("Off two", "off-2")] {
        let out = ok_value(host.task_create(&caller, args(title, key)).await);
        assert!(out["taskId"].is_string(), "{out}");
    }
    work_ledger::with(&host, |l| assert!(l.entries.is_empty()));

    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    // Start: the lane is held by the child.
    let first = ok_value(host.task_create(&caller, args("Lane A", "key-a")).await);
    let a = ThreadId::new(first["taskId"].as_str().expect("started"));
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&a).expect("bound to its child");
        assert_eq!(
            (e.state, e.work_key.as_str()),
            (WorkState::Running, "lane a")
        );
        assert_eq!(l.running(&b), 1);
    });
    // The child's cards from before its first run (created, task accepted) end nothing.
    let mut before_run = host.store().card(&a).unwrap();
    before_run.active_run_id = None;
    before_run.active_run_started_at = None;
    watchdog::observe(&host, &before_run, watchdog::now_ms());
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&a).map(|e| e.state),
            Some(WorkState::Running),
            "the lane stays held"
        );
    });
    // Past the stall window, a worker that accepted its task keeps its lane.
    watchdog::tick(&host, watchdog::now_ms() + 20 * MIN);
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&a).is_some()));
    // A keyed retry finds the same child and reserves nothing.
    let again = ok_value(host.task_create(&caller, args("Lane A", "key-a")).await);
    assert_eq!(again["taskId"], first["taskId"]);
    work_ledger::with(&host, |l| assert_eq!(l.entries.len(), 1));

    // Every lane busy: queued, nothing made; its retry gets the same answer.
    let made = children(&host);
    for _ in 0..2 {
        let queued = ok_value(host.task_create(&caller, args("Lane B", "key-b")).await);
        assert_eq!(queued["admission"], "QUEUED", "{queued}");
        assert_eq!(queued["position"], 1);
    }
    assert_eq!(children(&host), made);
    work_ledger::with(&host, |l| assert_eq!(l.queued(&b).len(), 1));

    // The same work under another call: JOINED_NOTE to the worker that runs it.
    let joined = ok_value(host.task_create(&caller, args("lane  A", "key-a2")).await);
    assert_eq!(joined["admission"], "JOINED_NOTE", "{joined}");
    assert_eq!(joined["existingThreadId"], a.as_str());
    assert_eq!(children(&host), made);

    // The person stops lane A: STOPPED_AGAIN for a day, and lane B gets the lane.
    work_ledger::stop(&host, &b, "Lane A", watchdog::now_ms()).unwrap();
    let stopped = host.task_create(&caller, args("Lane A", "key-a3")).await;
    assert_eq!(error_reason(stopped), "stopped_again");
    assert_eq!(children(&host), made);
    // The promoted piece starts on the bot's next call for it.
    let promoted = ok_value(host.task_create(&caller, args("Lane B", "key-b2")).await);
    let lane_b = ThreadId::new(promoted["taskId"].as_str().expect("started"));
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&lane_b).map(|e| e.state),
            Some(WorkState::Running)
        );
        assert!(l.queued(&b).is_empty());
        assert_eq!(l.running(&b), 1);
    });

    // A start that fails after its admission (the parent's child budget is full) frees its lane.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 2));
    let held: Vec<_> = std::iter::from_fn(|| host.test_reserve_child(&bot_thread)).collect();
    let refused = host.task_create(&caller, args("Lane C", "key-c")).await;
    assert_eq!(error_reason(refused), "child_budget");
    drop(held);
    work_ledger::with(&host, |l| {
        assert_eq!(l.running(&b), 1, "lane C's lane was freed");
        assert!(!l.entries.iter().any(|e| e.work_key == "lane c"));
    });

    // Runaway fan-out: automatic delegation is paused.
    work_ledger::with(&host, |l| l.config.fanout_limit = 1);
    let paused = host.task_create(&caller, args("Lane D", "key-d")).await;
    assert_eq!(error_reason(paused), "fanout_paused");
    assert!(!work_ledger::with(&host, |l| l
        .entries
        .iter()
        .any(|e| e.work_key == "lane d")));

    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[test]
fn a_retry_gets_its_first_decision_and_a_promoted_piece_is_claimed_once() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    let keyed = |key: &str, id: &str| WorkRequest {
        request_id: Some(id.into()),
        ..req("b", key, WorkOrigin::Bot)
    };
    assert!(matches!(
        l.request(keyed("one", "r1"), T0),
        Admission::Start { .. }
    ));
    // A retry of the in-flight start: Start again, nothing new reserved.
    assert!(matches!(
        l.request(keyed("one", "r1"), T0 + 1),
        Admission::Start { .. }
    ));
    assert_eq!(l.entries.len(), 1);
    // Another call for it while the start is under way joins it.
    assert_eq!(
        l.request(keyed("one", "r1b"), T0 + 2),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    assert_eq!(
        l.request(keyed("two", "r2"), T0 + 3),
        Admission::Queued { position: 1 }
    );
    assert_eq!(
        l.request(keyed("two", "r2"), T0 + 4),
        Admission::Queued { position: 1 },
        "a queued retry keeps its place"
    );
    assert_eq!(l.entries.len(), 2);
    // Its worker exists: a retry is told where it runs.
    assert!(l.bind_request(&bot("b"), "r1", &thread("t1"), T0 + 5));
    assert_eq!(
        l.request(keyed("one", "r1"), T0 + 6),
        Admission::JoinedNote {
            existing_thread_id: Some(thread("t1"))
        }
    );
    // The worker ends: "two" is promoted; one call claims it, the next joins it.
    let p = l.ended(&thread("t1"), true, T0 + 7).expect("promoted");
    assert_eq!(p.work_key, "two");
    assert!(matches!(
        l.request(keyed("two", "r3"), T0 + 8),
        Admission::Start { .. }
    ));
    assert_eq!(
        l.request(keyed("two", "r4"), T0 + 9),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    // A start that never produced its worker within the stall window is presumed lost.
    assert!(matches!(
        l.request(keyed("two", "r5"), T0 + 8 + l.config.stall_ms),
        Admission::Start { .. }
    ));
    // The lost start's late failure frees nothing it no longer holds.
    assert_eq!(l.abandon_request(&bot("b"), "r3", T0 + HOUR), None);
    assert_eq!(l.running(&bot("b")), 1);
    assert!(l.abandon_request(&bot("b"), "r5", T0 + HOUR).is_none());
    assert_eq!(l.running(&bot("b")), 0, "r5's lane freed");
}
