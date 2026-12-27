//! A workflow run as the host and the clients get it: the details of its updates, its finished item, and
//! what a turn of Claude's own answers.

use goat2_contracts::{WorkflowAgentState as Shown, WorkflowRunStatus};
use goat2_engine_api::SubagentUpdateDetail;

use super::workflow_tests::{CALL, Fixture, RUN, completed_items, member};
use super::*;

/// The details of every update of `id`, in order.
fn details(events: &[EngineEvent], id: &str) -> Vec<SubagentUpdateDetail> {
    let of_id = |event: &EngineEvent| match event {
        EngineEvent::SubagentUpdate {
            subagent_id,
            detail: Some(detail),
            ..
        } if subagent_id == id => Some((**detail).clone()),
        _ => None,
    };
    events.iter().filter_map(of_id).collect()
}

fn triggers(events: &[EngineEvent]) -> Vec<Option<goat2_contracts::ContinuationTrigger>> {
    let offered = |event: &EngineEvent| match event {
        EngineEvent::ContinuationRequested { trigger, .. } => Some(trigger.as_deref().cloned()),
        _ => None,
    };
    events.iter().filter_map(offered).collect()
}

fn wake(f: &Fixture) {
    f.system("init", json!({}));
}

#[test]
fn updates_carry_the_run_with_every_agent_counted() {
    let mut f = Fixture::new();
    f.launch("/nonexistent/wf");
    f.end_turn();
    f.drain();
    let mut agents: Vec<Value> = (1..=70)
        .map(|n| member(n, &format!("a{n}"), "start"))
        .collect();
    agents.push(
        json!({"type": "workflow_agent", "index": 71, "label": "broken topsecret-9",
        "agentId": "a71", "state": "error", "phaseIndex": 1, "error": "no key topsecret-9",
        "lastToolName": "Bash", "tokens": 12, "toolCalls": 3, "durationMs": 40}),
    );
    agents.push(member(72, "", "queued"));
    f.system(
        "task_progress",
        json!({"task_id": RUN, "tool_use_id": CALL, "last_tool_name": "Read",
            "usage": {"total_tokens": 900, "tool_uses": 4, "duration_ms": 1200},
            "usage_limit_wait": {"resetsAt": 1_800_000_000},
            "workflow_progress": agents}),
    );
    let events = f.drain();
    assert!(!format!("{events:?}").contains("topsecret-9"));

    let told = details(&events, CALL).pop().expect("the run");
    assert_eq!(
        (told.tokens, told.tool_calls, told.duration_ms),
        (Some(900), Some(4), Some(1200))
    );
    let run = told.workflow.unwrap();
    assert_eq!(
        (run.task_id.as_str(), run.run_id.as_deref()),
        (RUN, Some("wf_run_1"))
    );
    assert_eq!(run.workflow_name.as_deref(), Some("review"));
    assert_eq!(run.status, WorkflowRunStatus::Running);
    assert_eq!(run.last_tool_name.as_deref(), Some("Read"));
    assert!(run.usage_limit_resets_at.is_some());
    assert_eq!(run.resumable_run_id, None);
    let counts = run.phases[0].counts;
    assert_eq!(run.phases[0].title, "Review");
    assert_eq!(
        (counts.total, counts.running, counts.failed, counts.queued),
        (72, 70, 1, 1)
    );
    assert_eq!(
        (run.agents.len(), run.agents[0].index),
        (64, 71),
        "failed ones first"
    );
    assert!(
        run.agents[0]
            .error
            .as_deref()
            .unwrap()
            .starts_with("no key")
    );

    let agent = details(&events, "a71").pop().expect("its agent");
    assert_eq!(
        agent.parent_task_id.as_deref(),
        Some(CALL),
        "the id the host lists"
    );
    assert_eq!(agent.last_tool_name.as_deref(), Some("Bash"));
    assert_eq!(
        (agent.tokens, agent.tool_calls, agent.duration_ms),
        (Some(12), Some(3), Some(40))
    );
    assert_eq!(agent.transcript_path, None, "it has no file yet");

    // Only what changed is told again.
    f.progress(json!([member(1, "a1", "start")]));
    assert!(details(&f.drain(), CALL).len() <= 1);
    f.progress(json!([member(1, "a1", "start")]));
    assert!(f.drain().is_empty());
}

#[test]
fn an_agent_names_its_transcript_once_it_exists() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("agent-a1.jsonl"), "").unwrap();
    let mut f = Fixture::new();
    f.launch(dir.path().to_str().unwrap());
    f.progress(json!([member(1, "a1", "start"), member(2, "a2", "start")]));
    let events = f.drain();
    let path = details(&events, "a1")
        .pop()
        .unwrap()
        .transcript_path
        .unwrap();
    assert!(path.ends_with("agent-a1.jsonl"), "{path}");
    assert_eq!(details(&events, "a2").pop().unwrap().transcript_path, None);
}

#[test]
fn a_finished_item_holds_the_run_and_its_wake_names_it() {
    let mut f = Fixture::new();
    f.launch("/nonexistent/wf");
    f.end_turn();
    f.progress(json!([
        member(1, "a1", "done"),
        member(2, "a2", "error"),
        member(3, "a3", "queued")
    ]));
    f.notify("completed");
    let items = completed_items(&f.drain());
    let TurnItemBody::Subagent {
        workflow: Some(run),
        ..
    } = &items.last().unwrap().body
    else {
        panic!("no workflow: {items:?}");
    };
    assert_eq!(run.status, WorkflowRunStatus::Completed);
    let states: Vec<_> = run.agents.iter().map(|agent| agent.state.clone()).collect();
    assert_eq!(states, [Shown::Failed, Shown::Completed, Shown::Stopped]);
    let counts = run.counts();
    assert_eq!((counts.total, counts.queued, counts.running), (3, 0, 0));
    assert_eq!(
        (&run.interruption_reason, &run.resumable_run_id),
        (&None, &None)
    );

    wake(&f);
    let offered = triggers(&f.drain());
    let trigger = offered[0].as_ref().expect("the run it answers");
    assert_eq!(trigger.task_id, CALL);
    assert_eq!(trigger.workflow_name.as_deref(), Some("review"));
    assert_eq!(trigger.status, WorkflowRunStatus::Completed);
    assert_eq!(
        (trigger.completed_agents, trigger.failed_agents),
        (Some(1), Some(1))
    );
}

#[test]
fn a_run_cut_short_says_why_and_how_to_go_on() {
    let mut f = Fixture::new();
    f.launch("/nonexistent/wf");
    f.end_turn();
    f.progress(json!([member(1, "a1", "start")]));
    {
        let mut state = f.inner.state.lock().unwrap();
        f.inner.interrupt_workflows(&mut state, false, "it crashed");
    }
    let items = completed_items(&f.drain());
    let TurnItemBody::Subagent {
        workflow: Some(run),
        ..
    } = &items.last().unwrap().body
    else {
        panic!("no workflow: {items:?}");
    };
    assert_eq!(run.status, WorkflowRunStatus::Interrupted);
    assert_eq!(run.resumable_run_id.as_deref(), Some("wf_run_1"));
    assert!(
        run.interruption_reason
            .as_deref()
            .unwrap()
            .contains("it crashed")
    );
    assert_eq!(run.agents[0].state, Shown::Stopped);
}

#[tokio::test(start_paused = true)]
async fn a_turn_that_answers_no_known_work_names_none() {
    // Stopped by the user: Claude starts no turn for it.
    let mut f = Fixture::new();
    f.launch("/nonexistent/wf");
    f.end_turn();
    f.inner.note_user_stop(CALL).unwrap();
    f.notify("stopped");
    f.drain();
    wake(&f);
    assert_eq!(triggers(&f.drain()), [None]);

    // Too long ago.
    let mut f = Fixture::new();
    f.launch("/nonexistent/wf");
    f.end_turn();
    f.notify("completed");
    f.drain();
    tokio::time::advance(super::workflows::WAKE_LEASE).await;
    wake(&f);
    assert_eq!(triggers(&f.drain()), [None]);
}

#[test]
fn an_ordinary_background_subagent_has_details_and_names_its_wake() {
    let mut f = Fixture::new();
    f.begin_turn("turn-1");
    f.send(
        json!({"type": "assistant", "message": {"id": "m1", "content": [
        {"type": "tool_use", "id": "toolu_a", "name": "Agent",
         "input": {"prompt": "Look", "run_in_background": true}}]}}),
    );
    f.system(
        "task_started",
        json!({"task_id": "a9", "tool_use_id": "toolu_a", "task_type": "local_agent"}),
    );
    f.send(json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_a", "content": "Async agent launched successfully."}]},
        "tool_use_result": {"status": "async_launched", "agentId": "a9", "isAsync": true}}));
    f.end_turn();
    f.system(
        "task_progress",
        json!({"task_id": "a9", "tool_use_id": "toolu_a", "last_tool_name": "Grep",
            "summary": "reading topsecret-9", "usage": {"total_tokens": 5, "tool_uses": 2, "duration_ms": 9}}),
    );
    let events = f.drain();
    let told = details(&events, "toolu_a").pop().expect("details");
    assert_eq!(told.last_tool_name.as_deref(), Some("Grep"));
    assert_eq!(
        (told.tokens, told.tool_calls, told.duration_ms),
        (Some(5), Some(2), Some(9))
    );
    assert!(!told.last_tool_summary.unwrap().contains("topsecret-9"));

    f.system(
        "task_notification",
        json!({"task_id": "a9", "tool_use_id": "toolu_a", "status": "failed", "summary": "no"}),
    );
    wake(&f);
    let offered = triggers(&f.drain());
    let trigger = offered[0].as_ref().expect("the subagent it answers");
    assert_eq!(
        (trigger.task_id.as_str(), &trigger.workflow_name),
        ("toolu_a", &None)
    );
    assert_eq!(trigger.status, WorkflowRunStatus::Failed);
}
