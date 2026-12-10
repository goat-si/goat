use super::*;

/// Review R1 (P1, P2) on the host: calls of one remote request under way at once free its lane
/// only with the last one (one that gives up does not drop the lane another is about to use),
/// and a frame whose correlation cannot be written does not leave.
#[tokio::test]
async fn concurrent_calls_of_one_remote_request_free_its_lane_only_with_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let bot_thread = main.session_thread_id.clone();
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let admit = |title: &str, key: &str| {
        work_ledger::admit_remote_start(&host, &bot_thread, title, "do it", Some(key), "peer-b")
    };

    let first = admit("Remote one", "k1").unwrap().expect("admitted");
    let mut second = admit("Remote one", "k1")
        .unwrap()
        .expect("same request, same lane");
    let queued = ok_value(*admit("Remote two", "k2").err().expect("queued"));
    assert_eq!(queued["admission"], "QUEUED", "{queued}");
    drop(first);
    work_ledger::with(&host, |l| {
        assert!(
            l.entries.iter().any(|e| e.work_key == "remote one"),
            "the other call still holds it: {:?}",
            l.entries
        );
        assert_eq!(l.queued(&b).len(), 1, "nothing promoted");
    });
    second.sending("corr-2").unwrap();
    second.started("corr-2", Some(&thread("thr_b2")));
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&thread("thr_b2")).expect("bound");
        assert_eq!(e.remote.as_ref().unwrap().correlations, ["corr-2"]);
        assert_eq!(l.running(&b), 1);
    });

    // Review R2 (P1): a start a call here still holds is never taken over by another request
    // for the same work, however old it is.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 3));
    let held = admit("Remote old", "k-old").unwrap().expect("admitted");
    work_ledger::with(&host, |l| {
        let e = l
            .entries
            .iter_mut()
            .find(|e| e.work_key == "remote old")
            .unwrap();
        e.started_at_ms = Some(watchdog::now_ms() - 20 * MIN);
    });
    let joined = ok_value(*admit("Remote old", "k-new").err().expect("joined"));
    assert_eq!(joined["admission"], "JOINED_NOTE", "{joined}");
    let old_request = format!("key:{bot_thread}:k-old");
    work_ledger::with(&host, |l| {
        let e = l
            .entries
            .iter()
            .find(|e| e.work_key == "remote old")
            .unwrap();
        assert_eq!(e.request_id.as_deref(), Some(old_request.as_str()));
    });
    drop(held);
    work_ledger::with(&host, |l| {
        assert!(!l.entries.iter().any(|e| e.work_key == "remote old"));
    });

    // The ledger file cannot be written: the frame must not leave, nothing is recorded.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 4));
    let mut third = admit("Remote three", "k3").unwrap().expect("admitted");
    let file = work_ledger::path(&host);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("block"), b"x").unwrap();
    assert!(third.sending("corr-3").is_err());
    std::fs::remove_dir_all(&file).unwrap();
    work_ledger::with(&host, |l| {
        assert!(
            !l.entries.iter().any(|e| e
                .remote
                .as_ref()
                .is_some_and(|r| r.correlations.iter().any(|c| c == "corr-3"))),
            "{:?}",
            l.entries
        );
    });
    drop(third);
    work_ledger::with(&host, |l| {
        assert!(!l.entries.iter().any(|e| e.work_key == "remote three"));
    });

    // Review R2 (P2): a call of the same request whose admission fails (the file cannot be
    // written) gives its count back; the last call that gives up frees the unsent lane.
    let fourth = admit("Remote five", "k9").unwrap().expect("admitted");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("block"), b"x").unwrap();
    let refused = *admit("Remote five", "k9").err().expect("not written");
    assert_eq!(error_reason(refused), "work_ledger_unavailable");
    std::fs::remove_dir_all(&file).unwrap();
    work_ledger::with(&host, |l| {
        assert!(
            l.entries.iter().any(|e| e.work_key == "remote five"),
            "the first call holds it"
        );
    });
    drop(fourth);
    work_ledger::with(&host, |l| {
        assert!(
            !l.entries.iter().any(|e| e.work_key == "remote five"),
            "{:?}",
            l.entries
        );
    });

    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// GOAT 1 channelWorkerStall.ts:6-43 @ 916b5ccc1b2: a worker run quiet for 20 minutes is told to
/// the person once per quiet stretch (key stall:<work>:<run>:<lastActivityAt>) on the origin
/// surface, the bot's thread, as a notice line (not the inbox, not a wake of the bot). Wait keeps
/// that stretch quiet; progress starts a new stretch that is reported again.
#[tokio::test]
async fn a_stalled_worker_is_told_to_the_person_once_per_quiet_stretch_and_wait_quiets_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Build Release");
    watchdog::observe(&host, &running(&card), T0);
    let inputs_before = input_ids(&host, &bot_thread).len();
    assert!(watchdog::tick(&host, T0 + 20 * MIN - 1).is_empty());
    let alerts = watchdog::tick(&host, T0 + 20 * MIN);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    let key = alerts[0].id();
    assert_eq!(
        key,
        format!("stall:{}:run-1:2027-01-15T08:00:00.000Z", card.id)
    );
    watchdog::flush(&host, T0 + 20 * MIN).await;
    let sent = stall_notices(&host, &bot_thread);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let n = &sent[0];
    assert_eq!(n.kind, goat2_contracts::NotifyKind::Notice);
    assert_eq!(
        n.source,
        Some(goat2_contracts::NotificationSource::Watchdog)
    );
    assert_eq!(n.run_id, None);
    assert_eq!(
        n.stall,
        Some(goat2_contracts::WorkStall {
            thread_id: card.id.clone(),
            run_id: RunId::new("run-1"),
            last_activity_at: "2027-01-15T08:00:00.000Z".into(),
        })
    );
    assert_eq!(
        n.text,
        "\"Build Release\" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting."
    );
    assert_eq!(
        input_ids(&host, &bot_thread).len(),
        inputs_before,
        "the person is told; the bot is not woken"
    );
    assert!(
        host.store()
            .fold(&bot_thread)
            .unwrap()
            .open_requests
            .is_empty(),
        "a stall notice is not an inbox item"
    );
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&card.id).unwrap().stall_alerted);
    });

    // Wait: the row leaves no-progress and that quiet stretch stays quiet.
    assert!(
        !watchdog::stall_wait(
            &host,
            &card.id,
            &RunId::new("run-1"),
            "2027-01-15T07:00:00.000Z"
        ),
        "a Wait from an older stretch does not quiet this one"
    );
    assert!(watchdog::stall_wait(
        &host,
        &card.id,
        &RunId::new("run-1"),
        "2027-01-15T08:00:00.000Z"
    ));
    assert!(!watchdog::stall_wait(
        &host,
        &card.id,
        &RunId::new("run-other"),
        "2027-01-15T08:00:00.000Z"
    ));
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&card.id).unwrap().stall_waited);
    });
    assert!(watchdog::tick(&host, T0 + 3 * HOUR).is_empty());
    watchdog::flush(&host, T0 + 3 * HOUR).await;
    assert_eq!(
        stall_notices(&host, &bot_thread).len(),
        1,
        "one per quiet stretch"
    );

    // Progress ends the stretch; the next quiet one is reported again, under a new key.
    let mut later = running(&card);
    later.card_seq += 10;
    watchdog::observe(&host, &later, T0 + 3 * HOUR);
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&card.id).unwrap();
        assert!(!e.stall_alerted && !e.stall_waited);
    });
    let again = watchdog::tick(&host, T0 + 3 * HOUR + 20 * MIN);
    assert_eq!(again.len(), 1);
    assert_ne!(again[0].id(), key);
    watchdog::flush(&host, T0 + 3 * HOUR + 20 * MIN).await;
    assert_eq!(stall_notices(&host, &bot_thread).len(), 2);
    host.shutdown().await;
}

/// A notice already written (the host stopped before it recorded the delivery) is not written
/// twice when the outbox retries it.
#[tokio::test]
async fn a_retried_stall_notice_is_written_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Docs");
    watchdog::observe(&host, &running(&card), T0);
    watchdog::tick(&host, T0 + 20 * MIN);
    let pending = work_ledger::with(&host, |l| l.outbox.clone());
    watchdog::flush(&host, T0 + 20 * MIN).await;
    // The same notice queued again, as after a restart that lost the sent mark.
    work_ledger::with(&host, |l| {
        l.sent.clear();
        l.outbox = pending.clone();
    });
    watchdog::flush(&host, T0 + 21 * MIN).await;
    assert_eq!(stall_notices(&host, &bot_thread).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_rejects_when_watchdog_is_off() {
    // test_host_with_fake turns the host's watchdog switch off (HostOptions::bot_watchdog).
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    assert!(!crate::api::WsHost::serves_bot_stall_stop(&host));
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "off-first").await;
    let active = stall_active(&host, &card.id, None).await;
    let turn = stall_engine_started(&fake, &card.id, None).await;
    let run = active.active_run_id.clone().unwrap();
    watchdog::observe(&host, &active, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    let command = goat2_contracts::ClientFrame::WorkStallStop {
        req_id: "r-stop".into(),
        client_request_id: "stop".into(),
        thread_id: card.id.clone(),
        run_id: run,
        last_activity_at: "2027-01-15T08:00:00.000Z".into(),
    };
    let error = crate::api::WsHost::command(&host, command)
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_available");
    assert_eq!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_does_not_interrupt_a_stopping_run_twice() {
    use crate::engine::fake::FakeCall;
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "start-for-stop").await;
    let active = stall_active(&host, &card.id, None).await;
    let turn = stall_engine_started(&fake, &card.id, None).await;
    let run = active.active_run_id.clone().unwrap();
    watchdog::observe(&host, &active, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    fake.hold_interrupts(true);
    for key in ["stop-first", "stop-second"] {
        crate::api::WsHost::command(&host, stall_stop_frame(&card.id, &run, key))
            .await
            .expect("stopping is acknowledged");
    }
    let calls = fake.calls();
    assert_eq!(calls.iter().filter(|call| matches!(call, FakeCall::Interrupt { thread_id, .. } if thread_id == &card.id)).count(), 1);
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &card.id))
    );
    assert_eq!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    assert_eq!(fake.release_interrupts(&card.id), 1);
    fake.hold_interrupts(false);
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_only_accepts_unwaited_current_stretch() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "wait-first").await;
    let active = stall_active(&host, &card.id, None).await;
    let turn = stall_engine_started(&fake, &card.id, None).await;
    watchdog::observe(&host, &active, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    let run = active.active_run_id.clone().unwrap();
    let at = "2027-01-15T08:00:00.000Z";
    assert!(watchdog::stall_can_stop(&host, &card.id, &run, at));
    assert!(!watchdog::stall_can_stop(
        &host,
        &card.id,
        &run,
        "old-stretch"
    ));
    assert!(watchdog::stall_wait(&host, &card.id, &run, at));
    assert!(
        crate::api::WsHost::command(&host, stall_stop_frame(&card.id, &run, "waited-stop"))
            .await
            .is_err()
    );
    assert!(!watchdog::stall_can_stop(&host, &card.id, &run, at));
    assert_eq!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_interrupts_the_current_worker_run() {
    use goat2_contracts::{ClientFrame, InputMode};
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    crate::api::WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-input".into(),
            client_request_id: "input".into(),
            thread_id: card.id.clone(),
            text: "work".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        },
    )
    .await
    .unwrap();
    let running = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let card = host.store().card(&card.id).unwrap();
            if card.active_run_id.is_some() {
                break card;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("worker starts");
    let run = running.active_run_id.clone().unwrap();
    let turn = stall_engine_started(&fake, &card.id, None).await;
    watchdog::observe(&host, &running, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    crate::api::WsHost::command(
        &host,
        ClientFrame::WorkStallStop {
            req_id: "r-stop".into(),
            client_request_id: "stop".into(),
            thread_id: card.id.clone(),
            run_id: run,
            last_activity_at: "2027-01-15T08:00:00.000Z".into(),
        },
    )
    .await
    .expect("stalled run stopped");
    assert_ne!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_refuses_replacement_run() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "first").await;
    let first = stall_active(&host, &card.id, None).await;
    let first_turn = stall_engine_started(&fake, &card.id, None).await;
    let old = first.active_run_id.clone().unwrap();
    watchdog::observe(&host, &first, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    stall_send(&host, &card.id, "second").await;
    assert!(fake.finish_turn(&card.id, "finished"));
    let second = stall_active(&host, &card.id, Some(&old)).await;
    let new_turn = stall_engine_started(&fake, &card.id, Some(&first_turn)).await;
    watchdog::observe(&host, &second, T0 + 21 * MIN);
    assert!(
        crate::api::WsHost::command(&host, stall_stop_frame(&card.id, &old, "old-stop"))
            .await
            .is_err()
    );
    assert_eq!(
        host.store().card(&card.id).unwrap().active_run_id,
        second.active_run_id
    );
    assert_eq!(
        fake.active_turn(&card.id).as_deref(),
        Some(new_turn.as_str())
    );
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_race_refuses_replacement_run() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "first").await;
    let first = stall_active(&host, &card.id, None).await;
    let first_turn = stall_engine_started(&fake, &card.id, None).await;
    let old = first.active_run_id.clone().unwrap();
    watchdog::observe(&host, &first, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    stall_send(&host, &card.id, "second").await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    *crate::core::commands::STALL_STOP_HOOK.lock().unwrap() =
        Some((card.id.clone(), entered_tx, resume_rx));
    let h = host.clone();
    let frame = stall_stop_frame(&card.id, &old, "race-stop");
    let stop = tokio::spawn(async move { crate::api::WsHost::command(&h, frame).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(fake.finish_turn(&card.id, "finished"));
    let second = stall_active(&host, &card.id, Some(&old)).await;
    let new_turn = stall_engine_started(&fake, &card.id, Some(&first_turn)).await;
    resume_tx.send(()).unwrap();
    assert!(stop.await.unwrap().is_err());
    assert_eq!(
        host.store().card(&card.id).unwrap().active_run_id,
        second.active_run_id
    );
    assert_eq!(
        fake.active_turn(&card.id).as_deref(),
        Some(new_turn.as_str())
    );
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// The person's Wait reaches the ledger through the command path (`work_stall_wait`), and the
/// host announces the feature only while the watchdog runs.
#[tokio::test]
async fn work_stall_wait_is_answered_on_the_command_path() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    assert_eq!(
        crate::api::WsHost::serves_bot_stall_alerts(&host),
        host.options().bot_watchdog,
        "host_status.botStallAlerts follows GOAT2_BOT_WATCHDOG"
    );
    assert_eq!(
        crate::api::WsHost::serves_bot_stall_stop(&host),
        host.options().bot_watchdog,
        "host_status.botStallStop follows GOAT2_BOT_WATCHDOG"
    );
    let (_, _, card) = worker(&host, "Index");
    watchdog::observe(&host, &running(&card), T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    let wait = |run: &str, key: &str| goat2_contracts::ClientFrame::WorkStallWait {
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: card.id.clone(),
        run_id: RunId::new(run),
        last_activity_at: "2027-01-15T08:00:00.000Z".into(),
    };
    crate::api::WsHost::command(&host, wait("run-1", "wait-1"))
        .await
        .expect("waited");
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&card.id).unwrap().stall_waited);
    });
    let refused = crate::api::WsHost::command(&host, wait("run-gone", "wait-2")).await;
    assert!(refused.is_err(), "{refused:?}");
    host.shutdown().await;
}

/// Lane goat2_p7_host_events S5 (PRD part7/multi-bot "screens"): a bot's work rows follow the
/// ledger and the worker's card: Working, No progress (and back on Wait), Waiting for you,
/// Waiting reset (usage limit), Done; work over the lane limit is Queued.
#[tokio::test]
async fn work_rows_follow_the_ledger_and_the_workers_card() {
    use goat2_contracts::BotWorkState;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Build Release");
    watchdog::observe(&host, &running(&card), T0);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.title, "Build Release");
    assert_eq!(row.since, "2027-01-15T08:00:00.000Z");

    watchdog::tick(&host, T0 + 20 * MIN);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::NoProgress);
    assert!(watchdog::stall_wait(
        &host,
        &card.id,
        &RunId::new("run-1"),
        "2027-01-15T08:00:00.000Z"
    ));
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    open_request(&host, &card.id, "req-q", RequestKind::Question);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingForYou);
    close_request(&host, &card.id, "req-q");
    open_usage_limit(
        &host,
        &card.id,
        "req-limit",
        Some("2027-01-15T13:00:00.000Z"),
        None,
    );
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingReset);
    close_request(&host, &card.id, "req-limit");
    // goat-si/goat#5084: a usage limit whose reset is unknown needs a person, with no resumeAt:
    // GOAT's own next look (marked context) or one an older build wrote without an expiry.
    open_usage_limit(
        &host,
        &card.id,
        "req-limit-guess",
        Some("2027-01-15T08:25:00.000Z"),
        Some(goat2_host_ports::core::usage_limit::USAGE_LIMIT_RESET_UNKNOWN_CONTEXT),
    );
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.state, BotWorkState::WaitingForYou, "{row:?}");
    assert_eq!(row.resume_at, None);
    close_request(&host, &card.id, "req-limit-guess");
    open_request(&host, &card.id, "req-limit-legacy", RequestKind::UsageLimit);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingForYou);
    close_request(&host, &card.id, "req-limit-legacy");

    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + HOUR);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Done);

    // Over the lane limit: the fifth piece waits in the queue.
    work_ledger::with(&host, |l| {
        for i in 0..5 {
            l.request(
                WorkRequest {
                    bot_id: b.clone(),
                    work_key: format!("w{i}"),
                    target_machine: None,
                    task: format!("do w{i}"),
                    origin: WorkOrigin::Bot,
                    resume: false,
                    request_id: None,
                    remote: false,
                },
                T0 + HOUR,
            );
        }
    });
    let rows = watchdog::work_rows(&host, &b);
    assert!(
        rows.iter().any(|r| r.work_key == "w4"
            && r.state == BotWorkState::Queued
            && r.thread_id.is_none()),
        "{rows:?}"
    );
    host.shutdown().await;
}

/// Domain 3 unwired audit: no producer opens a `usage_limit` request, but both engines report a
/// provider usage limit (HTTP 429, `usageLimitExceeded`) as a retry the run waits on
/// (`ThreadCard::provider_wait`). A worker held by that wait is "Waiting reset" on the bot's Work
/// list, from when the wait began, with `resumeAt` when the provider named a reset time; any
/// other retry leaves it Working.
#[tokio::test]
async fn a_worker_waiting_on_a_usage_limit_retry_is_waiting_reset() {
    use goat2_contracts::{BotWorkState, ProviderFailureClass};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Ship Docs");
    watchdog::observe(&host, &running(&card), T0);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(
            ProviderFailureClass::UsageLimit,
            Some("2027-01-15T09:00:00.000Z"),
        ));
    });
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.state, BotWorkState::WaitingReset, "{row:?}");
    assert_eq!(row.resume_at.as_deref(), Some("2027-01-15T09:00:00.000Z"));
    assert_eq!(row.since, "2027-01-15T08:30:00.000Z");

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(ProviderFailureClass::UsageLimit, None));
    });
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.state, BotWorkState::WaitingReset, "{row:?}");
    assert_eq!(row.resume_at, None);

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(ProviderFailureClass::TransportError, None));
    });
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.runtime_update(&card.id, |rt| rt.provider_wait = None);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);
    host.shutdown().await;
}

/// The actor serves a provider wait by republishing the worker's card as `Refreshed` (same
/// cardSeq): the supervisor sends the bot's changed rows then, not on its next tick.
#[tokio::test]
async fn a_refreshed_worker_card_sends_the_changed_rows() {
    use goat2_contracts::{BotWorkState, ProviderFailureClass};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let mut rx = host.cards_tx().subscribe();
    let (b, _, card) = worker(&host, "Ship Docs");
    // As the supervisor test: the worker's newest stored card passes first (bounded wait).
    let newest = host.store().card(&card.id).unwrap().card_seq;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let update = tokio::time::timeout_at(deadline, rx.recv())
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
    let _ = host
        .cards_tx()
        .send(crate::api::CardUpdate::Changed(Arc::new(running(&card))));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while work_ledger::with(&host, |l| l.entry_for_thread(&card.id).map(|e| e.state))
        != Some(WorkState::Running)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a running worker is tracked"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(ProviderFailureClass::UsageLimit, None));
    });
    let _ = host
        .cards_tx()
        .send(crate::api::CardUpdate::Refreshed(Arc::new(running(&card))));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let update = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("the bot's rows are sent before the next tick")
            .expect("cards channel open");
        if let crate::api::CardUpdate::BotWorkChanged { bot_id, rows } = update
            && bot_id == b
            && rows.iter().any(|r| {
                r.thread_id.as_ref() == Some(&card.id) && r.state == BotWorkState::WaitingReset
            })
        {
            break;
        }
    }
    host.shutdown().await;
}

/// `bot_work_changed` goes out when a bot's rows change, not on every card of its worker.
#[tokio::test]
async fn bot_work_changed_is_sent_only_when_the_rows_change() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let mut rx = host.cards_tx().subscribe();
    let (b, _, card) = worker(&host, "Index");
    let changes = |rx: &mut tokio::sync::broadcast::Receiver<crate::api::CardUpdate>| {
        let mut out = Vec::new();
        while let Ok(update) = rx.try_recv() {
            if let crate::api::CardUpdate::BotWorkChanged { bot_id, rows } = update {
                out.push((bot_id, rows));
            }
        }
        out
    };
    changes(&mut rx);
    watchdog::observe(&host, &running(&card), T0);
    let first = changes(&mut rx);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].0, b);
    assert_eq!(first[0].1.len(), 1);
    watchdog::observe(&host, &running(&card), T0 + MIN);
    assert!(changes(&mut rx).is_empty(), "same rows, nothing sent");
    watchdog::tick(&host, T0 + 20 * MIN);
    let stalled = changes(&mut rx);
    assert_eq!(stalled.len(), 1);
    assert_eq!(
        stalled[0].1[0].state,
        goat2_contracts::BotWorkState::NoProgress
    );
    host.shutdown().await;
}
