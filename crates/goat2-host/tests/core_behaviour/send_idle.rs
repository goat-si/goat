//! Lane SQ: a send with no active run (or into a run a Stop already reached) is admitted to start
//! the next run (`input.accepted` `startsRun`) and never reported queued; a send behind a running
//! turn stays queued; a start that does not happen now is withdrawn (`input.changed`
//! `startsRun: false`). v1: Orchestrator.ts:5680-5694 (queue only behind a blocking run) and
//! :5563-5571 (no steer into a run a Stop reached) @916b5ccc1b2.

use super::*;
use goat2_contracts::{InputAccepted, InputId};

fn accepted(t: &T, id: &ThreadId, input: &InputId) -> InputAccepted {
    events(t, id)
        .into_iter()
        .find_map(|e| match e {
            LogEvent::InputAccepted(a) if &a.input_id == input => Some(a),
            _ => None,
        })
        .expect("accepted")
}

fn starting(t: &T, id: &ThreadId) -> Vec<String> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .starting_input_ids
        .iter()
        .map(|i| i.to_string())
        .collect()
}

fn withdrawn(t: &T, id: &ThreadId, input: &InputId) -> bool {
    events(t, id).iter().any(|e| {
        matches!(e, LogEvent::InputChanged(c) if &c.input_id == input && c.starts_run == Some(false))
    })
}

fn started_with(t: &T, id: &ThreadId, input: &InputId) -> bool {
    events(t, id)
        .iter()
        .any(|e| matches!(e, LogEvent::RunStarted(r) if r.input_ids.contains(input)))
}

#[tokio::test]
async fn an_idle_send_is_admitted_to_start_and_a_send_in_the_start_window_waits_behind_it() {
    // A cold engine: the process start is the window in which the UI used to show "Queued".
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 300,
        ..FakeScript::default()
    })
    .await;
    let id = start_user_thread(&t, "idle", None).await;
    let first = send(&t, &id, "idle-1", "hello", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(
        accepted(&t, &id, &first).starts_run,
        "an idle send starts the next run"
    );
    assert_eq!(starting(&t, &id), [first.to_string()]);
    // A person's input runs alone, so a second send in the start window waits behind the first
    // run (v1 queued it behind the preparing run): queued, not starting.
    let second = send(&t, &id, "idle-2", "and this", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    assert!(!accepted(&t, &id, &second).starts_run);
    eventually("run started", || started_with(&t, &id, &first)).await;
    assert!(starting(&t, &id).is_empty());
    // run.started is on disk before the engine's turn call (the send boundary): wait for it.
    eventually("first turn", || !turns(&t, &id).is_empty()).await;
    assert_eq!(turns(&t, &id), vec![vec![first.to_string()]]);
    t.fake.finish_turn(&id, "one");
    eventually("second run", || started_with(&t, &id, &second)).await;
}

#[tokio::test]
async fn a_send_after_a_finished_run_is_admitted_to_start() {
    let t = setup(manual()).await;
    let id = t.start_running("after", "first", "running").await;
    t.fake.finish_turn(&id, "done");
    eventually("finished", || count(&t, &id, "run.finished") == 1).await;
    let next = send(&t, &id, "after-2", "next", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &next).starts_run);
    eventually("second turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![next.to_string()]);
}

#[tokio::test]
async fn a_send_behind_a_running_turn_stays_queued() {
    let t = setup(manual()).await;
    let id = t.start_running("busy", "first", "running").await;
    let queued = send(&t, &id, "busy-1", "later", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    assert!(
        !accepted(&t, &id, &queued).starts_run,
        "behind a running turn it waits"
    );
    t.fake.push_steer_result(
        &id,
        SteerResult::Declined {
            reason: "busy".into(),
        },
    );
    let declined = send(&t, &id, "busy-2", "steer", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(
        !accepted(&t, &id, &declined).starts_run,
        "a declined steer is a queued followup"
    );
    assert!(starting(&t, &id).is_empty());
}

#[tokio::test]
async fn a_send_right_after_stop_waits_for_the_ack_and_starts_a_fresh_run() {
    let t = setup(manual()).await;
    let id = t.start_running("stop", "first", "running").await;
    t.fake.hold_interrupts(true);
    stop(&t, &id, "stop-1").await;
    // The engine has not acknowledged the Stop: the turn is still running there.
    assert!(running(&t, &id));
    let after = send(&t, &id, "stop-2", "after stop", InputMode::Steer).await;
    let input = after.input_id.unwrap();
    assert!(
        after.run_id.is_none(),
        "never steered into the stopping turn"
    );
    assert!(
        !t.fake.calls().iter().any(|c| matches!(c, FakeCall::Steer { input_ids, .. } if input_ids.contains(&input.to_string()))),
        "no steer reached the engine"
    );
    assert!(
        accepted(&t, &id, &input).starts_run,
        "it starts the next run, not a queue row"
    );
    assert_eq!(turns(&t, &id).len(), 1, "nothing starts before the ack");
    t.fake.release_interrupts(&id);
    eventually("fresh run", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![input.to_string()]);
    assert!(
        events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Interrupted))
    );
}

#[tokio::test]
async fn a_stop_inside_the_start_window_withdraws_the_start_and_holds_the_input() {
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 400,
        ..FakeScript::default()
    })
    .await;
    let id = start_user_thread(&t, "window", None).await;
    let input = send(&t, &id, "window-1", "hello", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &input).starts_run);
    stop(&t, &id, "window-stop").await;
    assert!(withdrawn(&t, &id, &input), "the start is withdrawn on disk");
    assert!(starting(&t, &id).is_empty());
    assert!(
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id == input)
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(turns(&t, &id).is_empty(), "held: nothing started");
    // The next send releases the hold: the held input runs first, the new one waits behind it.
    let next = send(&t, &id, "window-2", "go", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(!accepted(&t, &id, &next).starts_run);
    eventually("held input started", || started_with(&t, &id, &input)).await;
    assert!(!started_with(&t, &id, &next));
}

#[tokio::test]
async fn a_collect_send_is_not_admitted_to_start() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "collect", None).await;
    let collected = send(&t, &id, "collect-1", "gather", InputMode::Collect)
        .await
        .input_id
        .unwrap();
    assert!(
        !accepted(&t, &id, &collected).starts_run,
        "a collect window waits first"
    );
}

#[tokio::test]
async fn a_second_interrupt_before_the_stop_is_answered_waits_behind_the_first() {
    let t = setup(manual()).await;
    let id = t.start_running("int", "first", "running").await;
    t.fake.hold_interrupts(true);
    let a = send(&t, &id, "int-1", "stop and do a", InputMode::Interrupt)
        .await
        .input_id
        .unwrap();
    let b = send(&t, &id, "int-2", "stop and do b", InputMode::Interrupt)
        .await
        .input_id
        .unwrap();
    assert!(
        accepted(&t, &id, &a).starts_run,
        "the first interrupt goes first"
    );
    assert!(
        !accepted(&t, &id, &b).starts_run,
        "the second waits behind it"
    );
    assert_eq!(starting(&t, &id), [a.to_string()]);
    t.fake.release_interrupts(&id);
    eventually("a started", || started_with(&t, &id, &a)).await;
    assert!(!started_with(&t, &id, &b));
}

#[tokio::test]
async fn a_reorder_that_puts_another_input_first_withdraws_the_start() {
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 400,
        ..FakeScript::default()
    })
    .await;
    let id = start_user_thread(&t, "reorder", None).await;
    let a = send(&t, &id, "reorder-1", "a", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    // A collect message: it never joins a's run, so putting it first leaves a out of the next run.
    let b = send(&t, &id, "reorder-2", "b", InputMode::Collect)
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &a).starts_run);
    assert!(!accepted(&t, &id, &b).starts_run);
    t.command_ok(reorder_frame(
        id.clone(),
        "r-reorder",
        "reorder-3",
        vec![b.clone(), a.clone()],
    ))
    .await;
    eventually("a no longer heads the next run", || withdrawn(&t, &id, &a)).await;
    assert!(starting(&t, &id).is_empty());
    eventually("b started", || started_with(&t, &id, &b)).await;
    assert!(!started_with(&t, &id, &a));
}

#[tokio::test]
async fn a_reorder_of_a_persons_coalesced_followups_keeps_both_in_the_starting_run() {
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 400,
        ..FakeScript::default()
    })
    .await;
    let id = start_user_thread(&t, "reorder-co", None).await;
    let a = send(&t, &id, "reorder-co-1", "a", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let b = send(&t, &id, "reorder-co-2", "b", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &a).starts_run);
    assert!(!accepted(&t, &id, &b).starts_run);
    t.command_ok(reorder_frame(
        id.clone(),
        "r-reorder-co",
        "reorder-co-3",
        vec![b.clone(), a.clone()],
    ))
    .await;
    eventually("both started together", || started_with(&t, &id, &b)).await;
    assert!(!withdrawn(&t, &id, &a), "a still rides in the next run");
    let run = events(&t, &id)
        .into_iter()
        .find_map(|e| match e {
            LogEvent::RunStarted(r) => Some(r.input_ids),
            _ => None,
        })
        .unwrap();
    assert_eq!(run, vec![b, a], "the run keeps the person's new order");
}

#[tokio::test]
async fn an_idle_send_that_must_wait_for_a_run_slot_is_queued() {
    // Fill every run slot with other threads' turns.
    let t = setup(manual()).await;
    let mut busy = Vec::new();
    for n in 0..4 {
        let other = start_user_thread(&t, &format!("busy-{n}"), Some("work")).await;
        busy.push(other);
    }
    for other in &busy {
        eventually("busy", || running(&t, other)).await;
    }
    let id = start_user_thread(&t, "waits", None).await;
    let input = send(&t, &id, "waits-1", "hello", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(
        !accepted(&t, &id, &input).starts_run,
        "no slot: it waits, reported queued"
    );
    t.fake.finish_turn(&busy[0], "done");
    eventually("started once a slot frees", || {
        started_with(&t, &id, &input)
    })
    .await;
}

#[tokio::test]
async fn a_collect_window_that_holds_the_next_run_withdraws_the_start() {
    let t = setup(manual()).await;
    let id = t.start_running("collect-stop", "first", "running").await;
    t.fake.hold_interrupts(true);
    stop(&t, &id, "collect-stop-1").await;
    let a = send(&t, &id, "collect-stop-2", "a", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &a).starts_run);
    // A collect send opens the window (150 ms in these tests): the next run waits for it.
    send(&t, &id, "collect-stop-3", "b", InputMode::Collect).await;
    eventually("the window holds the next run: a is queued now", || {
        withdrawn(&t, &id, &a)
    })
    .await;
    assert!(starting(&t, &id).is_empty());
    t.fake.release_interrupts(&id);
    eventually("a starts after the window", || started_with(&t, &id, &a)).await;
}

#[tokio::test]
async fn a_fenced_thread_writes_no_withdrawal() {
    // Lane E's probe: a failed run.started fences the thread; its starting input must not get an
    // input.changed afterwards (the log takes no writes until restart; restart withdraws it).
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let id = start_user_thread(&t, "fence-sq", None).await;
    *fail_type.lock().unwrap() = Some("run.started");
    let input = t
        .command_ok(send_frame(&id, "fence-sq-1", InputMode::Followup))
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &input).starts_run);
    tokio::time::sleep(Duration::from_millis(200)).await;
    *fail_type.lock().unwrap() = None;
    // More messages reach the fenced actor; none of them writes a withdrawal.
    let _ = t
        .host
        .command(send_frame(&id, "fence-sq-2", InputMode::Followup))
        .await;
    stop(&t, &id, "fence-sq-stop").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!withdrawn(&t, &id, &input), "no write after the fence");
}

#[tokio::test]
async fn reordering_the_waiting_rows_keeps_the_starting_input_first() {
    // The composer lists only waiting inputs; a reorder of those never displaces the start.
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 400,
        ..FakeScript::default()
    })
    .await;
    let id = start_user_thread(&t, "rows", None).await;
    let a = send(&t, &id, "rows-1", "a", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let b = send(&t, &id, "rows-2", "b", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let c = send(&t, &id, "rows-3", "c", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    assert!(accepted(&t, &id, &a).starts_run);
    t.command_ok(reorder_frame(
        id.clone(),
        "r-rows",
        "rows-4",
        vec![c.clone(), b.clone()],
    ))
    .await;
    let order: Vec<InputId> = t
        .host
        .store()
        .fold(&id)
        .unwrap()
        .queued_inputs
        .iter()
        .map(|q| q.input_id.clone())
        .collect();
    assert_eq!(order, vec![a.clone(), c, b]);
    assert!(!withdrawn(&t, &id, &a), "a still heads the next run");
    eventually("a started", || started_with(&t, &id, &a)).await;
}

#[tokio::test]
async fn an_idle_send_that_must_wait_for_a_process_start_slot_is_queued() {
    // Run slots are free, but every process-start slot is held by other threads' cold starts
    // (held by the fake until released, so no timing decides it).
    let t = setup(manual()).await;
    t.fake.hold_starts(true);
    let others: Vec<ThreadId> = vec![
        start_user_thread(&t, "cold-1", Some("go")).await,
        start_user_thread(&t, "cold-2", Some("go")).await,
    ];
    eventually("both starts hold a slot", || t.fake.starts_in_flight() == 2).await;
    let id = start_user_thread(&t, "cold-3", None).await;
    let input = send(&t, &id, "cold-3-1", "hello", InputMode::Steer)
        .await
        .input_id
        .unwrap();
    assert!(
        !accepted(&t, &id, &input).starts_run,
        "no process-start slot free: it waits, reported queued"
    );
    t.fake.hold_starts(false);
    for other in &others {
        eventually("other running", || running(&t, other)).await;
    }
    eventually("started once a start slot frees", || {
        started_with(&t, &id, &input)
    })
    .await;
}

async fn feed(t: &T, sample: &Sample, level: goat2_host::pressure::Level) {
    for _ in 0..3 {
        t.host.pressure_reading(sample);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    eventually("pressure level", || t.host.pressure().level == level).await;
}

fn first_input(t: &T, id: &ThreadId) -> InputAccepted {
    events(t, id)
        .into_iter()
        .find_map(|e| match e {
            LogEvent::InputAccepted(a) => Some(a),
            _ => None,
        })
        .expect("accepted")
}

/// G15 (Jun, 2026-11-30 10:01-10:07 KST): with the host critical, two new threads a person sent
/// sat with no run. Under critical pressure one new run is admitted while it starts (v1
/// EffectOutbox.ts:215-219 @916b5ccc1b2). Until the engine accepts its turn the next person's
/// send waits, named as held by pressure; once the turn is accepted (owner decision 2026-11-30,
/// v1 parity) the next run starts beside it while the host is still critical and the first is
/// still running. Nothing is cancelled or withdrawn, and both runs complete.
#[tokio::test]
async fn under_critical_pressure_the_next_person_send_starts_once_the_first_turn_is_accepted() {
    use goat2_host::pressure::{Level, Settings};
    // The quiet machine's readings, then critical ones fed by hand.
    let t = setup_with(manual(), |o| {
        o.max_runs = None;
        o.pressure_settings = Settings {
            sustain: Duration::from_millis(1),
            recover: Duration::from_millis(1),
            ..Settings::default()
        };
        // Only the first reading is automatic; the rest are fed below.
        o.pressure_interval = Duration::from_secs(3600);
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let critical = Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    feed(&t, &critical, Level::Critical).await;

    // The engine has not accepted the first turn yet: it is still starting.
    let hold = t.fake.hold_all_turn_starts();
    let first = start_user_thread(&t, "crit-first", Some("hello")).await;
    let first_in = first_input(&t, &first);
    assert!(
        first_in.starts_run,
        "the one critical slot is free: it starts"
    );
    eventually("the first turn start is with the engine", || {
        t.fake.turn_starts_held_by_all() == 1
    })
    .await;

    let second = start_user_thread(&t, "crit-second", Some("who are you")).await;
    let second_in = first_input(&t, &second);
    assert!(
        !second_in.starts_run,
        "the first still starts and holds the slot: it waits, reported queued"
    );
    eventually("held by pressure, named", || {
        t.host.admission().held_by_pressure == vec![second.clone()]
    })
    .await;
    assert!(!t.host.admits_new_run(), "one starting run at a time");
    assert_eq!(t.host.admission().waiting, 1);
    assert!(
        t.host.pressure().busy_message().starts_with(&format!(
            "{}: memory",
            goat2_host_kit::pressure::Snapshot::host_busy_label()
        )),
        "the reason it waits"
    );

    // The first turn is accepted: the second run starts while the first runs, still critical.
    hold.release();
    eventually("the second run starts beside the first", || {
        running(&t, &first) && running(&t, &second)
    })
    .await;
    assert_eq!(t.host.pressure().level, Level::Critical);
    assert!(t.host.admission().held_by_pressure.is_empty());
    assert!(t.fake.finish_turn(&first, "one"));
    assert!(t.fake.finish_turn(&second, "two"));
    for (id, input) in [(&first, &first_in), (&second, &second_in)] {
        eventually("completed", || {
            events(&t, id).iter().any(
                |e| matches!(e, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Completed),
            )
        })
        .await;
        assert!(started_with(&t, id, &input.input_id));
        assert!(
            !events(&t, id).iter().any(|e| matches!(
                e,
                LogEvent::InputChanged(c) if c.cancelled == Some(true) || c.starts_run == Some(false)
            )),
            "no input cancelled or withdrawn"
        );
    }
}

#[tokio::test]
async fn turnless_cobrowsing_send_input_yields_and_handoff_takeover_arms_modes() {
    use goat2_host::engine::EngineEvent::RequestOpened as EngineRequestOpened;
    use goat2_host_screen::screen::cobrowsing::{HumanInputEvent, LoginPollOutcome};
    use serde_json::{from_value, json};
    let t = setup(manual()).await;
    let id = t.start_running("cobrowse", "start-1", "start").await;
    let other = start_user_thread(&t, "cobrowse-other", None).await;
    let hub = t.host.tab_relay().cobrowsing();
    let ev = EngineRequestOpened {
        turn_id: t.fake.active_turn(&id).unwrap(),
        key: "perm-1".into(),
        item_id: None,
        kind: RequestKind::Approval,
        summary: "Run command?".into(),
        item: None,
    };
    t.fake.emit(&id, ev);
    eventually("approval opened", || !open_requests(&t, &id).is_empty()).await;
    let appr = open_requests(&t, &id)[0].request_id.clone();
    hub.record_human_input(&id, "tab-1", HumanInputEvent::Click);
    hub.record_human_input(&other, "tab-2", HumanInputEvent::Click);
    assert!(hub.snapshot(&id, "tab-1").in_use);
    // Non-handoff approval resolution and StopThread must NOT yield browser inUse control.
    let f = resolve_frame(id.clone(), "r-a", "k-a", appr, RequestOutcome::Accept);
    t.command_ok(f).await;
    assert!(hub.snapshot(&id, "tab-1").in_use);
    stop(&t, &id, "stop-1").await;
    assert!(hub.snapshot(&id, "tab-1").in_use);
    // User SendInput immediately yields inUse on the owning thread without touching other threads.
    send(&t, &id, "send-yield", "continue", InputMode::Steer).await;
    assert!(!hub.snapshot(&id, "tab-1").in_use && hub.snapshot(&other, "tab-2").in_use);
    // Handoff takeover arms sign-in auto-return for AuthWall/TwoFactor and checkout lock for Payment.
    let cases = [
        ("handoff:auth", "tab-auth", "auth_wall", true, false),
        ("handoff:2fa", "tab-2fa", "two_factor", true, false),
        ("handoff:pay", "tab-pay", "payment", false, true),
    ];
    let mut opens = Vec::new();
    for (r, tb, need, _, _) in cases {
        let j = json!({"requestId": r, "kind": "handoff", "summary": "Handoff", "origin": "agent", "handoff": {"target": {"kind": "browser", "tabId": tb}, "title": "Finish in browser", "location": "Browser tab", "need": need}});
        opens.push(LogEvent::RequestOpened(from_value(j).unwrap()));
    }
    t.host.store().append(&id, opens).unwrap();
    for (req, tab, key, signin, checkout) in cases {
        let take = json!({"type": "handoff_take_over", "reqId": key, "clientRequestId": key, "threadId": id, "requestId": req});
        t.command_ok(from_value(take).unwrap()).await;
        let s = hub.snapshot(&id, tab);
        assert_eq!(
            (s.in_use, s.explicit_signin_handover, s.checkout_locked),
            (true, signin, checkout)
        );
    }
    let url = Some("https://example.com/done");
    let polled = hub.poll_signin_return(&id, "tab-pay", url, &json!({"elements": []}));
    assert!(polled == LoginPollOutcome::NotArmed && hub.snapshot(&id, "tab-pay").in_use);
}
