use super::*;

/// R1 P1-1 / R2 P1: a worker's lane is freed only with proof its task can no longer arrive. A
/// start under way keeps it (the supervisor never releases a starting worker); a call that went
/// away with the task queued for the worker keeps it until the worker's queue drained (here the
/// task is accepted, so the worker keeps it); a call cancelled before its task went frees it at
/// once; a worker no start is under way for (as after a restart) is freed by the supervisor
/// once the stall window shows it never got a task.
#[tokio::test]
async fn a_lane_is_freed_only_once_the_workers_task_can_no_longer_arrive() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let now = watchdog::now_ms();
    let (b, bot_thread, slow) = worker(&host, "Slow start");
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let state = |t: &ThreadId| work_ledger::with(&host, |l| l.entry_for_thread(t).map(|e| e.state));
    let admit = |title: &str, key: &str| {
        work_ledger::admit_child_start(&host, &bot_thread, title, "do it", Some(key))
    };

    // 1. A start suspended after its worker was made (before its task went): held past the
    //    stall window.
    let mut hold = admit("Slow start", "k1").unwrap().expect("a lane");
    hold.bind(&slow.id);
    let Err(queued) = admit("Next", "k2") else {
        panic!("the only lane is held");
    };
    assert_eq!(ok_value(*queued)["admission"], "QUEUED");
    watchdog::tick(&host, now + 21 * MIN);
    assert_eq!(
        state(&slow.id),
        Some(WorkState::Running),
        "a start under way"
    );

    // 2. Its task is queued for the worker, then the call goes away before the answer.
    hold.sending();
    let (tx, _answer) = tokio::sync::oneshot::channel();
    let task = crate::core::actor::NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: Some(bot_thread.clone()),
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: "do it".into(),
        attachments: Vec::new(),
        mode: None,
        client_request_id: format!("mcp:{}:start", slow.id),
        model_override: None,
    };
    assert!(host.send(&slow.id, crate::core::actor::Msg::Input(task, tx)));
    drop(hold);
    assert_eq!(
        state(&slow.id),
        Some(WorkState::Running),
        "outcome unknown: held"
    );
    // Bounded wait for the worker's queue to drain (the hold's settle task).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while work_ledger::starting(&host, &slow.id) {
        assert!(
            std::time::Instant::now() < deadline,
            "the start never settled"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(host.store().fold(&slow.id).unwrap().counters.inputs > 0);
    watchdog::tick(&host, now + 40 * MIN);
    assert_eq!(
        state(&slow.id),
        Some(WorkState::Running),
        "the task arrived: the worker keeps its lane"
    );

    // 3. A call cancelled before its task went frees the lane at once.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 2));
    let (_, _, cancelled) = worker(&host, "Cancelled start");
    let mut hold = admit("Cancelled start", "k3").unwrap().expect("a lane");
    hold.bind(&cancelled.id);
    drop(hold);
    assert_eq!(state(&cancelled.id), None, "nothing can reach it: freed");
    assert!(!work_ledger::starting(&host, &cancelled.id));

    // 4. A worker with no start under way (its start died with an earlier process) that never
    //    got a task: the supervisor frees it past the stall window.
    //    (The freed lane of step 3 went to the queued "Next": a third lane for this one.)
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 3));
    let (_, _, orphan) = worker(&host, "Orphan start");
    let mut hold = admit("Orphan start", "k4").unwrap().expect("a lane");
    hold.bind(&orphan.id);
    std::mem::forget(hold);
    host.bot_services().work.lock().unwrap().starting.clear();
    let later = watchdog::now_ms();
    watchdog::tick(&host, later + MIN);
    assert_eq!(
        state(&orphan.id),
        Some(WorkState::Running),
        "inside the stall window"
    );
    watchdog::tick(&host, later + 21 * MIN);
    assert_eq!(state(&orphan.id), None, "never got a task: freed");
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// R1 P1-2: a keyed retry that finds its child made but without its task sends the task only
/// once the child holds a lane of the bot's ledger.
#[tokio::test]
async fn a_keyed_replay_of_a_child_without_its_task_takes_a_lane_first() {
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
    let inputs = |host: &Host, t: &ThreadId| host.store().fold(t).map(|f| f.counters.inputs);
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let busy = ok_value(host.task_create(&caller, args("Busy", "key-busy")).await);
    let busy = ThreadId::new(busy["taskId"].as_str().expect("started"));

    // An earlier call made its child, then went away before the task was sent (no lane held).
    let replay = ThreadId::new(format!(
        "thr_{}",
        crate::util::stable_id(&[bot_thread.as_str(), "thread.start", "key-r"])
    ));
    crate::core::commands::create_thread(
        &host,
        Some(replay.clone()),
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "Replay".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: bot_thread.clone(),
                by_item_id: ItemId::new("item-replay"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    let out = ok_value(host.task_create(&caller, args("Replay", "key-r")).await);
    assert_eq!(out["admission"], "QUEUED", "{out}");
    assert_eq!(
        inputs(&host, &replay),
        Some(0),
        "no task sent past the lane limit"
    );

    // A lane frees: the same call again sends the task, and the child holds the lane.
    work_ledger::with(&host, |l| {
        l.ended(&busy, true, watchdog::now_ms());
    });
    let out = ok_value(host.task_create(&caller, args("Replay", "key-r")).await);
    assert_eq!(out["deduplicated"], true, "{out}");
    assert_eq!(inputs(&host, &replay), Some(1));
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&replay).map(|e| e.state),
            Some(WorkState::Running)
        );
        assert_eq!(l.running(&b), 1);
    });
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// R1 P1-3: a person stop of an earlier run, caught up after the worker started its next run,
/// blocks the work (and the bot is told) but does not free the lane the running worker holds.
#[tokio::test]
async fn an_earlier_person_stop_does_not_free_the_lane_of_a_worker_that_runs_again() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let (b, _, card) = worker(&host, "Rerun after stop");
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
    let other = WorkRequest {
        bot_id: b.clone(),
        work_key: "Other".into(),
        target_machine: None,
        task: "do other".into(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    assert_eq!(
        work_ledger::admit(&host, other, now).unwrap(),
        Admission::Queued { position: 1 }
    );
    tick_ms().await;
    // Unseen: the person stops run 1, then the worker starts run 2.
    whole_run(
        &host,
        &card.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    tick_ms().await;
    started_line(&host, &card.id, "run-2");
    assert!(
        watchdog::observe(&host, &running_since_now(&card, "run-2"), now + 1),
        "STOPPED_AGAIN notice queued"
    );
    work_ledger::with(&host, |l| {
        assert!(l.stopped_until(&b, "rerun after stop", now + 1).is_some());
        assert_eq!(l.running(&b), 1, "one lane, still the worker's");
        assert_eq!(l.queued(&b).len(), 1, "nothing promoted");
        let e = l.entry_for_thread(&card.id).expect("tracked");
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
        assert!(l.outbox.iter().any(
            |o| matches!(&o.notice, Notice::StoppedAgain { thread_id, .. } if thread_id == &card.id)
        ));
    });
    host.shutdown().await;
}

/// (a) Work sent to another machine holds a lane like local work; only its peer's result frees
/// it. Progress keeps it, a report of another correlation changes nothing, and a worker seen
/// here under the same title does not take its lane.
#[test]
fn remote_work_holds_its_lane_until_its_peers_result() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    let b = bot("b");
    let worker = thread("thr_on_peer_b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    assert!(l.remote_sending(&b, "r1", "corr-1").unwrap());
    assert!(l.remote_started(&b, "r1", "corr-1", Some(&worker), T0 + 1));
    assert_eq!(
        l.request(remote_req("Remote two", "r2"), T0 + 2),
        Admission::Queued { position: 1 }
    );
    assert_eq!(l.remote_host_of(&worker).as_deref(), Some("peer-b"));

    assert_eq!(l.remote_report("corr-other", &worker, true, T0 + 3), None);
    assert_eq!(
        l.remote_report("corr-1", &worker, false, T0 + 10 * MIN),
        Some(RemoteSettled::Alive)
    );
    assert_eq!(l.running(&b), 1, "progress is not a result");

    let Some(RemoteSettled::Done(Some(p))) =
        l.remote_report("corr-1", &worker, true, T0 + 20 * MIN)
    else {
        panic!("the result frees the lane for the queued piece");
    };
    assert_eq!(p.work_key, "remote two");
    assert_eq!(p.target_machine.as_deref(), Some("peer-b"));
    assert!(l.entry_for_thread(&worker).is_none());
    assert_eq!(
        l.remote_report("corr-1", &worker, true, T0 + 21 * MIN),
        None
    );
    let text = watchdog::bot_text(&Notice::Promoted { promotion: p }).unwrap();
    assert!(text.contains(r#"host "peer-b""#), "{text}");

    // The promoted remote piece waits for the bot's call: a local worker with its title is new
    // work, not the remote piece's start.
    let local = thread("thr_local");
    assert!(matches!(
        l.observe_worker(&b, "Remote two", &local, None, T0 + 22 * MIN),
        Observed::New { .. }
    ));
    let promoted = l.entries.iter().find(|e| e.remote.is_some()).unwrap();
    assert_eq!(
        (promoted.state, promoted.thread_id.as_ref()),
        (WorkState::Running, None)
    );
}

/// (b) A remote start that never happened frees its lane at once: refused before its frame left,
/// or refused by the peer. A frame whose answer was lost may have started the work, so a later
/// refusal of a retry keeps the lane until that frame's report.
#[test]
fn a_remote_launch_that_never_started_frees_its_lane_at_once() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    let b = bot("b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    assert_eq!(
        l.request(remote_req("Remote two", "r2"), T0),
        Admission::Queued { position: 1 }
    );
    let p = l
        .abandon_remote(&b, "r1", None, true, T0 + 1)
        .expect("lane freed");
    assert_eq!(p.work_key, "remote two");

    // The promoted piece, claimed by the bot's next call, is refused by the peer.
    assert_eq!(
        l.request(remote_req("Remote two", "r2b"), T0 + 2),
        start_key("Remote two")
    );
    assert!(l.remote_sending(&b, "r2b", "corr-2").unwrap());
    assert_eq!(
        l.abandon_remote(&b, "r2b", Some("corr-2"), true, T0 + 3),
        None
    );
    assert_eq!(l.running(&b), 0, "refused by the peer: freed");
    assert!(l.entries.is_empty());

    // Lost answer, then a retry the peer refuses: the first frame may run, the lane stays.
    assert_eq!(
        l.request(remote_req("Remote three", "r3"), T0 + 4),
        start_key("Remote three")
    );
    assert!(l.remote_sending(&b, "r3", "corr-3").unwrap());
    assert_eq!(
        l.request(remote_req("Remote three", "r3"), T0 + 5),
        start_key("Remote three")
    );
    assert!(l.remote_sending(&b, "r3", "corr-4").unwrap());
    assert_eq!(
        l.abandon_remote(&b, "r3", Some("corr-4"), true, T0 + 6),
        None
    );
    assert_eq!(l.running(&b), 1, "corr-3 may have started it");
    assert_eq!(
        l.remote_report("corr-3", &thread("thr_b3"), true, T0 + 7),
        Some(RemoteSettled::Done(None))
    );
    assert_eq!(l.running(&b), 0);
}

/// Review R1 P1 (Wave 6): a remote worker waiting on a person (its peer reported needs_input) is
/// not "silent": the 4-hour silence bound does not free its lane while the question is open.
/// The answer (any later report) brings the silence bound back; a peer that never comes back
/// still frees the lane after the longer waiting bound (DEFAULT_REMOTE_WAIT_MS).
#[tokio::test]
async fn a_remote_worker_waiting_on_a_person_keeps_its_lane_past_the_silence_bound() {
    use crate::api::OriginReportStatus;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let b = bot("b");
    let now = watchdog::now_ms();
    let (silence, wait) = work_ledger::with(&host, |l| {
        for (key, request, corr, worker) in [
            ("Asks", "r1", "corr-1", "thr_asks"),
            ("Waits long", "r2", "corr-2", "thr_waits"),
        ] {
            l.request(remote_req(key, request), now);
            l.remote_sending(&b, request, corr).unwrap();
            l.remote_started(&b, request, corr, Some(&thread(worker)), now);
        }
        (l.config.remote_silence_ms, l.config.remote_wait_ms)
    });
    assert!(wait > silence);
    for (corr, worker) in [("corr-1", "thr_asks"), ("corr-2", "thr_waits")] {
        work_ledger::remote_reported(&host, corr, &thread(worker), OriginReportStatus::NeedsInput);
    }
    let alerts = watchdog::tick(&host, now + silence + HOUR);
    assert!(
        alerts.is_empty(),
        "waiting on a person is not silence: {alerts:?}"
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 2, "both lanes held"));

    // Progress while its question may still be open does not end the wait (the peer sends no
    // "answered" report, review R2): the lane stays on the waiting bound. Its result frees it.
    work_ledger::remote_reported(
        &host,
        "corr-1",
        &thread("thr_asks"),
        OriginReportStatus::Progress,
    );
    let heard = work_ledger::with(&host, |l| {
        l.entry_for_thread(&thread("thr_asks"))
            .unwrap()
            .last_progress_at_ms
    });
    let alerts = watchdog::tick(&host, heard + silence + HOUR);
    assert!(alerts.is_empty(), "progress is not the answer: {alerts:?}");
    work_ledger::remote_reported(
        &host,
        "corr-1",
        &thread("thr_asks"),
        OriginReportStatus::Completed,
    );
    work_ledger::with(&host, |l| {
        assert_eq!(l.running(&b), 1, "its result freed its lane")
    });

    // A peer that never comes back after its question: freed after the waiting bound.
    assert!(watchdog::tick(&host, now + wait - MIN).is_empty());
    let alerts = watchdog::tick(&host, now + wait + MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::RemoteSilent { thread_id: Some(t), waiting_on_person: true, .. }] if t == &thread("thr_waits")),
        "{alerts:?}"
    );
    let text = watchdog::bot_text(&Notice::Alert {
        alert: alerts[0].clone(),
    })
    .unwrap();
    assert!(
        text.contains("waiting on a person")
            && text.contains("before starting the same work again"),
        "{text}"
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));
    host.shutdown().await;
}

/// (c) A peer that never answers again cannot hold a lane forever: after remote_silence_ms
/// (default 4 h) with no report the lane is freed, the bot told once and the queue promoted.
/// Any report restarts the clock; a remote worker is never called stalled (its card is not here).
#[test]
fn silent_remote_work_gives_its_lane_back_after_the_silence_bound() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    assert_eq!(l.config.remote_silence_ms, 4 * HOUR);
    let silence = l.config.remote_silence_ms;
    let b = bot("b");
    let worker = thread("thr_quiet");
    assert_eq!(l.request(remote_req("Quiet", "r1"), T0), start_key("Quiet"));
    l.remote_sending(&b, "r1", "corr-1").unwrap();
    l.remote_started(&b, "r1", "corr-1", Some(&worker), T0);
    assert_eq!(
        l.request(remote_req("Next", "r2"), T0),
        Admission::Queued { position: 1 }
    );

    assert!(scan(&mut l, T0 + 30 * MIN).is_empty(), "never STALLED");
    assert!(scan(&mut l, T0 + silence - 1).is_empty());
    assert_eq!(
        l.remote_report("corr-1", &worker, false, T0 + 2 * HOUR),
        Some(RemoteSettled::Alive)
    );
    assert!(scan(&mut l, T0 + 2 * HOUR + silence - 1).is_empty());

    // Stored and read back: the clock and the bound survive a restart.
    let file = dir.path().join("ledger.json");
    l.save(&file).unwrap();
    let mut l = WorkLedger::load(&file).unwrap();
    let due = T0 + 2 * HOUR + silence;
    let alerts = scan(&mut l, due);
    assert_eq!(
        alerts,
        [WatchdogAlert::RemoteSilent {
            bot_id: b.clone(),
            work_key: "quiet".into(),
            seq: 1,
            host: "peer-b".into(),
            thread_id: Some(worker.clone()),
            sent: true,
            last_heard_at_ms: T0 + 2 * HOUR,
            waiting_on_person: false,
        }]
    );
    let text = watchdog::bot_text(&Notice::Alert {
        alert: alerts[0].clone(),
    })
    .unwrap();
    assert!(
        text.contains("REMOTE_SILENT") && text.contains("thread.status"),
        "{text}"
    );
    assert!(l.entry_for_thread(&worker).is_none());
    assert_eq!(l.running(&b), 1, "the queued piece took the lane");
    assert!(
        l.outbox.iter().any(|o| matches!(
            &o.notice,
            Notice::Promoted { promotion } if promotion.work_key == "next"
        )),
        "{:?}",
        l.outbox
    );
    assert!(scan(&mut l, due + 1).is_empty(), "reported once");
    assert_eq!(l.remote_report("corr-1", &worker, true, due + 2), None);

    // The promoted piece the bot never started is reclaimed the same way.
    let unused = scan(&mut l, due + silence);
    assert!(
        matches!(
            unused.as_slice(),
            [WatchdogAlert::RemoteSilent {
                sent: false,
                thread_id: None,
                ..
            }]
        ),
        "{unused:?}"
    );
    assert_eq!(l.running(&b), 0);
}

/// (d) GOAT2_BOT_WATCHDOG is on by default; only an explicit 0 / false / off / no turns it off.
#[test]
fn the_watchdog_is_on_unless_explicitly_turned_off() {
    for (value, on) in [
        (None, true),
        (Some("1"), true),
        (Some("true"), true),
        (Some(""), true),
        (Some("0"), false),
        (Some("false"), false),
        (Some("FALSE"), false),
        (Some(" off "), false),
        (Some("No"), false),
    ] {
        assert_eq!(watchdog::switch_on(value), on, "{value:?}");
    }
}

/// On the host: a bot's remote lane is settled by the launch (nothing sent or refused: freed;
/// sent with no answer: held), then by the peer's reports; reconcile and tick never treat the
/// missing local card of a remote worker as a deleted or unstarted thread.
#[tokio::test]
async fn a_remote_lane_is_settled_by_the_launch_and_then_by_the_peers_reports() {
    use crate::api::OriginReportStatus;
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

    // Dropped before its frame left (a refused handshake): nothing held.
    drop(admit("Remote one", "k1").unwrap().expect("admitted"));
    work_ledger::with(&host, |l| assert!(l.entries.is_empty()));

    // Sent, no answer: held, and the next piece queues.
    let mut lane = admit("Remote one", "k2").unwrap().expect("admitted");
    lane.sending("corr-2").unwrap();
    drop(lane);
    let queued = ok_value(*admit("Remote two", "k3").err().expect("queued"));
    assert_eq!(queued["admission"], "QUEUED", "{queued}");
    assert!(
        queued["next"]
            .as_str()
            .unwrap()
            .contains(r#"host "peer-b""#),
        "{queued}"
    );
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    watchdog::tick(&host, now + 20 * MIN);
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 1, "still held"));

    // The peer's result (the report hook) frees the lane for the queued piece.
    work_ledger::remote_reported(
        &host,
        "corr-2",
        &thread("thr_on_b"),
        OriginReportStatus::Completed,
    );
    work_ledger::with(&host, |l| {
        let e = l
            .entries
            .iter()
            .find(|e| e.state == WorkState::Running)
            .unwrap();
        assert_eq!(e.work_key, "remote two", "promoted");
    });

    // The promoted piece's launch is refused by the peer: freed at once.
    let mut lane = admit("Remote two", "k4")
        .unwrap()
        .expect("claims the promoted lane");
    lane.sending("corr-4").unwrap();
    lane.failed();
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));

    // Started; a keyed retry goes to the peer again and changes nothing here.
    let mut lane = admit("Remote three", "k5").unwrap().expect("admitted");
    lane.sending("corr-5").unwrap();
    lane.started("corr-5", Some(&thread("thr_b5")));
    let mut retry = admit("Remote three", "k5")
        .unwrap()
        .expect("passes through");
    retry.sending("corr-6").unwrap();
    retry.failed();
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&thread("thr_b5")).expect("still held");
        assert_eq!(e.remote.as_ref().unwrap().correlations, ["corr-5"]);
    });
    // Progress keeps it, the worker's failure frees it.
    work_ledger::remote_reported(
        &host,
        "corr-5",
        &thread("thr_b5"),
        OriginReportStatus::Progress,
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 1));
    work_ledger::remote_reported(
        &host,
        "corr-5",
        &thread("thr_b5"),
        OriginReportStatus::Failed,
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));
    // Its result came here: a keyed retry goes to the peer (which answers from its record)
    // and takes no lane.
    let mut late = admit("Remote three", "k5")
        .unwrap()
        .expect("passes through");
    late.sending("corr-7").unwrap();
    late.started("corr-5", Some(&thread("thr_b5")));
    work_ledger::with(&host, |l| assert!(l.entries.is_empty(), "{:?}", l.entries));
    // Work whose lane the silence bound freed was never seen to end: a keyed retry that the
    // peer answers as a replay of it holds a lane again, until its report.
    let mut quiet = admit("Remote four", "k8").unwrap().expect("admitted");
    quiet.sending("corr-8").unwrap();
    quiet.started("corr-8", Some(&thread("thr_b8")));
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 5 * HOUR);
    assert!(
        alerts
            .iter()
            .any(|a| matches!(a, WatchdogAlert::RemoteSilent { .. })),
        "{alerts:?}"
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0, "reclaimed"));
    let mut again = admit("Remote four", "k8").unwrap().expect("admitted");
    again.sending("corr-9").unwrap();
    again.started("corr-8", Some(&thread("thr_b8")));
    work_ledger::with(&host, |l| {
        assert_eq!(l.running(&b), 1, "the replayed worker may still run");
        assert!(l.entry_for_thread(&thread("thr_b8")).is_some());
    });
    work_ledger::remote_reported(
        &host,
        "corr-8",
        &thread("thr_b8"),
        OriginReportStatus::Completed,
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));
    // Kept on disk.
    let stored = WorkLedger::load(&work_ledger::path(&host)).unwrap();
    assert!(stored.entries.is_empty(), "{:?}", stored.entries);

    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// Review R1 (P1): a remote start whose frame may have left is never taken over by a later call
/// for the same work, however long its answer takes: that call joins it, and the first frame's
/// report still settles it. Nor is one a call here still holds. Only a start with nothing sent
/// and no call under way (it died with a restart) is presumed lost after the stall window.
#[test]
fn a_remote_start_with_a_frame_out_is_not_presumed_lost() {
    let mut l = WorkLedger::default();
    let b = bot("b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    assert!(l.remote_sending(&b, "r1", "corr-1").unwrap());
    assert_eq!(
        l.request(remote_req("Remote one", "r2"), T0 + 20 * MIN),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    let e = l.entries.iter().find(|e| e.remote.is_some()).unwrap();
    assert_eq!(e.request_id.as_deref(), Some("r1"));
    assert_eq!(e.remote.as_ref().unwrap().correlations, ["corr-1"]);
    assert_eq!(
        l.remote_report("corr-1", &thread("thr_b1"), true, T0 + 21 * MIN),
        Some(RemoteSettled::Done(None))
    );

    assert_eq!(
        l.request(remote_req("Remote two", "r3"), T0),
        start_key("Remote two")
    );
    assert_eq!(
        l.request_with(remote_req("Remote two", "r4"), T0 + 20 * MIN, |id| id
            == "r3"),
        Admission::JoinedNote {
            existing_thread_id: None
        },
        "a call here still holds it"
    );
    assert_eq!(
        l.request(remote_req("Remote two", "r5"), T0 + 20 * MIN),
        start_key("Remote two")
    );
    let e = l
        .entries
        .iter()
        .find(|e| e.work_key == "remote two")
        .unwrap();
    assert_eq!(e.request_id.as_deref(), Some("r5"));
    assert_eq!(l.running(&b), 1);
}

/// Review R1/R2 (P2): every frame whose answer was lost may be the one running on the peer,
/// so none is forgotten; past the bound a further frame is refused until a report settles it.
#[test]
fn unanswered_frames_are_bounded_and_never_forgotten() {
    let mut l = WorkLedger::default();
    let b = bot("b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    for i in 1..=work_ledger::REMOTE_CORRELATIONS_MAX {
        assert!(l.remote_sending(&b, "r1", &format!("corr-{i}")).unwrap());
    }
    assert!(l.remote_sending(&b, "r1", "corr-extra").is_err());
    let c = &l.entries[0].remote.as_ref().unwrap().correlations;
    assert_eq!(c.len(), work_ledger::REMOTE_CORRELATIONS_MAX);
    assert!(!c.iter().any(|c| c == "corr-extra"));
    // Any of them settles it, the last as well as the first.
    let last = format!("corr-{}", work_ledger::REMOTE_CORRELATIONS_MAX);
    assert_eq!(
        l.remote_report(&last, &thread("thr_b1"), true, T0 + 1),
        Some(RemoteSettled::Done(None))
    );
}
