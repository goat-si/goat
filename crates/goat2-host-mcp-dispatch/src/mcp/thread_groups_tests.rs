//! `thread_group.*` and `thread.force_stop` on one host (P15-6). The three-machine spawn runs over Pen 2 in
//! goat2-host `tests/remote_dispatch_pen2/thread_groups.rs`.

use super::*;
use crate::HostMcp as _;
use crate::api::OrchestrationUi as _;
use crate::core::mcp_ops::task_cancel_pending_start_tests::{
    Fixture, HANG_GUARD, fixture, send_input, send_input_as, worker_of,
};
use crate::engine::fake::FakeCall;
use goat2_contracts::{ClientFrame, InputMode, LogEvent, RunOutcome};

async fn call(fx: &Fixture, path: &str, args: Value) -> SurfaceResult {
    fx.host
        .mcp()
        .dispatch_extra(&fx.caller, path, args)
        .await
        .expect("handled")
}

fn value(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok, got {other:?}"),
    }
}

fn reason(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        other => panic!("expected an error, got {other:?}"),
    }
}

/// Waits until the engine has the turn of `thread`'s active run and returns the run. Before that
/// the start waits on real git processes, while the paused clock runs through a stop's deadlines.
async fn active_run(fx: &Fixture, thread: &ThreadId) -> goat2_contracts::RunId {
    let started = || !fx.fake.turn_texts(thread).is_empty();
    eventually("the turn starts", started).await;
    let card = fx.host.store().card(thread).expect("the thread's card");
    card.active_run_id.expect("an active run")
}

fn force_shutdowns(fx: &Fixture, thread: &ThreadId) -> usize {
    fx.fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::ForceShutdown { thread_id, .. } if thread_id == thread))
        .count()
}

fn run_finished(fx: &Fixture, thread: &ThreadId) -> Vec<goat2_contracts::RunFinished> {
    fx.host
        .store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RunFinished(done) => Some(done),
            _ => None,
        })
        .collect()
}

fn thread_count(fx: &Fixture) -> usize {
    fx.host.store().cards().len()
}

/// Waits (bounded) until `done` holds.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(HANG_GUARD, async {
        while !done() {
            // discipline-allow: test-fixed-sleep poll step of a bounded wait (HANG_GUARD, paused clock) for a state the actor or the audit reports, never a fixed-sleep read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

fn audit_statuses(fx: &Fixture) -> Vec<String> {
    store(&fx.host)
        .unwrap()
        .force_stop_audit(10)
        .iter()
        .map(|a| a.status.as_str().to_owned())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn force_stop_ends_the_run_holds_the_queue_tears_the_engine_down_and_audits() {
    let fx = fixture(|_| {}).await;
    send_input(&fx.host, &fx.child).await;
    let run = active_run(&fx, &fx.child).await;
    // Queued behind the run before the stop: the stop holds it.
    send_input_as(&fx.host, &fx.child, "queued-before-stop", "next step").await;

    let first = value(
        call(
            &fx,
            "thread.force_stop",
            json!({
                "threadId": fx.child, "reason": "wedged for 20 minutes", "clientRequestId": "fs-1"
            }),
        )
        .await,
    );
    assert_eq!(first["status"], "stopped", "{first}");
    assert_eq!(first["audit"]["stoppedRunId"], json!(run));
    assert_eq!(first["audit"]["by"], json!(fx.parent));
    assert_eq!(first["audit"]["hadRun"], true);
    assert_eq!(
        force_shutdowns(&fx, &fx.child),
        1,
        "the engine's hard teardown ran"
    );
    let done = run_finished(&fx, &fx.child);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].outcome, RunOutcome::Interrupted);
    assert!(
        done[0]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("force stopped: wedged")),
        "{:?}",
        done[0]
    );
    assert!(
        fx.host
            .store()
            .card(&fx.child)
            .unwrap()
            .active_run_id
            .is_none()
    );

    // The queue is held: the follow-up queued before the stop waits instead of starting a run.
    assert!(
        fx.host.is_queue_held(&fx.child),
        "a force stop holds the queue"
    );
    assert_eq!(
        fx.fake.turn_texts(&fx.child).len(),
        1,
        "no turn starts after a force stop"
    );

    // A repeat (the person's, so no caller run is fenced) is a clean no-op answer, audited too.
    let again = force_stop_local(
        &fx.host,
        serde_json::from_value(json!({"threadId": fx.child})).unwrap(),
        "person",
    )
    .await
    .expect("a repeat answers");
    assert_eq!(again.status.as_str(), "already_stopped", "{again:?}");
    assert_eq!(
        force_shutdowns(&fx, &fx.child),
        1,
        "nothing left to tear down"
    );
    let audit = store(&fx.host).unwrap().force_stop_audit(10);
    assert_eq!(
        audit.iter().map(|a| a.status.as_str()).collect::<Vec<_>>(),
        ["stopped", "already_stopped"]
    );
    assert_eq!(audit[0].reason.as_deref(), Some("wedged for 20 minutes"));
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn force_stop_answers_when_the_engine_never_stops() {
    let fx = fixture(|_| {}).await;
    send_input(&fx.host, &fx.child).await;
    active_run(&fx, &fx.child).await;
    fx.fake.hang_shutdown(&fx.child);
    let answer = tokio::time::timeout(
        HANG_GUARD,
        call(
            &fx,
            "thread.force_stop",
            json!({"threadId": fx.child, "clientRequestId": "fs-hang"}),
        ),
    )
    .await
    .expect("a force stop never hangs");
    assert_eq!(value(answer)["status"], "stopped");
    assert!(
        fx.host
            .store()
            .card(&fx.child)
            .unwrap()
            .active_run_id
            .is_none()
    );
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_force_stop_for_an_earlier_run_leaves_the_current_run_alone() {
    let fx = fixture(|_| {}).await;
    send_input(&fx.host, &fx.child).await;
    let run = active_run(&fx, &fx.child).await;
    let late = value(
        call(&fx, "thread.force_stop", json!({
            "threadId": fx.child, "runId": "run-that-already-ended", "clientRequestId": "fs-late"
        }))
        .await,
    );
    assert_eq!(late["status"], "already_stopped", "{late}");
    assert_eq!(force_shutdowns(&fx, &fx.child), 0, "nothing was torn down");
    assert_eq!(
        fx.host.store().card(&fx.child).unwrap().active_run_id,
        Some(run.clone())
    );
    // The actor checks the run again when it takes the stop (a run that ended after the caller looked).
    let (tx, rx) = tokio::sync::oneshot::channel();
    let other = goat2_contracts::RunId::new("run-that-ended-meanwhile");
    assert!(fx.host.send(
        &fx.child,
        Msg::ForceStop("force stopped".into(), Some(other), tx)
    ));
    assert_eq!(rx.await, Ok(false), "a stop for another run stops nothing");
    assert_eq!(force_shutdowns(&fx, &fx.child), 0, "nothing was torn down");
    assert_eq!(
        fx.host.store().card(&fx.child).unwrap().active_run_id,
        Some(run.clone())
    );
    let fenced = value(
        call(
            &fx,
            "thread.force_stop",
            json!({"threadId": fx.child, "runId": run, "clientRequestId": "fs-now"}),
        )
        .await,
    );
    assert_eq!(fenced["status"], "stopped", "{fenced}");
    // A repeat of the same keyed call answers what the first did, without a new stop or audit line.
    let repeat = value(
        call(
            &fx,
            "thread.force_stop",
            json!({"threadId": fx.child, "runId": run, "clientRequestId": "fs-now"}),
        )
        .await,
    );
    assert_eq!(repeat, fenced);
    assert_eq!(audit_statuses(&fx), ["already_stopped", "stopped"]);
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_busy_thread_has_its_engine_torn_down_from_outside_and_its_pending_stop_audited_later() {
    let fx = fixture(|_| {}).await;
    send_input(&fx.host, &fx.child).await;
    let run = active_run(&fx, &fx.child).await;
    let (steer_hold, steer) = busy_with_a_steer(&fx).await;

    let answer = tokio::time::timeout(
        HANG_GUARD,
        force_stop_local(
            &fx.host,
            serde_json::from_value(json!({"threadId": fx.child, "runId": run})).unwrap(),
            "person",
        ),
    )
    .await
    .expect("a force stop never hangs")
    .expect("it answers");
    assert_eq!(answer.status.as_str(), "pending", "{answer:?}");
    assert!(answer.audit.had_session);
    assert_eq!(answer.audit.stopped_run_id, Some(run.clone()));
    assert_eq!(
        force_shutdowns(&fx, &fx.child),
        1,
        "the engine was torn down from outside the busy actor"
    );
    assert_eq!(audit_statuses(&fx), ["pending"]);

    // The engine answers at last: the actor takes the stop and the audit gets its outcome.
    steer_hold.release();
    eventually("the late audit line", || audit_statuses(&fx).len() == 2).await;
    let audit = store(&fx.host).unwrap().force_stop_audit(10);
    assert_eq!(audit_statuses(&fx), ["pending", "stopped"]);
    assert_eq!(audit[1].audit_id, audit[0].audit_id);
    assert_eq!(audit[1].stopped_run_id, Some(run));
    assert!(
        fx.host
            .store()
            .card(&fx.child)
            .unwrap()
            .active_run_id
            .is_none()
    );
    let done = run_finished(&fx, &fx.child);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].outcome, RunOutcome::Interrupted);
    let _ = steer.await;
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn force_stop_reaches_only_the_callers_own_children_but_the_person_reaches_any() {
    let fx = fixture(|_| {}).await;
    let stranger = worker_of(
        &fx.host,
        &fx.dir,
        &ThreadId::new("someone-else"),
        "Not yours",
    );
    let refused = call(
        &fx,
        "thread.force_stop",
        json!({
            "threadId": stranger, "clientRequestId": "fs-other"
        }),
    )
    .await;
    assert_eq!(reason(&refused), "not_your_child");
    assert!(
        store(&fx.host).unwrap().force_stop_audit(10).is_empty(),
        "a refusal stops nothing"
    );

    let stop = |thread: &ThreadId| -> OrchestrationRequest {
        serde_json::from_value(
            json!({"op": "force_stop", "input": {"threadId": thread, "reason": "cleanup"}}),
        )
        .unwrap()
    };
    let person = fx
        .host
        .mcp()
        .person_orchestration("ui-stop-1", stop(&stranger))
        .await
        .expect("the person may stop any thread")
        .force_stop
        .unwrap();
    assert_eq!(person.status.as_str(), "already_stopped");
    assert_eq!(person.audit.by, "person");
    let replay = fx
        .host
        .mcp()
        .person_orchestration("ui-stop-1", stop(&stranger))
        .await
        .unwrap()
        .force_stop
        .unwrap();
    assert_eq!(
        replay.audit.audit_id, person.audit.audit_id,
        "a repeat of the key answers the first stop"
    );
    assert_eq!(
        store(&fx.host).unwrap().force_stop_audit(10).len(),
        1,
        "and writes no second audit line"
    );
    let missing = fx
        .host
        .mcp()
        .person_orchestration("ui-stop-2", stop(&ThreadId::new("no-such-thread")))
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "thread_not_found");
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn spawn_groups_the_parent_with_the_children_that_started() {
    let fx = fixture(|_| {}).await;
    let result = value(
        call(
            &fx,
            "thread_group.spawn",
            json!({
                "title": "Release",
                "tasks": [
                    {"task": "Run the Linux tests", "title": "Linux"},
                    {"task": "Check the docs", "title": "Docs"},
                    {"task": "Build elsewhere", "target": {"host": "nowhere"}}
                ],
                "clientRequestId": "spawn-1"
            }),
        )
        .await,
    );
    assert_eq!(result["rolledBack"], false);
    assert_eq!(result["spawned"].as_array().unwrap().len(), 2, "{result}");
    assert_eq!(result["failed"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["failed"][0]["index"], 2);
    let group: ThreadGroup = serde_json::from_value(result["group"].clone()).unwrap();
    assert_eq!(group.title.as_deref(), Some("Release"));
    assert_eq!(group.created_by, fx.parent.as_str());
    assert!(group.rollback_on_empty);
    let roles: Vec<_> = group.members.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["parent", "child", "child"]);
    for member in &group.members[1..] {
        let card = fx
            .host
            .store()
            .card(&member.thread_id)
            .expect("the child exists here");
        assert_eq!(card.parent.map(|p| p.thread_id), Some(fx.parent.clone()));
    }
    // A task keyed as the spawn keyed its first child starts no second child.
    let before = thread_count(&fx);
    let _ = call(&fx, "thread_group.spawn", json!({
        "tasks": [{"task": "Run the Linux tests", "title": "Linux", "clientRequestId": "spawn-1/0"}],
        "clientRequestId": "spawn-1b"
    }))
    .await;
    assert_eq!(
        before,
        thread_count(&fx),
        "the derived child key dedupes the child"
    );
    // The same spawn repeated (an answer lost on the way) finds its group and starts no child again.
    let groups = store(&fx.host).unwrap().list(&Default::default()).len();
    let repeat = value(
        call(
            &fx,
            "thread_group.spawn",
            json!({
                "title": "Release",
                "tasks": [
                    {"task": "Run the Linux tests", "title": "Linux"},
                    {"task": "Check the docs", "title": "Docs"},
                    {"task": "Build elsewhere", "target": {"host": "nowhere"}}
                ],
                "clientRequestId": "spawn-1"
            }),
        )
        .await,
    );
    assert_eq!(
        repeat["group"]["groupId"],
        json!(group.group_id),
        "{repeat}"
    );
    assert_eq!(
        repeat["group"]["members"].as_array().unwrap().len(),
        3,
        "{repeat}"
    );
    assert_eq!(before, thread_count(&fx), "no child starts twice");
    assert_eq!(
        store(&fx.host).unwrap().list(&Default::default()).len(),
        groups
    );
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_spawn_where_nothing_starts_leaves_no_group() {
    let fx = fixture(|_| {}).await;
    let before = store(&fx.host)
        .unwrap()
        .list(&ThreadGroupListInput::default())
        .len();
    let result = value(
        call(
            &fx,
            "thread_group.spawn",
            json!({
                "tasks": [
                    {"task": "a", "target": {"host": "nowhere"}},
                    {"task": "b", "target": {"host": "nowhere-else"}}
                ],
                "clientRequestId": "spawn-fail"
            }),
        )
        .await,
    );
    assert_eq!(result["rolledBack"], true, "{result}");
    assert!(result.get("group").is_none(), "{result}");
    assert_eq!(result["failed"].as_array().unwrap().len(), 2);
    let after = store(&fx.host)
        .unwrap()
        .list(&ThreadGroupListInput::default())
        .len();
    assert_eq!(before, after, "zero orphan groups");

    let kept = value(
        call(
            &fx,
            "thread_group.spawn",
            json!({
                "rollbackOnEmpty": false,
                "tasks": [{"task": "a", "target": {"host": "nowhere"}}],
                "clientRequestId": "spawn-keep"
            }),
        )
        .await,
    );
    assert_eq!(
        kept["rolledBack"], false,
        "rollbackOnEmpty false keeps the group"
    );
    assert_eq!(kept["group"]["members"].as_array().unwrap().len(), 1);

    let refused = call(
        &fx,
        "thread_group.spawn",
        json!({
            "tasks": [{"task": "a", "mode": "wait"}], "clientRequestId": "spawn-wait"
        }),
    )
    .await;
    assert_eq!(reason(&refused), "invalid_params");
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn only_the_maker_the_parent_or_the_person_changes_a_group() {
    let fx = fixture(|_| {}).await;
    let made = value(
        call(&fx, "thread_group.create", json!({
            "title": "Mine", "members": [{"threadId": fx.child, "role": "child"}], "clientRequestId": "c-1"
        }))
        .await,
    );
    let id = made["groupId"].as_str().unwrap().to_owned();
    assert_eq!(made["revision"], 1);
    let missing = call(
        &fx,
        "thread_group.create",
        json!({
            "members": [{"threadId": "ghost"}], "clientRequestId": "c-2"
        }),
    )
    .await;
    assert_eq!(
        reason(&missing),
        "thread_not_found",
        "a local member must exist"
    );

    // Another thread (the child) may read but not change it.
    let child_caller = Caller {
        thread_id: fx.child.clone(),
        ..fx.caller.clone()
    };
    let listed = fx
        .host
        .mcp()
        .dispatch_extra(
            &child_caller,
            "thread_group.list",
            json!({"threadId": fx.child}),
        )
        .await
        .unwrap();
    assert_eq!(value(listed)["groups"].as_array().unwrap().len(), 1);
    let refused = fx
        .host
        .mcp()
        .dispatch_extra(
            &child_caller,
            "thread_group.delete",
            json!({"groupId": id, "clientRequestId": "d-x"}),
        )
        .await
        .unwrap();
    assert_eq!(reason(&refused), "not_authorized");

    let stale = call(
        &fx,
        "thread_group.update",
        json!({
            "groupId": id, "expectedRevision": 9, "title": "Renamed", "clientRequestId": "u-1"
        }),
    )
    .await;
    assert_eq!(reason(&stale), "revision_conflict");
    let renamed = value(
        call(
            &fx,
            "thread_group.update",
            json!({
                "groupId": id, "expectedRevision": 1, "title": "Renamed", "clientRequestId": "u-2"
            }),
        )
        .await,
    );
    assert_eq!(renamed["group"]["title"], "Renamed");

    // The person deletes through the UI path, replayed by key.
    let request: OrchestrationRequest = serde_json::from_value(json!({
        "op": "delete_group", "input": {"groupId": id}
    }))
    .unwrap();
    let first = fx
        .host
        .mcp()
        .person_orchestration("ui-del", request.clone())
        .await
        .unwrap();
    let again = fx
        .host
        .mcp()
        .person_orchestration("ui-del", request)
        .await
        .unwrap();
    assert!(first.thread_group_deleted.as_ref().unwrap().deleted);
    assert!(
        again.thread_group_deleted.unwrap().deleted,
        "a repeat answers what the first did"
    );
    let read = call(&fx, "thread_group.read", json!({"groupId": id})).await;
    assert_eq!(reason(&read), "not_found");
    fx.host.shutdown().await;
}

/// Keeps the child's actor busy: it steers the run and waits on an engine that never answers the steer (until the
/// returned hold is released).
async fn busy_with_a_steer(
    fx: &Fixture,
) -> (
    crate::engine::fake::ProbeHold,
    tokio::task::JoinHandle<impl Send + 'static>,
) {
    let steer_hold = fx.fake.hold_steers();
    let host = fx.host.clone();
    let child = fx.child.clone();
    let steer = tokio::spawn(async move {
        crate::api::WsHost::command(
            &host,
            ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r-steer".into(),
                client_request_id: "steer-1".into(),
                thread_id: child,
                text: "also check the tests".into(),
                mode: InputMode::Steer,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            },
        )
        .await
    });
    eventually("the actor waits on the steer", || {
        fx.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == &fx.child))
    })
    .await;
    (steer_hold, steer)
}

#[tokio::test(start_paused = true)]
async fn a_run_already_ending_is_never_torn_down_from_outside() {
    let fx = fixture(|_| {}).await;
    send_input(&fx.host, &fx.child).await;
    let run = active_run(&fx, &fx.child).await;
    let (steer_hold, steer) = busy_with_a_steer(&fx).await;
    // The actor has begun to end the run on its own: its runtime says so before the card shows the end, and the
    // next queued run may take the session.
    fx.host.runtime_update(&fx.child, |rt| rt.stopping = true);
    let answer = tokio::time::timeout(
        HANG_GUARD,
        force_stop_local(
            &fx.host,
            serde_json::from_value(json!({"threadId": fx.child, "runId": run})).unwrap(),
            "person",
        ),
    )
    .await
    .expect("a force stop never hangs")
    .expect("it answers");
    assert_eq!(answer.status.as_str(), "pending", "{answer:?}");
    assert_eq!(
        force_shutdowns(&fx, &fx.child),
        0,
        "a run that is ending is not torn down from outside its actor"
    );
    fx.host.runtime_update(&fx.child, |rt| rt.stopping = false);
    steer_hold.release();
    eventually("the late audit line", || audit_statuses(&fx).len() == 2).await;
    let _ = steer.await;
    fx.host.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn a_group_made_under_an_earlier_machine_id_still_knows_its_local_members() {
    // A group made while this machine had another id (Pen off, then on, or a new node id): its members are on
    // this machine under the group's ownerMachine, which is no longer this machine's id now.
    let fx = fixture(|_| {}).await;
    let earlier = "machine-before";
    assert_ne!(owner_machine(&fx.host), earlier);
    let group = store(&fx.host)
        .unwrap()
        .create(
            earlier,
            "someone-else",
            serde_json::from_value(json!({
                "title": "Made earlier",
                "members": [{"threadId": fx.caller.thread_id, "role": "parent"}]
            }))
            .unwrap(),
            false,
            "2026-12-13T00:00:00Z",
            None,
        )
        .unwrap();
    assert_eq!(group.members[0].machine_id, earlier);

    let renamed = call(
        &fx,
        "thread_group.update",
        json!({"groupId": group.group_id, "title": "Renamed by its parent"}),
    )
    .await;
    assert_eq!(
        value(renamed)["group"]["title"],
        "Renamed by its parent",
        "the parent stays the parent after this machine's id changed"
    );

    let missing = json!({"groupId": group.group_id, "addMembers": [{"machineId": earlier, "threadId": "no-such-thread"}]});
    let refused = call(&fx, "thread_group.update", missing.clone()).await;
    assert_eq!(
        reason(&refused),
        "thread_not_found",
        "a member under the group's machine is local and must exist here"
    );
    let person = fx
        .host
        .mcp()
        .person_orchestration(
            "ui-add-missing",
            serde_json::from_value(json!({"op": "update_group", "input": missing})).unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(person.reason, "thread_not_found");
    assert_eq!(
        store(&fx.host)
            .unwrap()
            .get(&group.group_id)
            .unwrap()
            .members
            .len(),
        1,
        "nothing was added"
    );
    fx.host.shutdown().await;
}
