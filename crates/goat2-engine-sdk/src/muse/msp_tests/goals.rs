//! The native goal, and stopping one subagent or workflow.

use goat2_contracts::GoalControlAction::{self, Clear, Pause, Resume};
use goat2_contracts::ProviderGoalStatus;
use goat2_engine_api::{EngineError, TurnOutcome};

use super::*;

fn goal(status: &str) -> Value {
    json!({ "objective": format!("ship {SECRET}"), "status": status, "percentComplete": 40 })
}

fn changed(goal: Value) -> Value {
    json!({ "method": "session/goalChanged", "params": { "sessionId": "$sessionId", "goal": goal } })
}

fn goals(events: &[EngineEvent]) -> Vec<Option<ProviderGoalStatus>> {
    let goal = |event: &EngineEvent| match event {
        EngineEvent::GoalUpdated { goal } => Some(goal.as_ref().map(|goal| goal.status.clone())),
        _ => None,
    };
    events.iter().filter_map(goal).collect()
}

fn is_goal(event: &EngineEvent) -> bool {
    matches!(event, EngineEvent::GoalUpdated { .. })
}

#[tokio::test]
async fn a_goal_is_shown_during_and_after_a_turn_once_per_change_and_scrubbed() {
    let foreign = json!({ "method": "session/goalChanged", "params": { "sessionId": "other", "goal": goal("blocked") } });
    let fixture = Fixture::new(json!({
        "before": { "turn/start": [[changed(goal("active"))]] },
        "after": { "turn/start": [[
            changed(goal("active")), foreign, changed(json!({ "status": "active" })),
            completed(), changed(goal("completed")), changed(Value::Null),
        ]] },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let (active, complete) = (ProviderGoalStatus::Active, ProviderGoalStatus::Complete);
    assert_eq!(goals(&events), [Some(active), Some(complete), None]);
    let printed = format!("{events:?}");
    assert!(
        printed.contains("ship ") && !printed.contains(SECRET),
        "{printed}"
    );
    handle.session.shutdown().await;
}

async fn control(
    scenario: Value,
    action: GoalControlAction,
) -> Result<(Option<ProviderGoalStatus>, bool), EngineError> {
    let fixture = Fixture::new(scenario);
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let done = handle.session.goal_control(action, None).await;
    let method = match action {
        Pause => "goal/pause",
        Resume => "goal/resume",
        Clear => "goal/clear",
    };
    let sent = fixture.sent(method);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0]["commandId"].is_string() && sent[0]["sessionId"].is_string());
    handle.session.shutdown().await;
    done.map(|done| {
        assert_eq!(done.resumed_turn_id, None);
        assert!(!format!("{:?}", done.goal).contains(SECRET));
        (done.goal.map(|goal| goal.status), done.cleared)
    })
}

#[tokio::test]
async fn pause_resume_and_clear_answer_with_the_goal_muse_reports() {
    let snapshot = |goal: Value| json!({ "session/read": { "history": { "mode": "snapshot", "snapshot": { "state": { "goal": goal } } } } });
    let refused = |method: &str| json!({ method: "commandRejected" });
    let paused = Some(ProviderGoalStatus::Paused);
    let active = Some(ProviderGoalStatus::Active);
    for (what, scenario, action, wanted) in [
        (
            "pause",
            json!({ "after": { "goal/pause": [[changed(goal("paused"))]] } }),
            Pause,
            (paused.clone(), false),
        ),
        (
            "clear",
            json!({ "after": { "goal/clear": [[changed(Value::Null)]] } }),
            Clear,
            (None, true),
        ),
        (
            "resume",
            json!({ "after": { "goal/resume": [[changed(goal("active"))]] } }),
            Resume,
            (active, false),
        ),
        // A resumed session was never told its goal, and a goal already there is not reported again.
        (
            "read",
            json!({ "results": snapshot(goal("paused")) }),
            Pause,
            (paused.clone(), false),
        ),
        // A person's stop can pause the goal in Muse before GOAT asks.
        (
            "already",
            json!({ "errors": refused("goal/pause"), "results": snapshot(goal("paused")) }),
            Pause,
            (paused, false),
        ),
        (
            "none",
            json!({ "errors": refused("goal/clear"), "results": snapshot(Value::Null) }),
            Clear,
            (None, false),
        ),
    ] {
        assert_eq!(control(scenario, action).await.unwrap(), wanted, "{what}");
    }
    let resume = json!({ "errors": refused("goal/resume"), "results": snapshot(goal("complete")) });
    let answer = control(resume, Resume).await;
    assert!(
        matches!(answer, Err(EngineError::NotAllowed(_))),
        "{answer:?}"
    );
    let old = control(
        json!({ "errors": { "goal/pause": "methodNotFound" } }),
        Pause,
    )
    .await;
    assert!(matches!(old, Err(EngineError::Unsupported(_))), "{old:?}");
    let silent = control(json!({}), Pause).await;
    assert!(
        matches!(silent, Err(EngineError::Transport(_))),
        "{silent:?}"
    );
}

#[tokio::test]
async fn a_resumed_goal_works_as_background_work_and_is_not_resumed_twice() {
    let started = json!({ "method": "turn/started", "params": { "sessionId": "$sessionId", "turnId": "goal-turn" } });
    let fixture =
        Fixture::new(json!({ "after": { "goal/resume": [[changed(goal("active")), started]] } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    handle.session.goal_control(Resume, None).await.unwrap();
    let events = until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    assert_eq!(events.iter().filter(|e| is_goal(e)).count(), 1);
    let busy = handle.session.goal_control(Resume, None).await;
    assert!(matches!(busy, Err(EngineError::NotAllowed(_))), "{busy:?}");
    assert_eq!(fixture.sent("goal/resume").len(), 1);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn one_agent_is_stopped_by_its_own_command_during_and_after_its_turn() {
    let agent = |status: &str, revision: u32| {
        let method = if status == "inProgress" {
            "item/started"
        } else {
            "item/completed"
        };
        item(
            method,
            "a",
            "subagent",
            status,
            revision,
            json!({ "subagentId": "sub", "objective": "look" }),
        )
    };
    let flow = json!({ "workflowRunId": "run", "entryId": "review", "children": [
        { "childId": "c", "attempt": 1, "status": "running", "label": "C" },
    ] });
    let fixture = Fixture::new(json!({
        "after": {
            "turn/start": [[agent("inProgress", 1), item("item/started", "w", "workflow", "inProgress", 1, flow)]],
            "subagent/stop": [[agent("cancelled", 2), completed()]],
        },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    until(&mut handle, |e| {
        matches!(e, EngineEvent::SubagentUpdate { subagent_id, .. } if subagent_id == "run:c:1")
    })
    .await;
    let child = handle.session.stop_subagent("run:c:1").await;
    assert!(
        matches!(child, Err(EngineError::Unsupported(_))),
        "{child:?}"
    );
    handle.session.stop_subagent("sub").await.unwrap();
    let events = until(&mut handle, finished).await;
    assert!(events.iter().any(
        |e| matches!(e, EngineEvent::SubagentUpdate { subagent_id, status, .. }
        if subagent_id == "sub" && *status == goat2_contracts::TurnItemStatus::Cancelled)
    ));
    // The workflow outlived its turn.
    handle.session.stop_subagent("run").await.unwrap();
    for gone in ["sub", "nobody"] {
        let answer = handle.session.stop_subagent(gone).await;
        assert!(
            matches!(answer, Err(EngineError::Unavailable(_))),
            "{answer:?}"
        );
    }
    let (stops, cancels) = (
        fixture.sent("subagent/stop"),
        fixture.sent("workflow/cancel"),
    );
    assert_eq!((stops.len(), cancels.len()), (1, 1));
    assert_eq!(
        (&stops[0]["subagentId"], &cancels[0]["workflowRunId"]),
        (&json!("sub"), &json!("run"))
    );
    handle.session.shutdown().await;
}
fn goal_frame(method: &str, extra: Value) -> Value {
    let mut params = json!({ "sessionId": "$sessionId", "turnId": "goal-turn" });
    let fields = extra.as_object().unwrap().clone();
    params.as_object_mut().unwrap().extend(fields);
    json!({ "method": method, "params": params })
}

#[tokio::test]
async fn a_typed_goal_is_set_in_muse_and_its_first_turn_is_the_run() {
    for (text, method) in [
        ("/goal ship it ", "goal/set"),
        (" /goal resume", "goal/resume"),
    ] {
        let fixture = Fixture::new(json!({
            "results": { method: { "status": "accepted", "turnId": "goal-turn" } },
            "after": { method: [[
                changed(goal("active")), goal_frame("turn/started", json!({})),
                goal_frame("item/completed", json!({ "item": {
                    "itemId": "answer", "turnId": "goal-turn", "kind": "agentMessage", "status": "completed",
                    "revision": 1, "text": "working on it" } })),
                goal_frame("turn/completed", json!({ "terminal": "completed" })),
            ]] },
        }));
        let mut handle = fixture.start(RuntimeMode::FullAccess).await;
        let turn = start_turn(&handle, text, RuntimeMode::FullAccess).await;
        let events = until(&mut handle, finished).await;
        assert!(events.iter().any(
            |event| matches!(event, EngineEvent::TurnStarted { turn: t, .. } if t.id == turn)
        ));
        assert!(events.iter().any(|event| completed_item(event).is_some()));
        let done = TurnOutcome::Done;
        assert_eq!(
            events.last(),
            Some(&EngineEvent::TurnFinished {
                turn_id: turn,
                outcome: done
            })
        );
        let sent = fixture.frames(method);
        assert_eq!(sent.len(), 1);
        let objective = (method == "goal/set").then_some("ship it");
        assert_eq!(sent[0]["objective"].as_str(), objective);
        assert!(fixture.frames("turn/start").is_empty());
        assert!(!handle.session.has_pending_background_work());
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_goal_command_that_starts_no_work_ends_its_run() {
    let snapshot = json!({ "history": { "mode": "snapshot", "snapshot": { "state": { "goal": goal("active") } } } });
    for (text, method, scenario) in [
        (
            "/goal",
            "session/read",
            json!({ "results": { "session/read": snapshot } }),
        ),
        (
            "/goal pause",
            "goal/pause",
            json!({ "after": { "goal/pause": [[changed(goal("paused"))]] } }),
        ),
        (
            "/goal clear",
            "goal/clear",
            json!({ "after": { "goal/clear": [[changed(Value::Null)]] } }),
        ),
        // Set, and Muse names no turn that works on it.
        (
            "/goal ship it",
            "goal/set",
            json!({ "results": { "goal/set": { "status": "accepted" } } }),
        ),
    ] {
        let fixture = Fixture::new(scenario);
        let mut handle = fixture.start(RuntimeMode::FullAccess).await;
        let turn = start_turn(&handle, text, RuntimeMode::FullAccess).await;
        let events = until(&mut handle, finished).await;
        let outcome = TurnOutcome::Done;
        let expected = EngineEvent::TurnFinished {
            turn_id: turn,
            outcome,
        };
        assert_eq!(events.last(), Some(&expected), "{text}");
        assert_eq!(fixture.frames(method).len(), 1, "{text}");
        assert!(fixture.frames("turn/start").is_empty(), "{text}");
        assert!(!handle.session.has_pending_background_work(), "{text}");
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_refused_goal_is_declined_and_the_next_prompt_runs() {
    for (kind, reason) in [
        ("methodNotFound", "goals need a newer Muse"),
        ("commandRejected", "Muse did not take the goal"),
    ] {
        let fixture = Fixture::new(json!({
            "errors": { "goal/set": kind }, "after": { "turn/start": [[completed()]] },
        }));
        let mut handle = fixture.start(RuntimeMode::FullAccess).await;
        let settings = settings(RuntimeMode::FullAccess);
        let refused = handle.session.start_turn(input("/goal ship it"), &settings);
        assert_eq!(
            refused.await,
            TurnStartResult::Declined {
                reason: reason.into()
            }
        );
        // Only the command itself is one.
        start_turn(&handle, "/goals are good", RuntimeMode::FullAccess).await;
        until(&mut handle, finished).await;
        assert_eq!(fixture.frames("turn/start").len(), 1);
        handle.session.shutdown().await;
    }
}
async fn sent(fixture: &Fixture, method: &str) {
    let deadline = std::time::Instant::now() + WAIT;
    while fixture.frames(method).is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "{method} was not sent"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_goal_taken_over_by_running_work_is_stopped_once() {
    let wake = frame("turn/started", json!({ "turnId": "wake" }));
    let fixture = Fixture::new(json!({
        "results": { "goal/set": { "status": "accepted", "turnId": "wake" } },
        "after": { "turn/start": [[completed(), wake]] },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "hello", RuntimeMode::FullAccess).await;
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let turn = start_turn(&handle, "/goal ship it", RuntimeMode::FullAccess).await;
    handle.session.interrupt(&turn).await.unwrap();
    let events = until(&mut handle, finished).await;
    let outcome = TurnOutcome::Interrupted;
    let expected = EngineEvent::TurnFinished {
        turn_id: turn,
        outcome,
    };
    assert_eq!(events.last(), Some(&expected));
    let stops = fixture.frames("turn/interrupt");
    assert_eq!(stops.len(), 1, "{stops:?}");
    assert_eq!(stops[0]["turnId"], "wake");
    handle.session.shutdown().await;
}

/// Muse has the change by then. A run reported as stopped before it lands would let the next command overtake it.
#[tokio::test]
async fn a_stop_while_muse_answers_a_goal_command_waits_for_the_answer() {
    let settings = settings(RuntimeMode::FullAccess);
    for (text, method) in [
        ("/goal pause", "goal/pause"),
        ("/goal clear", "goal/clear"),
        ("/goal ship it", "goal/set"),
    ] {
        let fixture = Fixture::new(json!({
            "delayMs": { method: 1500 },
            "after": {
                "goal/pause": [[changed(goal("paused"))]], "goal/clear": [[changed(Value::Null)]],
                "goal/set": [[changed(goal("active"))]],
            },
            "results": { "goal/set": { "status": "accepted" } },
        }));
        let mut handle = fixture.start(RuntimeMode::FullAccess).await;
        let stop = async {
            sent(&fixture, method).await;
            handle.session.interrupt("").await.unwrap();
            // The change is still Muse's to answer, so nothing else may start.
            assert!(handle.session.has_pending_background_work(), "{text}");
        };
        let (started, ()) = tokio::join!(handle.session.start_turn(input(text), &settings), stop);
        let TurnStartResult::Accepted { turn_id } = started else {
            panic!("{text}: {started:?}")
        };
        let events = until(&mut handle, finished).await;
        let outcome = TurnOutcome::Interrupted;
        let expected = EngineEvent::TurnFinished { turn_id, outcome };
        assert_eq!(events.last(), Some(&expected), "{text}");
        assert!(!handle.session.has_pending_background_work(), "{text}");
        handle.session.shutdown().await;
    }
}
