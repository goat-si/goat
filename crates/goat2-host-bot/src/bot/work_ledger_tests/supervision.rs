use super::*;

#[tokio::test]
async fn a_worker_that_dies_without_a_report_wakes_its_bot_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, bot_thread, card) = worker(&host, "Build Release");
    assert!(!watchdog::observe(&host, &running(&card), T0));
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&card.id).expect("tracked");
        assert_eq!(
            (e.bot_id.clone(), e.work_key.as_str()),
            (b.clone(), "build release")
        );
    });
    watchdog::observe(&host, &running(&card), T0 + MIN);
    // The run ends; the bot's log still lists the worker as unreported.
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + 2 * MIN);
    assert!(
        watchdog::tick(&host, T0 + 3 * MIN).is_empty(),
        "inside the grace"
    );
    let alerts = watchdog::tick(&host, T0 + 4 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &card.id)
    );
    watchdog::flush(&host, T0 + HOUR).await;
    let id = format!("bot-watchdog:silent:{}:{}", card.id, T0 + 2 * MIN);
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1
    );
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    watchdog::flush(&host, T0 + HOUR).await;
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1,
        "woken once"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_worker_whose_report_arrived_is_done_without_an_alert() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Docs");
    watchdog::observe(&host, &running(&card), T0);
    // The host's child.reported line takes the worker off the bot's unreported list.
    host.append(
        &bot_thread,
        vec![LogEvent::ChildReported(ChildReported {
            child_thread_id: card.id.clone(),
            child_run_id: Some(RunId::new("run-1")),
            status: ChildResultStatus::Completed,
            summary: "done".into(),
            child_cursor: ThreadCursor {
                epoch: host.store().thread_epoch(&card.id).unwrap(),
                seq: 1,
            },
        })],
    )
    .unwrap();
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + MIN);
    work_ledger::with(&host, |l| assert!(l.entries.is_empty(), "reported: done"));
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn a_person_stop_seen_on_the_card_blocks_the_work_for_a_day() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, bot_thread, card) = worker(&host, "Migrate DB");
    watchdog::observe(&host, &running(&card), T0);
    watchdog::observe(
        &host,
        &ended(&card, LatestRunOutcome::StoppedByPerson),
        T0 + MIN,
    );
    let blocked = work_ledger::with(&host, |l| l.stopped_until(&b, "migrate db", T0 + HOUR));
    assert_eq!(blocked, Some(T0 + MIN + 24 * HOUR));
    // The bot starts the same work again in a new worker: it is told, once.
    let (_, _, again) = worker(&host, "Migrate DB");
    assert!(watchdog::observe(&host, &running(&again), T0 + HOUR));
    assert!(!watchdog::observe(&host, &running(&again), T0 + HOUR + 1));
    // The repeat is advisory, so it stays supervised like any worker.
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&again.id).map(|e| e.state),
            Some(WorkState::Running)
        );
    });
    let alerts = watchdog::tick(&host, T0 + HOUR + 21 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), .. }] if t == &again.id),
        "{alerts:?}"
    );
    watchdog::flush(&host, T0 + HOUR).await;
    let id = format!("bot-work:stopped-again:{}", again.id);
    assert!(input_ids(&host, &bot_thread).contains(&id));
    host.shutdown().await;
}

#[tokio::test]
async fn an_ask_the_bot_left_unanswered_is_escalated_to_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Pick a vendor");
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new("req-1"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Decision,
        summary: "Which vendor?".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(&card.id, vec![LogEvent::RequestOpened(request.clone())])
        .unwrap();
    super::routing::test_opened(host.clone(), card.id.clone(), request.clone()).await;
    let item = super::decisions::item_id(&card.id, &request);
    assert!(super::routing::route(&host, &item).is_some_and(|r| r.escalation.is_none()));

    let live = running(&host.store().card(&card.id).unwrap());
    assert_eq!(live.open_asks, 1);
    watchdog::observe(&host, &live, T0);
    assert!(watchdog::tick(&host, T0 + 29 * MIN).is_empty());
    let alerts = watchdog::tick(&host, T0 + 30 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::OrphanedAsk { item_id, .. }] if item_id == &item)
    );
    watchdog::flush(&host, T0 + HOUR).await;
    let escalation = super::routing::route(&host, &item).and_then(|r| r.escalation);
    assert_eq!(escalation.map(|e| e.by), Some("GOAT watchdog".to_owned()));
    host.shutdown().await;
}

#[tokio::test]
async fn the_supervisor_follows_the_cards_stream() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let mut relay = host.cards_tx().subscribe();
    let (_, _, card) = worker(&host, "Watch me");
    // The store relays its own cards asynchronously: let the worker's newest real card pass
    // first, so a stale idle card cannot arrive after the synthetic ones below (bounded wait).
    let newest = host.store().card(&card.id).unwrap().card_seq;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let update = tokio::time::timeout_at(deadline, relay.recv())
            .await
            .expect("the worker's card is relayed")
            .expect("cards channel open");
        if let crate::api::CardUpdate::Changed(c) = update
            && c.id == card.id
            && c.card_seq >= newest
        {
            break;
        }
    }
    watchdog::start_supervisor(&host);
    let tracked = |state: Option<WorkState>| {
        let host = host.clone();
        let id = card.id.clone();
        async move {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let now = work_ledger::with(&host, |l| l.entry_for_thread(&id).map(|e| e.state));
                if now == state {
                    return true;
                }
                if tokio::time::Instant::now() > deadline {
                    return false;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    };
    let send = |c: ThreadCard| {
        let _ = host
            .cards_tx()
            .send(crate::api::CardUpdate::Changed(Arc::new(c)));
    };
    send(running(&card));
    assert!(
        tracked(Some(WorkState::Running)).await,
        "a running worker is tracked"
    );
    send(ended(&card, LatestRunOutcome::Failed));
    assert!(tracked(Some(WorkState::Ended)).await, "its end is seen");
    let _ = host.cards_tx().send(crate::api::CardUpdate::Removed {
        thread_id: card.id.clone(),
        card_seq: u64::MAX,
    });
    host.shutdown().await;
}

#[test]
fn a_person_stop_of_one_duplicate_keeps_the_other_and_frees_each_lane_once() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 2,
        ..WorkConfig::default()
    });
    l.observe_worker(&bot("b"), "dup", &thread("t1"), None, T0);
    l.observe_worker(&bot("b"), "dup", &thread("t2"), None, T0);
    assert_eq!(
        l.request(req("b", "q1", WorkOrigin::Bot), T0),
        Admission::Queued { position: 1 }
    );
    l.request(req("b", "q2", WorkOrigin::Bot), T0);
    l.request(req("b", "q3", WorkOrigin::Bot), T0);
    // The person stops t1: t2 keeps running and stays tracked; one lane, one promotion.
    let p = l.stop_by_person(&bot("b"), "dup", Some(&thread("t1")), T0 + 1);
    assert_eq!(
        p.iter().map(|p| p.work_key.as_str()).collect::<Vec<_>>(),
        ["q1"]
    );
    assert!(l.entry_for_thread(&thread("t2")).is_some());
    assert!(l.stopped_until(&bot("b"), "dup", T0 + 2).is_some());
    // Stopping the key frees every lane it held, each to the next in line.
    l.bind(&bot("b"), "q1", &thread("tq1"), T0 + 2);
    let p = l.stop_by_person(&bot("b"), "dup", None, T0 + 3);
    assert_eq!(
        p.iter().map(|p| p.work_key.as_str()).collect::<Vec<_>>(),
        ["q2"]
    );
}

#[tokio::test]
async fn a_notice_that_fails_is_kept_retried_with_backoff_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Flaky");
    watchdog::observe(&host, &running(&card), T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + MIN);
    assert_eq!(watchdog::tick(&host, T0 + 3 * MIN).len(), 1);
    let id = format!("bot-watchdog:silent:{}:{}", card.id, T0 + MIN);
    let calls = std::sync::atomic::AtomicU32::new(0);
    let fail = |_o: watchdog::Outgoing| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async { Err::<(), String>("bot thread busy".into()) }
    };
    // Ten failures in a row: never dropped, each retry later than the one before.
    let mut now = T0 + 3 * MIN;
    let mut last_due = now;
    for attempt in 1..=10_u32 {
        watchdog::flush_with(&host, now, fail).await;
        let (attempts, due) = work_ledger::with(&host, |l| {
            let o = l.outbox.iter().find(|o| o.id == id).expect("kept");
            (o.attempts, o.next_attempt_at_ms)
        });
        assert_eq!(attempts, attempt);
        assert!(due > last_due && due - now <= watchdog::RETRY_MAX_MS);
        // Not due yet: not tried.
        watchdog::flush_with(&host, due - 1, fail).await;
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            attempt,
            "tried only when due"
        );
        last_due = due;
        now = due;
    }
    host.shutdown().await;
    drop(host);

    let host = test_host(dir.path()).await;
    let kept = work_ledger::with(&host, |l| l.outbox.iter().any(|o| o.id == id));
    assert!(kept, "the outbox is on disk");
    watchdog::flush(&host, now).await;
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1
    );
    work_ledger::with(&host, |l| assert!(l.outbox.is_empty()));
    host.shutdown().await;
}

#[tokio::test]
async fn an_escalation_that_cannot_be_written_is_retried_not_acknowledged() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Choose");
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new("req-9"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Question,
        summary: "Which one?".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(&card.id, vec![LogEvent::RequestOpened(request.clone())])
        .unwrap();
    super::routing::test_opened(host.clone(), card.id.clone(), request.clone()).await;
    let item = super::decisions::item_id(&card.id, &request);
    watchdog::observe(&host, &running(&host.store().card(&card.id).unwrap()), T0);
    assert_eq!(watchdog::tick(&host, T0 + 30 * MIN).len(), 1);
    // The route table cannot be written: a directory sits where the file goes.
    let routes = dir.path().join("decision-routes.json");
    let _ = std::fs::remove_file(&routes);
    std::fs::create_dir(&routes).unwrap();
    std::fs::write(routes.join("block"), b"x").unwrap();
    watchdog::flush(&host, T0 + 30 * MIN).await;
    assert!(super::routing::route(&host, &item).is_some_and(|r| r.escalation.is_none()));
    let due = work_ledger::with(&host, |l| {
        let o = l
            .outbox
            .iter()
            .find(|o| o.id == format!("bot-watchdog:orphaned:{item}"));
        o.map(|o| (o.attempts, o.next_attempt_at_ms))
    });
    let (attempts, due) = due.expect("kept for retry");
    assert_eq!(attempts, 1);
    std::fs::remove_dir_all(&routes).unwrap();
    watchdog::flush(&host, due).await;
    let escalation = super::routing::route(&host, &item).and_then(|r| r.escalation);
    assert_eq!(escalation.map(|e| e.by), Some("GOAT watchdog".to_owned()));
    work_ledger::with(&host, |l| assert!(l.outbox.is_empty()));
    host.shutdown().await;
}

#[tokio::test]
async fn a_launched_worker_needs_a_final_report_of_this_run_on_its_launcher() {
    use crate::api::OriginReportStatus::{Completed, Failed, NeedsInput, Progress};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let state = |t: &ThreadId| work_ledger::with(&host, |l| l.entry_for_thread(t).map(|e| e.state));

    // Progress and needs_input are not results; a final report of an earlier run is not this
    // run's: completed without a result of its own = silent death.
    let (bot_thread, quiet) = launched(&host, "Quiet");
    child_report(&host, &bot_thread, &quiet.id, Completed, None).await;
    tick_ms().await;
    let card = running_since_now(&quiet, "run-q");
    tick_ms().await;
    watchdog::observe(&host, &card, T0);
    child_report(&host, &bot_thread, &quiet.id, Progress, None).await;
    child_report(&host, &bot_thread, &quiet.id, NeedsInput, None).await;
    child_report(&host, &bot_thread, &quiet.id, Completed, Some("run-older")).await;
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + MIN);
    assert_eq!(state(&quiet.id), Some(WorkState::Ended));
    let alerts = watchdog::tick(&host, T0 + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &quiet.id),
        "{alerts:?}"
    );

    // The worker reported before the supervisor processed its running card: still counts.
    let (_, early) = launched(&host, "Early");
    let card = running_since_now(&early, "run-e");
    tick_ms().await;
    child_report(&host, &bot_thread, &early.id, Failed, None).await;
    watchdog::observe(&host, &card, T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + MIN);
    assert_eq!(state(&early.id), None, "reported: done");

    // The completion watcher's wake for exactly this run, landing inside the grace.
    let (_, late) = launched(&host, "Late");
    let card = running_since_now(&late, "run-l");
    watchdog::observe(&host, &card, T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + MIN);
    child_report(&host, &bot_thread, &late.id, Completed, Some("run-l")).await;
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    assert_eq!(state(&late.id), None);
    host.shutdown().await;
}

#[tokio::test]
async fn a_thread_that_dies_silently_twice_wakes_its_bot_twice() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Twice");
    let silent = |host: &Host| {
        input_ids(host, &bot_thread)
            .into_iter()
            .filter(|i| i.starts_with(&format!("bot-watchdog:silent:{}:", card.id)))
            .count()
    };
    watchdog::observe(&host, &running(&card), T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + MIN);
    assert_eq!(watchdog::tick(&host, T0 + 3 * MIN).len(), 1);
    watchdog::flush(&host, T0 + 3 * MIN).await;
    assert_eq!(silent(&host), 1);
    // The same thread runs again and dies again.
    watchdog::observe(&host, &running(&card), T0 + HOUR);
    watchdog::observe(
        &host,
        &ended(&card, LatestRunOutcome::Failed),
        T0 + HOUR + MIN,
    );
    assert_eq!(watchdog::tick(&host, T0 + HOUR + 3 * MIN).len(), 1);
    watchdog::flush(&host, T0 + HOUR + 3 * MIN).await;
    assert_eq!(silent(&host), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn a_failed_write_leaves_no_decision_behind() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let b = host.bots_snapshot()[0].bot_id.clone();
    let ask = WorkRequest {
        bot_id: b.clone(),
        work_key: "deploy".into(),
        target_machine: None,
        task: "deploy".into(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    // The ledger is loaded, then its file cannot be written: a directory sits where it goes.
    work_ledger::with(&host, |_| ());
    let file = dir.path().join(work_ledger::FILE);
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("block"), b"x").unwrap();
    assert!(work_ledger::admit(&host, ask.clone(), T0).is_err());
    work_ledger::with(&host, |l| {
        assert!(l.entries.is_empty(), "no lane reserved");
        assert!(l.fanout.is_empty(), "nothing counted");
    });
    std::fs::remove_dir_all(&file).unwrap();
    assert_eq!(
        work_ledger::admit(&host, ask, T0 + 1).unwrap(),
        Admission::Start {
            work_key: "deploy".into()
        },
        "a retry starts the work, it does not join a phantom"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_card_version_seen_before_is_not_progress() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Slow");
    let first = running(&card);
    watchdog::observe(&host, &first, T0);
    // The same card again (a lag or a restart serves it again): the stall clock keeps running.
    watchdog::observe(&host, &first, T0 + 10 * MIN);
    let alerts = watchdog::tick(&host, T0 + 20 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { .. }]),
        "{alerts:?}"
    );
    // A newer card is progress.
    let mut newer = first.clone();
    newer.card_seq += 1;
    watchdog::observe(&host, &newer, T0 + 21 * MIN);
    assert!(watchdog::tick(&host, T0 + 30 * MIN).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn runs_missed_while_the_stream_lagged_are_caught_up_once() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    // The supervisor looked at every card up to here.
    watchdog::reconcile(&host, now);
    // Then, unseen: one worker ran and the person stopped it; another ran and died unreported.
    let (b, _, stopped) = worker(&host, "Reindex");
    whole_run(
        &host,
        &stopped.id,
        "run-s",
        finished("run-s", RunOutcome::Interrupted, true),
    );
    let (_, _, dead) = worker(&host, "Crunch");
    whole_run(
        &host,
        &dead.id,
        "run-d",
        finished("run-d", RunOutcome::Failed, false),
    );

    watchdog::reconcile(&host, now + 1);
    work_ledger::with(&host, |l| {
        assert!(
            l.stopped_until(&b, "reindex", now + HOUR).is_some(),
            "the stop blocks"
        );
        assert_eq!(
            l.entry_for_thread(&dead.id).map(|e| e.state),
            Some(WorkState::Ended)
        );
    });
    let alerts = watchdog::tick(&host, now + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &dead.id),
        "{alerts:?}"
    );
    // Caught up once: another pass (the cards changed again since) changes nothing.
    work_ledger::with(&host, |l| l.card_cursor = Some(0));
    watchdog::reconcile(&host, now + 4 * MIN);
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&dead.id).is_none()));
    assert!(watchdog::tick(&host, now + HOUR).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn the_first_start_leaves_history_alone() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, old) = worker(&host, "Old work");
    whole_run(
        &host,
        &old.id,
        "run-o",
        finished("run-o", RunOutcome::Interrupted, true),
    );
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    work_ledger::with(&host, |l| {
        assert!(l.entries.is_empty());
        assert!(l.stopped_until(&b, "old work", now).is_none());
        assert!(l.card_cursor.is_some());
    });
    host.shutdown().await;
}

#[test]
fn a_new_run_searches_for_its_report_from_scratch() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    let run = |id: &str| work_ledger::RunWatch {
        run_id: id.into(),
        started_at_ms: Some(T0),
        start_exact: true,
        until_ms: None,
    };
    assert!(l.set_run(&thread("t1"), run("r1")));
    l.set_report_checked(&thread("t1"), 500);
    assert!(!l.set_run(&thread("t1"), run("r1")));
    assert_eq!(
        l.entry_for_thread(&thread("t1"))
            .unwrap()
            .report_checked_seq,
        500
    );
    assert!(l.set_run(&thread("t1"), run("r2")));
    assert_eq!(
        l.entry_for_thread(&thread("t1"))
            .unwrap()
            .report_checked_seq,
        0
    );
}

#[tokio::test]
async fn a_coalesced_card_still_shows_the_runs_behind_it() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    // An untracked worker's whole run arrives as one idle card.
    let (b, _, idle) = worker(&host, "Backfill");
    whole_run(
        &host,
        &idle.id,
        "run-a",
        finished("run-a", RunOutcome::Interrupted, true),
    );
    watchdog::observe(&host, &host.store().card(&idle.id).unwrap(), now);
    assert!(work_ledger::with(&host, |l| l
        .stopped_until(&b, "backfill", now)
        .is_some()));

    // A tracked worker's next run hides the person's stop of the run before.
    let (_, _, busy) = worker(&host, "Resync");
    watchdog::observe(&host, &running_since_now(&busy, "run-1"), now);
    tick_ms().await;
    whole_run(
        &host,
        &busy.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    started_line(&host, &busy.id, "run-2");
    let next = running_since_now(&busy, "run-2");
    assert!(
        watchdog::observe(&host, &next, now + 1),
        "STOPPED_AGAIN advisory"
    );
    work_ledger::with(&host, |l| {
        assert!(l.stopped_until(&b, "resync", now + 1).is_some());
        let e = l
            .entry_for_thread(&busy.id)
            .expect("the new run is tracked");
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
    });
    host.shutdown().await;
}

#[tokio::test]
async fn catch_up_replays_every_run_end_and_pages_back_to_a_long_runs_start() {
    use crate::api::OriginReportStatus::Completed;
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    // A registered worker: the person stopped one run, then a long run died unreported.
    let (b, bot_thread, reg) = worker(&host, "Long job");
    whole_run(
        &host,
        &reg.id,
        "run-a",
        finished("run-a", RunOutcome::Interrupted, true),
    );
    started_line(&host, &reg.id, "run-b");
    filler(&host, &reg.id, 450);
    host.append(
        &reg.id,
        vec![LogEvent::RunFinished(finished(
            "run-b",
            RunOutcome::Failed,
            false,
        ))],
    )
    .unwrap();
    // A launched worker: run 1 reported, then a long run 2 ended without a report of its own.
    let (_, launched_card) = launched(&host, "Long launch");
    let l_id = launched_card.id.clone();
    started_line(&host, &l_id, "run-1");
    child_report(&host, &bot_thread, &l_id, Completed, None).await;
    host.append(
        &l_id,
        vec![LogEvent::RunFinished(finished(
            "run-1",
            RunOutcome::Completed,
            false,
        ))],
    )
    .unwrap();
    tick_ms().await;
    started_line(&host, &l_id, "run-2");
    filler(&host, &l_id, 450);
    host.append(
        &l_id,
        vec![LogEvent::RunFinished(finished(
            "run-2",
            RunOutcome::Completed,
            false,
        ))],
    )
    .unwrap();

    watchdog::reconcile(&host, now + 1);
    work_ledger::with(&host, |l| {
        assert!(
            l.stopped_until(&b, "long job", now + 1).is_some(),
            "the earlier stop"
        );
        assert!(!l.catch_up_retry);
        for t in [&reg.id, &l_id] {
            let e = l.entry_for_thread(t).expect("unreported run tracked");
            assert_eq!(e.state, WorkState::Ended);
            assert!(
                e.run.as_ref().is_some_and(|r| r.started_at_ms.is_some()),
                "start found"
            );
        }
    });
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
