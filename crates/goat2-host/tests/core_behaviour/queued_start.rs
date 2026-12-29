//! queued_run.start: one queued input of a stopped thread starts now, alone, through the normal
//! start path; the Stop hold stays for the other queued inputs (v1 Orchestrator.ts:12370-12400
//! @916b5ccc1b2). Every refusal comes before any effect.

use super::*;
use goat2_contracts::{InputId, RunId};

async fn stop(t: &T, id: &ThreadId, key: &str) {
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
}

async fn queue(t: &T, id: &ThreadId, key: &str) -> InputId {
    send(t, id, key, key, InputMode::Followup)
        .await
        .input_id
        .unwrap()
}

async fn start(t: &T, id: &ThreadId, input: &InputId) -> Result<Option<RunId>, &'static str> {
    t.host
        .start_queued_input(id, input)
        .await
        .map(|s| s.run_id)
        .map_err(|r| r.code.as_str())
}

fn queued(t: &T, id: &ThreadId) -> Vec<InputId> {
    let fold = t.host.store().fold(id).unwrap();
    fold.queued_inputs
        .iter()
        .map(|q| q.input_id.clone())
        .collect()
}

/// Three inputs queued behind a running turn, then Stop: the run ends, the three stay held.
async fn stopped_with_three(t: &T, key: &str) -> (ThreadId, [InputId; 3]) {
    let id = start_user_thread(t, key, Some("first")).await;
    eventually("running", || running(t, &id)).await;
    let a = queue(t, &id, &format!("{key}-a")).await;
    let b = queue(t, &id, &format!("{key}-b")).await;
    let c = queue(t, &id, &format!("{key}-c")).await;
    stop(t, &id, &format!("{key}-stop")).await;
    eventually("stopped", || {
        count(t, &id, "run.finished") == 1 && !running(t, &id)
    })
    .await;
    (id, [a, b, c])
}

#[tokio::test]
async fn a_stopped_thread_starts_the_selected_queued_input_alone_and_stays_held() {
    let t = setup(manual()).await;
    let (id, [a, b, c]) = stopped_with_three(&t, "qs").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(turns(&t, &id).len(), 1, "held: nothing started");
    let run = start(&t, &id, &b)
        .await
        .unwrap()
        .expect("its run.started is written");
    assert!(events(&t, &id).iter().any(
        |e| matches!(e, LogEvent::RunStarted(r) if r.run_id == run && r.input_ids == [b.clone()])
    ));
    eventually("second turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![b.to_string()]);
    assert_eq!(start(&t, &id, &a).await, Err("thread_running"));
    t.fake.finish_turn(&id, "done");
    eventually("finished", || count(&t, &id, "run.finished") == 2).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(turns(&t, &id).len(), 2, "the hold stays for the rest");
    assert_eq!(queued(&t, &id), [a, c]);
    // Delivered inputs are stale selections.
    assert_eq!(start(&t, &id, &b).await, Err("not_queued"));
    let first = InputId::new(turns(&t, &id)[0][0].clone());
    assert_eq!(start(&t, &id, &first).await, Err("not_queued"));
}

#[tokio::test]
async fn a_queued_start_needs_a_stop_hold_and_a_still_queued_input() {
    let t = setup(manual()).await;
    // Idle without a Stop hold: refused before the input is even looked at.
    let idle = start_user_thread(&t, "qs-idle", Some("first")).await;
    eventually("running", || running(&t, &idle)).await;
    let first = InputId::new(turns(&t, &idle)[0][0].clone());
    t.fake.finish_turn(&idle, "done");
    eventually("idle", || count(&t, &idle, "run.finished") == 1).await;
    assert_eq!(start(&t, &idle, &first).await, Err("thread_running"));
    // Cancelled while stopped.
    let (id, [a, _, _]) = stopped_with_three(&t, "qs-cancel").await;
    t.host
        .command(ClientFrame::CancelQueued {
            machine: None,
            req_id: "r".into(),
            client_request_id: "qs-cancel-x".into(),
            thread_id: id.clone(),
            input_id: a.clone(),
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    assert_eq!(start(&t, &id, &a).await, Err("not_queued"));
    assert_eq!(turns(&t, &id).len(), 1);
}

#[tokio::test]
async fn a_queued_start_is_refused_behind_a_resend_hold() {
    let t = setup(FakeScript {
        fail_start: Some("no engine".into()),
        ..manual()
    })
    .await;
    let id = start_user_thread(&t, "qs-resend", Some("first")).await;
    eventually("resend request", || {
        let fold = t.host.store().fold(&id).unwrap();
        fold.open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
    })
    .await;
    let a = queue(&t, &id, "qs-resend-a").await;
    stop(&t, &id, "qs-resend-stop").await;
    assert_eq!(start(&t, &id, &a).await, Err("resend_held"));
}

#[tokio::test]
async fn a_fenced_thread_refuses_a_queued_start_first() {
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let id = start_user_thread(&t, "qs-fence", None).await;
    *fail_type.lock().unwrap() = Some("run.started");
    let a = t
        .host
        .command(send_frame(&id, "qs-fence-1", InputMode::Followup))
        .await
        .unwrap()
        .input_id
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    *fail_type.lock().unwrap() = None;
    assert_eq!(start(&t, &id, &a).await, Err("restart_required"));
}

async fn cancel(t: &T, id: &ThreadId, input: &InputId, key: &str) {
    t.host
        .command(ClientFrame::CancelQueued {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            input_id: input.clone(),
            expected_queue_revision: None,
        })
        .await
        .unwrap();
}

/// A stopped thread whose only run slot another thread holds: a queued start of `b` is accepted
/// and waits for the slot (runId none). Returns the thread, its inputs and the slot holder.
async fn picked_and_waiting(t: &T, key: &str) -> (ThreadId, [InputId; 3], ThreadId) {
    let (id, inputs) = stopped_with_three(t, key).await;
    let blocker = start_user_thread(t, &format!("{key}-blocker"), Some("busy")).await;
    eventually("blocker running", || running(t, &blocker)).await;
    assert_eq!(
        start(t, &id, &inputs[1]).await,
        Ok(None),
        "waits for the slot"
    );
    (id, inputs, blocker)
}

/// Once the thread is stopped and idle again, a queued start of `input` is accepted; until then
/// it answers thread_running (the slot just freed and the thread may still be settling).
async fn start_when_stopped(
    t: &T,
    id: &ThreadId,
    input: &InputId,
) -> Result<Option<RunId>, &'static str> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match start(t, id, input).await {
            Err("thread_running") if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}

/// Review r1 P2: the picked input is cancelled while its start waits for a slot. When the slot
/// frees nothing starts, and the thread is stopped again: another queued input can be started.
#[tokio::test]
async fn a_pick_cancelled_while_it_waits_starts_nothing_and_the_thread_is_stopped_again() {
    let t = setup_with(manual(), |o| o.max_runs = Some(1)).await;
    let (id, [a, b, c], blocker) = picked_and_waiting(&t, "qs-wait-cancel").await;
    cancel(&t, &id, &b, "qs-wait-cancel-x").await;
    t.fake.finish_turn(&blocker, "done");
    eventually("blocker finished", || {
        count(&t, &blocker, "run.finished") == 1
    })
    .await;
    assert_eq!(start_when_stopped(&t, &id, &a).await.map(|_| ()), Ok(()));
    eventually("second turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(
        turns(&t, &id)[1],
        vec![a.to_string()],
        "the cancelled pick never ran"
    );
    // The host takes an input out of the queue once the engine accepted its turn, after the fake recorded that turn.
    eventually("a delivered", || !queued(&t, &id).contains(&a)).await;
    assert_eq!(queued(&t, &id), [c]);
}

/// A Stop while the picked start waits for a slot: the start does not happen, every input stays
/// queued under the hold, and a later queued start works.
#[tokio::test]
async fn a_stop_while_the_pick_waits_keeps_every_input_queued() {
    let t = setup_with(manual(), |o| o.max_runs = Some(1)).await;
    let (id, [a, b, c], blocker) = picked_and_waiting(&t, "qs-wait-stop").await;
    stop(&t, &id, "qs-wait-stop-2").await;
    t.fake.finish_turn(&blocker, "done");
    eventually("blocker finished", || {
        count(&t, &blocker, "run.finished") == 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(turns(&t, &id).len(), 1, "the stopped pick started nothing");
    assert_eq!(queued(&t, &id), [a.clone(), b, c]);
    assert_eq!(start_when_stopped(&t, &id, &a).await.map(|_| ()), Ok(()));
    eventually("second turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![a.to_string()]);
}

/// A Stop hold restored after a restart (the persisted held queue) still lets queued_run.start
/// start the one selected input; the hold stays for the rest.
#[tokio::test]
async fn a_hold_restored_after_a_restart_still_starts_the_selected_input_alone() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, [a, b, c]) = first_generation(path.clone(), |t| {
        Box::pin(async move { stopped_with_three(&t, "qs-restart").await })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(turns(&t, &id).is_empty(), "held across the restart");
    assert_eq!(queued(&t, &id), [a.clone(), b.clone(), c.clone()]);
    start(&t, &id, &b).await.unwrap();
    eventually("b runs", || turns(&t, &id).len() == 1).await;
    assert_eq!(turns(&t, &id)[0], vec![b.to_string()], "b alone");
    t.fake.finish_turn(&id, "done");
    eventually("b finished", || count(&t, &id, "run.finished") == 2).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        turns(&t, &id).len(),
        1,
        "the restored hold stays for the rest"
    );
    assert_eq!(queued(&t, &id), [a, c]);
    drop(keep);
}

/// A thread deleted while a queued start's engine start is in flight answers that start at once
/// (thread_not_found); it never waits for the engine start (review r2 P2).
#[tokio::test]
async fn a_queued_start_whose_engine_start_is_in_flight_settles_when_the_thread_is_deleted() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, [_, b, _]) = first_generation(path.clone(), |t| {
        Box::pin(async move { stopped_with_three(&t, "qs-delete").await })
    });
    // After a restart no session is left, so the queued start needs an engine start: held.
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    t.fake.hold_starts(true);
    let host = t.host.clone();
    let (thread, input) = (id.clone(), b.clone());
    let pending = tokio::spawn(async move {
        host.start_queued_input(&thread, &input)
            .await
            .map(|s| s.run_id)
            .map_err(|r| r.code.as_str())
    });
    eventually("engine start in flight", || t.fake.starts_in_flight() == 1).await;
    t.host.delete_thread(&id).await.unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(5), pending)
        .await
        .expect("answered without waiting for the engine start")
        .unwrap();
    assert_eq!(answer, Err("thread_not_found"));
    t.fake.hold_starts(false);
    drop(keep);
}
