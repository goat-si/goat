use super::*;

#[test]
fn max_lanes_queue_is_fifo_and_each_freed_lane_promotes_exactly_one() {
    let mut l = WorkLedger::default();
    for i in 1..=4 {
        started(&mut l, "b", &format!("w{i}"), &format!("t{i}"), T0 + i);
    }
    assert_eq!(l.running(&bot("b")), 4, "default maxLanes is 4");
    assert_eq!(
        l.request(req("b", "w5", WorkOrigin::Bot), T0 + 5),
        Admission::Queued { position: 1 }
    );
    assert_eq!(
        l.request(req("b", "w6", WorkOrigin::Routine), T0 + 6),
        Admission::Queued { position: 2 }
    );
    // Another bot has its own lanes.
    assert!(matches!(
        l.request(req("other", "w5", WorkOrigin::Bot), T0 + 7),
        Admission::Start { .. }
    ));

    let p = l.ended(&thread("t2"), true, T0 + 10).expect("a lane freed");
    assert_eq!((p.work_key.as_str(), p.task.as_str()), ("w5", "do w5"));
    assert_eq!(p.target_machine.as_deref(), Some("mac-studio"));
    assert_eq!(l.running(&bot("b")), 4, "exactly one promoted");
    assert_eq!(l.queued(&bot("b")).len(), 1);
    assert!(l.bind(&bot("b"), "w5", &thread("t5"), T0 + 11));

    let p = l.ended(&thread("t1"), true, T0 + 12).expect("next in line");
    assert_eq!(p.work_key, "w6");
    assert!(l.queued(&bot("b")).is_empty());
    assert_eq!(l.ended(&thread("t3"), true, T0 + 13), None, "queue empty");
    assert_eq!(l.running(&bot("b")), 3);
    // Ending an unknown thread changes nothing.
    assert_eq!(l.ended(&thread("nope"), true, T0 + 14), None);
}

#[test]
fn max_lanes_is_configurable_per_bot_and_by_default() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 2,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "a", "ta", T0);
    started(&mut l, "b", "b", "tb", T0);
    assert_eq!(
        l.request(req("b", "c", WorkOrigin::Bot), T0),
        Admission::Queued { position: 1 }
    );
    l.set_max_lanes(&bot("solo"), 1);
    started(&mut l, "solo", "x", "tx", T0);
    assert_eq!(
        l.request(req("solo", "y", WorkOrigin::Bot), T0),
        Admission::Queued { position: 1 }
    );
    l.set_max_lanes(&bot("solo"), 0);
    assert_eq!(l.lanes_for(&bot("solo")), 2, "0 = back to the default");
}

#[test]
fn an_abandoned_start_frees_its_lane_for_the_queue() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    assert!(matches!(
        l.request(req("b", "first", WorkOrigin::Bot), T0),
        Admission::Start { .. }
    ));
    assert_eq!(
        l.request(req("b", "second", WorkOrigin::Bot), T0 + 1),
        Admission::Queued { position: 1 }
    );
    let p = l.abandon(&bot("b"), "first", T0 + 2).expect("promoted");
    assert_eq!(p.work_key, "second");
    assert_eq!(l.abandon(&bot("b"), "first", T0 + 3), None, "already gone");
}

#[test]
fn a_person_stop_blocks_automatic_reruns_for_24_hours() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "Nightly Deploy", "t1", T0);
    assert!(
        l.stop_by_person(&bot("b"), "nightly deploy", None, T0)
            .is_empty()
    );
    assert_eq!(l.running(&bot("b")), 0);
    let until = T0 + 24 * HOUR;
    for (origin, at) in [
        (WorkOrigin::Bot, T0 + HOUR),
        (WorkOrigin::Routine, T0 + 23 * HOUR),
        // The person's plain request is not a resume.
        (WorkOrigin::Person, until - 1),
    ] {
        assert_eq!(
            l.request(req("b", "  NIGHTLY   deploy ", origin), at),
            Admission::StoppedAgain { until_ms: until },
            "{origin:?}"
        );
    }
    // A bot cannot resume for the person.
    let mut retry = req("b", "nightly deploy", WorkOrigin::Bot);
    retry.resume = true;
    assert_eq!(
        l.request(retry, T0 + 2 * HOUR),
        Admission::StoppedAgain { until_ms: until }
    );
    // Other keys and other bots are not blocked.
    assert!(matches!(
        l.request(req("b", "nightly backup", WorkOrigin::Bot), T0 + HOUR),
        Admission::Start { .. }
    ));
    assert!(matches!(
        l.request(req("c", "nightly deploy", WorkOrigin::Bot), T0 + HOUR),
        Admission::Start { .. }
    ));
    // 24 hours later it may run again.
    assert!(matches!(
        l.request(req("b", "nightly deploy", WorkOrigin::Routine), until),
        Admission::Start { .. }
    ));
}

#[test]
fn only_the_persons_explicit_resume_lifts_a_stop_early() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "deploy", "t1", T0);
    l.stop_by_person(&bot("b"), "deploy", None, T0);
    let mut resume = req("b", "deploy", WorkOrigin::Person);
    resume.resume = true;
    assert!(matches!(
        l.request(resume, T0 + HOUR),
        Admission::Start { .. }
    ));
    assert_eq!(l.stopped_until(&bot("b"), "deploy", T0 + HOUR), None);

    l.stop_by_person(&bot("b"), "deploy", None, T0 + 2 * HOUR);
    assert!(l.resume(&bot("b"), "DEPLOY"));
    assert!(matches!(
        l.request(req("b", "deploy", WorkOrigin::Bot), T0 + 3 * HOUR),
        Admission::Start { .. }
    ));
}

#[test]
fn stopping_running_work_promotes_the_queue_and_a_queued_stop_frees_nothing() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "a", "ta", T0);
    l.request(req("b", "b", WorkOrigin::Bot), T0);
    l.request(req("b", "c", WorkOrigin::Bot), T0);
    assert!(
        l.stop_by_person(&bot("b"), "c", None, T0 + 1).is_empty(),
        "queued"
    );
    let p = l
        .stop_by_person(&bot("b"), "a", None, T0 + 2)
        .into_iter()
        .next()
        .expect("lane freed");
    assert_eq!(p.work_key, "b");
    assert!(l.queued(&bot("b")).is_empty());
}

#[test]
fn a_second_request_for_running_or_queued_work_joins_it() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "Fix CI", "t1", T0);
    assert_eq!(
        l.request(req("b", " fix   ci ", WorkOrigin::Bot), T0 + 1),
        Admission::JoinedNote {
            existing_thread_id: Some(thread("t1"))
        }
    );
    assert_eq!(l.running(&bot("b")), 1, "no second worker");
    assert_eq!(l.entries.len(), 1);

    // Queued work keeps the note and starts with it.
    assert_eq!(
        l.request(req("b", "docs", WorkOrigin::Bot), T0 + 2),
        Admission::Queued { position: 1 }
    );
    let mut note = req("b", "Docs", WorkOrigin::Routine);
    note.task = "also the README".into();
    assert_eq!(
        l.request(note, T0 + 3),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    assert_eq!(l.queued(&bot("b")).len(), 1);
    let p = l.ended(&thread("t1"), true, T0 + 4).expect("promoted");
    assert_eq!(p.notes, vec!["also the README".to_owned()]);
}

#[test]
fn a_stalled_worker_is_reported_once_after_v1s_20_minutes_and_progress_rearms_it() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    // GOAT 1 channelWorkerStall.ts:10 STALLED_AFTER_MS (20 minutes).
    assert!(scan(&mut l, T0 + 20 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 20 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), last_progress_at_ms, .. }]
            if t == &thread("t1") && *last_progress_at_ms == T0),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + HOUR).is_empty(), "reported once");
    assert!(l.progress(&thread("t1"), T0 + HOUR));
    assert!(scan(&mut l, T0 + HOUR + 20 * MIN - 1).is_empty());
    assert_eq!(scan(&mut l, T0 + HOUR + 20 * MIN).len(), 1, "stalled again");
}

#[test]
fn a_worker_waiting_on_an_ask_is_not_stalled_but_the_ask_is_orphaned_after_30_minutes() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert!(l.sync_asks(&thread("t1"), &["pending:t1:r1".into()], T0 + MIN));
    assert!(!l.sync_asks(&thread("t1"), &["pending:t1:r1".into()], T0 + 2 * MIN));
    assert!(
        scan(&mut l, T0 + 31 * MIN - 1).is_empty(),
        "no stall while asking"
    );
    let alerts = scan(&mut l, T0 + 31 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::OrphanedAsk { item_id, opened_at_ms, .. }]
            if item_id == "pending:t1:r1" && *opened_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + 2 * HOUR).is_empty(), "reported once");
    // An ask answered in time never alerts.
    started(&mut l, "b", "w2", "t2", T0);
    l.sync_asks(&thread("t2"), &["decision:t2:r2".into()], T0);
    l.sync_asks(&thread("t2"), &[], T0 + 10 * MIN);
    l.progress(&thread("t2"), T0 + 10 * MIN);
    assert!(scan(&mut l, T0 + 24 * MIN).is_empty());
}

/// Akeru's SilenceWatchdog pattern: while the worker waits on a person (an open approval,
/// question or handoff), its 20-minute stall clock stands still, and the answer restarts it.
/// A person who takes longer than 20 minutes to answer never makes the worker "stalled" the
/// moment they answer; a worker that is silent while running is still reported.
#[test]
fn a_worker_waiting_on_a_person_past_20_minutes_is_not_stalled_but_a_silent_one_is() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "waiting", "t1", T0);
    started(&mut l, "b", "silent", "t2", T0);
    assert!(l.sync_asks(&thread("t1"), &["approval:t1:r1".into()], T0 + MIN));
    let alerts = scan(&mut l, T0 + 25 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), .. }] if t == &thread("t2")),
        "only the silent running worker stalls: {alerts:?}"
    );
    // The person answers after 28 minutes: the ask closes (no new card version needed).
    assert!(l.sync_asks(&thread("t1"), &[], T0 + 29 * MIN));
    assert!(
        scan(&mut l, T0 + 29 * MIN).is_empty(),
        "the answer restarts the clock"
    );
    assert!(scan(&mut l, T0 + 49 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 49 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), last_progress_at_ms, .. }]
            if t == &thread("t1") && *last_progress_at_ms == T0 + 29 * MIN),
        "20 quiet minutes after the answer it stalls: {alerts:?}"
    );
}

/// Review R2 P2: a worker whose card shows open asks but whose fold could not be read may be
/// waiting on a person: no stall until a read settles its asks; asks gone by then were answered.
#[test]
fn a_worker_whose_asks_could_not_be_read_is_not_stalled_until_they_are() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert!(l.asks_unread(&thread("t1")));
    assert!(!l.asks_unread(&thread("t1")), "marked once");
    assert!(scan(&mut l, T0 + HOUR).is_empty(), "no stall while unread");
    // Read again with the ask gone: answered now, the clock restarts.
    assert!(l.sync_asks(&thread("t1"), &[], T0 + HOUR));
    assert!(scan(&mut l, T0 + HOUR + 20 * MIN - 1).is_empty());
    assert_eq!(
        scan(&mut l, T0 + HOUR + 20 * MIN).len(),
        1,
        "silent again: stalled"
    );
}

#[test]
fn a_worker_that_ends_without_its_report_is_a_silent_death_after_the_grace() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert_eq!(l.ended(&thread("t1"), false, T0 + MIN), None);
    assert_eq!(l.running(&bot("b")), 0, "an ended worker holds no lane");
    assert!(scan(&mut l, T0 + 3 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, ended_at_ms, .. }]
            if thread_id == &thread("t1") && *ended_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    assert!(l.entries.is_empty(), "reported dead, gone");
    assert!(scan(&mut l, T0 + HOUR).is_empty());

    // A report inside the grace: no alert.
    started(&mut l, "b", "w2", "t2", T0);
    l.ended(&thread("t2"), false, T0 + MIN);
    assert!(l.reported(&thread("t2"), None));
    assert!(scan(&mut l, T0 + HOUR).is_empty());
    // A worker that runs again: the new run is alive (its own entry), and the earlier run's
    // missing report is still due.
    started(&mut l, "b", "w3", "t3", T0);
    l.ended(&thread("t3"), false, T0 + MIN);
    l.observe_worker(&bot("b"), "w3", &thread("t3"), None, T0 + 2 * MIN);
    assert_eq!(
        l.entry_for_thread(&thread("t3")).map(|e| e.state),
        Some(WorkState::Running)
    );
    assert_eq!(l.running(&bot("b")), 1);
    let alerts = scan(&mut l, T0 + 5 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, ended_at_ms, .. }]
            if thread_id == &thread("t3") && *ended_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    assert_eq!(
        l.entry_for_thread(&thread("t3")).map(|e| e.state),
        Some(WorkState::Running),
        "the new run is still watched"
    );
}

#[test]
fn runaway_fanout_pauses_automatic_delegation_and_is_reported_once() {
    let cfg = WorkConfig {
        fanout_limit: 3,
        max_lanes: 10,
        ..WorkConfig::default()
    };
    let mut l = WorkLedger::new(cfg);
    for i in 0..3 {
        assert!(matches!(
            l.request(req("b", &format!("w{i}"), WorkOrigin::Bot), T0 + i),
            Admission::Start { .. }
        ));
    }
    let until = T0 + 3 + cfg.fanout_pause_ms;
    assert_eq!(
        l.request(req("b", "w3", WorkOrigin::Bot), T0 + 3),
        Admission::FanoutPaused { until_ms: until }
    );
    assert_eq!(
        l.request(req("b", "w4", WorkOrigin::Routine), T0 + 4),
        Admission::FanoutPaused { until_ms: until }
    );
    // The person's own request still passes; another bot is not paused.
    assert!(matches!(
        l.request(req("b", "urgent", WorkOrigin::Person), T0 + 5),
        Admission::Start { .. }
    ));
    assert!(matches!(
        l.request(req("c", "w0", WorkOrigin::Bot), T0 + 5),
        Admission::Start { .. }
    ));
    let alerts = scan(&mut l, T0 + 6);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::RunawayFanout { bot_id, requested: 4, paused_until_ms, .. }]
            if bot_id == &bot("b") && *paused_until_ms == until),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + 7).is_empty(), "reported once");
    // (The work admitted at T0 is stalled by now; only the fan-out matters here.)
    assert!(
        scan(&mut l, until)
            .iter()
            .all(|a| !matches!(a, WatchdogAlert::RunawayFanout { .. })),
        "the pause ran out"
    );
    assert!(
        l.fanout
            .get(&bot("b"))
            .is_none_or(|f| f.paused_until_ms.is_none())
    );
    assert!(matches!(
        l.request(req("b", "w3", WorkOrigin::Bot), until),
        Admission::Start { .. }
    ));
}

#[test]
fn spread_out_delegation_never_trips_the_fanout_pause() {
    let mut l = WorkLedger::new(WorkConfig {
        fanout_limit: 3,
        max_lanes: 100,
        ..WorkConfig::default()
    });
    for i in 0..12 {
        assert!(matches!(
            l.request(
                req("b", &format!("w{i}"), WorkOrigin::Bot),
                T0 + i * 4 * MIN
            ),
            Admission::Start { .. }
        ));
    }
    assert!(
        scan(&mut l, T0 + HOUR)
            .iter()
            .all(|a| !matches!(a, WatchdogAlert::RunawayFanout { .. }))
    );
}

#[test]
fn workers_started_outside_the_ledger_are_tracked_and_count_toward_fanout() {
    let mut l = WorkLedger::new(WorkConfig {
        fanout_limit: 2,
        ..WorkConfig::default()
    });
    use work_ledger::Observed;
    assert_eq!(
        l.observe_worker(&bot("b"), "Review", &thread("t1"), None, T0),
        Observed::New {
            duplicate_of: None,
            tripped_fanout: false
        }
    );
    assert_eq!(
        l.observe_worker(&bot("b"), "Review", &thread("t1"), None, T0 + 1),
        Observed::Known
    );
    assert_eq!(
        l.observe_worker(&bot("b"), "review", &thread("t2"), None, T0 + 2),
        Observed::New {
            duplicate_of: Some(thread("t1")),
            tripped_fanout: false
        }
    );
    assert_eq!(
        l.observe_worker(&bot("b"), "lint", &thread("t3"), None, T0 + 3),
        Observed::New {
            duplicate_of: None,
            tripped_fanout: true
        }
    );
    // A reserved start takes the worker instead of counting it twice.
    l.request(req("b", "deploy", WorkOrigin::Person), T0 + 4);
    assert_eq!(
        l.observe_worker(&bot("b"), "Deploy", &thread("t4"), None, T0 + 5),
        Observed::Bound
    );
    l.stop_by_person(&bot("b"), "deploy", None, T0 + 6);
    assert_eq!(
        l.observe_worker(&bot("b"), "deploy", &thread("t5"), None, T0 + 7),
        Observed::StoppedAgain {
            until_ms: T0 + 6 + 24 * HOUR
        }
    );
}

#[test]
fn the_ledger_survives_a_restart_without_repeating_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(work_ledger::FILE);
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "slow", "t1", T0);
    l.request(req("b", "next", WorkOrigin::Bot), T0 + 1);
    started(&mut l, "c", "dead", "t2", T0);
    l.ended(&thread("t2"), false, T0);
    l.stop_by_person(&bot("c"), "halted", None, T0);
    assert_eq!(
        scan(&mut l, T0 + 20 * MIN).len(),
        2,
        "stalled + silent death"
    );
    l.save(&file).unwrap();

    let mut back = WorkLedger::load(&file).unwrap();
    assert_eq!(back, l);
    assert!(
        scan(&mut back, T0 + 21 * MIN).is_empty(),
        "no repeat after restart"
    );
    assert_eq!(
        back.request(req("c", "halted", WorkOrigin::Bot), T0 + HOUR),
        Admission::StoppedAgain {
            until_ms: T0 + 24 * HOUR
        }
    );
    let p = back
        .ended(&thread("t1"), true, T0 + 20 * MIN)
        .expect("queue kept");
    assert_eq!(p.work_key, "next");
    // The sequence goes on, so FIFO order holds across restarts.
    back.request(req("b", "later", WorkOrigin::Bot), T0 + 21 * MIN);
    assert!(
        back.entries
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>()
            .is_sorted()
    );
    assert_eq!(
        WorkLedger::load(&dir.path().join("missing.json")).unwrap(),
        WorkLedger::default()
    );
}

#[test]
fn notices_are_queued_once_even_after_delivery() {
    let mut l = WorkLedger::default();
    let promotion = Promotion {
        seq: 7,
        bot_id: bot("b"),
        work_key: "w".into(),
        task: "do w".into(),
        notes: vec!["note".into()],
        target_machine: None,
    };
    watchdog::enqueue_promotion(&mut l, promotion.clone(), T0);
    watchdog::enqueue_promotion(&mut l, promotion.clone(), T0);
    assert_eq!(l.outbox.len(), 1);
    let text = watchdog::bot_text(&l.outbox[0].notice).unwrap();
    assert!(
        text.contains("do w") && text.contains("Joined note: note"),
        "{text}"
    );
    l.sent.push(l.outbox.remove(0).id);
    watchdog::enqueue_promotion(&mut l, promotion, T0);
    assert!(l.outbox.is_empty(), "delivered ids are remembered");
}

#[tokio::test]
async fn persisted_live_events_ring_but_replay_does_not() {
    use crate::push::{doorbell::Doorbell, sign::PushKind};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot, worker) = worker(&host, "push");
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(Doorbell::recording(recorded.clone()))
            .is_ok()
    );
    let notify = |kind| {
        LogEvent::UserNotified(goat2_contracts::UserNotified {
            run_id: None,
            kind,
            text: "test".into(),
            source: None,
            stall: None,
        })
    };
    host.append(
        &bot,
        vec![
            notify(goat2_contracts::NotifyKind::Result),
            notify(goat2_contracts::NotifyKind::Ack),
        ],
    )
    .unwrap();
    host.append(
        &worker.id,
        vec![notify(goat2_contracts::NotifyKind::Result)],
    )
    .unwrap();
    host.test_append_replay(&bot, vec![notify(goat2_contracts::NotifyKind::Result)])
        .unwrap();
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new("push-req"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Decision,
        summary: "choose".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(&worker.id, vec![LogEvent::RequestOpened(request.clone())])
        .unwrap();
    assert_eq!(*recorded.lock().unwrap(), vec![PushKind::BotReply]);

    let mut bot_request = request.clone();
    bot_request.request_id = RequestId::new("bot-request");
    host.append(&bot, vec![LogEvent::RequestOpened(bot_request)])
        .unwrap();
    assert_eq!(
        *recorded.lock().unwrap(),
        vec![PushKind::BotReply, PushKind::NeedsYou]
    );

    let coding = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "Coding".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    let mut approval = request.clone();
    approval.request_id = RequestId::new("coding-approval");
    approval.kind = RequestKind::Approval;
    host.append(&coding.id, vec![LogEvent::RequestOpened(approval.clone())])
        .unwrap();
    assert_eq!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == PushKind::NeedsYou)
            .count(),
        2
    );

    approval.request_id = RequestId::new("worker-approval");
    host.append(&worker.id, vec![LogEvent::RequestOpened(approval)])
        .unwrap();
    assert_eq!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == PushKind::NeedsYou)
            .count(),
        3
    );
    host.shutdown().await;
}

#[tokio::test]
async fn append_without_doorbell_accepts_many_events() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot, _) = worker(&host, "no-push");
    filler(&host, &bot, 100);
    host.shutdown().await;
}

#[tokio::test]
async fn host_admission_is_kept_on_disk_across_a_host_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let b = host.bots_snapshot()[0].bot_id.clone();
    let ask = |key: &str| WorkRequest {
        bot_id: b.clone(),
        work_key: key.into(),
        target_machine: None,
        task: format!("do {key}"),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    for i in 0..4 {
        assert!(matches!(
            work_ledger::admit(&host, ask(&format!("w{i}")), T0).unwrap(),
            Admission::Start { .. }
        ));
    }
    assert_eq!(
        work_ledger::admit(&host, ask("w4"), T0).unwrap(),
        Admission::Queued { position: 1 }
    );
    assert!(work_ledger::bind(&host, &b, "w0", &thread("t0"), T0).unwrap());
    work_ledger::stop(&host, &b, "w0", T0).unwrap();
    host.shutdown().await;
    drop(host);

    let host = test_host(dir.path()).await;
    assert_eq!(
        work_ledger::admit(&host, ask("w0"), T0 + HOUR).unwrap(),
        Admission::StoppedAgain {
            until_ms: T0 + 24 * HOUR
        }
    );
    // The stop promoted w4 into the freed lane, and the promotion waits for delivery.
    work_ledger::with(&host, |l| {
        assert!(l.queued(&b).is_empty());
        assert_eq!(l.running(&b), 4);
        assert!(
            matches!(&l.outbox[..], [o] if matches!(&o.notice, Notice::Promoted { promotion } if promotion.work_key == "w4"))
        );
    });
    assert!(work_ledger::resume(&host, &b, "w0").unwrap());
    host.shutdown().await;
}
