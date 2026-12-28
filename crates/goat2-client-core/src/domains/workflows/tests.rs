use goat2_contracts::{
    EngineDriver, StopAgentTarget, ThreadLiveWork, WorkflowAgentCounts, WorkflowAgentSnapshot,
    WorkflowAgentState, WorkflowPhaseSnapshot, WorkflowRunSnapshot, WorkflowRunStatus,
};

use super::*;

fn agent(index: u32, state: WorkflowAgentState, phase: Option<u32>) -> WorkflowAgentSnapshot {
    WorkflowAgentSnapshot {
        index,
        label: format!("agent {index}"),
        state,
        agent_id: None,
        phase_index: phase,
        model: None,
        error: None,
        last_tool_name: None,
        last_tool_summary: None,
        tokens: None,
        tool_calls: None,
        duration_ms: None,
    }
}

fn phase(index: u32, title: &str) -> WorkflowPhaseSnapshot {
    WorkflowPhaseSnapshot {
        index,
        title: title.into(),
        detail: None,
        counts: WorkflowAgentCounts::default(),
    }
}

fn run(status: WorkflowRunStatus) -> WorkflowRunSnapshot {
    WorkflowRunSnapshot::new("task", status)
}

fn stop() -> StopAgentTarget {
    StopAgentTarget::Native {
        driver: EngineDriver::ClaudeAgent,
        subagent_id: "task".into(),
        expected_run_id: "run".into(),
    }
}

#[test]
fn a_large_run_is_counted_whole_before_its_agents_are_capped() {
    use WorkflowAgentState::{Completed, Failed, Queued, Running};
    let mut big = run(WorkflowRunStatus::Running);
    big.phases = vec![phase(0, "Find"), phase(1, "Fix")];
    big.agents = (0..150).map(|n| agent(n, Completed, Some(0))).collect();
    big.agents
        .extend((150..260).map(|n| agent(n, Queued, Some(1))));
    big.agents
        .extend((260..262).map(|n| agent(n, Running, Some(1))));
    big.agents.push(agent(262, Failed, Some(1)));
    big.agents.push(agent(263, Completed, None));

    // As the host sends it: the list is shortened, and a client projects that again.
    let mut sent = big.clone();
    sent.normalize();
    assert_eq!(sent.agents.len(), 64);
    for snapshot in [&big, &sent] {
        let view = project_workflow_run(snapshot, None);
        assert_eq!(view.counts.total, 264);
        assert_eq!(view.phases[0].done, 150);
        let current = view.current_phase.expect("phase");
        assert_eq!((current.position, current.count), (2, 2));
        assert_eq!(
            (current.title.as_str(), current.done, current.total),
            ("Fix", 0, 113)
        );
        assert_eq!(
            (current.running, current.queued, current.failed),
            (2, 110, 1)
        );
        let states: Vec<_> = view
            .visible_agents
            .iter()
            .map(|a| a.state.clone())
            .collect();
        assert_eq!(states, [Failed, Running, Running, Queued, Queued]);
        assert_eq!(view.hidden_count, 259);
        assert_eq!(view.failure_count, 1);
    }
}

#[test]
fn the_visible_agents_are_failed_running_queued_then_completed() {
    use WorkflowAgentState::{Completed, Failed, Queued, Running, Unknown};
    let mut mixed = run(WorkflowRunStatus::Running);
    mixed.agents = [Completed, Unknown("paused".into()), Queued, Running, Failed]
        .into_iter()
        .zip(0..)
        .map(|(state, index)| agent(index, state, None))
        .collect();
    let view = project_workflow_run(&mixed, None);
    let order: Vec<_> = view.visible_agents.iter().map(|a| a.index).collect();
    assert_eq!(order, [4, 3, 2, 0, 1]);
    assert_eq!((view.hidden_count, view.counts.total), (0, 5));
    assert_eq!(
        view.current_phase, None,
        "a workflow without phases has none"
    );
}

#[test]
fn a_phase_whose_agents_were_stopped_is_over() {
    use WorkflowAgentState::{Completed, Stopped};
    let mut stopped = run(WorkflowRunStatus::Cancelled);
    stopped.phases = vec![phase(1, "a")];
    stopped.agents = vec![agent(0, Completed, Some(1)), agent(1, Stopped, Some(1))];
    let view = project_workflow_run(&stopped, None);
    assert_eq!(view.phases[0].state, WorkflowPhaseState::Completed);
    assert_eq!((view.phases[0].done, view.phases[0].total), (1, 2));
    assert_eq!(view.failure_count, 0);
}

#[test]
fn the_agents_after_the_visible_ones_follow_in_the_same_order() {
    use WorkflowAgentState::{Completed, Stopped};
    let mut long = run(WorkflowRunStatus::Running);
    long.agents = vec![agent(0, Stopped, None)];
    long.agents
        .extend((1..8).map(|n| agent(n, Completed, None)));
    long.unphased_counts.total = 90;
    let view = project_workflow_run(&long, None);
    let indexes = |agents: &[WorkflowAgentView]| agents.iter().map(|a| a.index).collect::<Vec<_>>();
    assert_eq!(indexes(&view.visible_agents), [1, 2, 3, 4, 5]);
    assert_eq!(indexes(&view.more_agents), [6, 7, 0]);
    assert_eq!(view.hidden_count, 85, "also the ones no list names");
}

#[test]
fn an_agent_names_its_transcript_and_why_it_failed() {
    let mut failed = run(WorkflowRunStatus::Failed);
    let mut one = agent(0, WorkflowAgentState::Failed, None);
    one.agent_id = Some("agent-0".into());
    one.error = Some("Error: exit 1\n    at run (/work/a.js:1:2)".into());
    let mut unnamed = agent(1, WorkflowAgentState::Failed, None);
    unnamed.agent_id = Some("  ".into());
    failed.agents = vec![one, unnamed];
    let view = project_workflow_run(&failed, None);
    assert_eq!(view.visible_agents[0].agent_id.as_deref(), Some("agent-0"));
    assert_eq!(
        view.visible_agents[0].error,
        view.inline_failures[0].message
    );
    assert!(view.visible_agents[0].error.is_some());
    assert_eq!(view.visible_agents[1].agent_id, None);
}

#[test]
fn the_current_phase_follows_the_work() {
    use WorkflowAgentState::{Completed, Failed, Queued, Running};
    let at = |status: WorkflowRunStatus, states: &[(u32, WorkflowAgentState)]| {
        let mut run = run(status);
        run.phases = vec![phase(10, "a"), phase(20, "b"), phase(30, "c")];
        run.agents = (0..)
            .zip(states)
            .map(|(n, (phase, state))| agent(n, state.clone(), Some(*phase)))
            .collect();
        project_workflow_run(&run, None)
            .current_phase
            .expect("phase")
            .position
    };
    let live = WorkflowRunStatus::Running;
    assert_eq!(at(live.clone(), &[]), 1, "nothing started");
    assert_eq!(at(live.clone(), &[(10, Running), (20, Running)]), 2);
    assert_eq!(at(live.clone(), &[(10, Completed), (20, Queued)]), 2);
    assert_eq!(at(live.clone(), &[(10, Completed), (10, Queued)]), 1);
    assert_eq!(at(live, &[(10, Completed), (20, Completed)]), 2);
    assert_eq!(at(WorkflowRunStatus::Completed, &[(10, Completed)]), 3);
    let failed = [(10, Completed), (20, Failed), (30, Queued)];
    assert_eq!(at(WorkflowRunStatus::Failed, &failed), 2, "where it failed");
}

#[test]
fn the_card_opens_and_offers_actions_by_status() {
    let view = |status: WorkflowRunStatus, resumable: Option<&str>| {
        let mut run = run(status);
        run.resumable_run_id = resumable.map(Into::into);
        let view = project_workflow_run(&run, Some(stop()));
        (view.auto_open, view.stop_target.is_some(), view.can_resume)
    };
    assert_eq!(
        view(WorkflowRunStatus::Running, Some("r")),
        (true, true, false)
    );
    assert_eq!(
        view(WorkflowRunStatus::Failed, Some("r")),
        (true, false, true)
    );
    assert_eq!(
        view(WorkflowRunStatus::Interrupted, Some("r")),
        (false, false, true)
    );
    assert_eq!(
        view(WorkflowRunStatus::Interrupted, Some(" ")),
        (false, false, false)
    );
    assert_eq!(
        view(WorkflowRunStatus::Completed, Some("r")),
        (false, false, false)
    );
}

#[test]
fn at_most_three_failures_are_spelled_out_without_stack_traces() {
    let mut failed = run(WorkflowRunStatus::Failed);
    failed.agents = (0..4)
        .map(|n| agent(n, WorkflowAgentState::Failed, None))
        .collect();
    failed.agents[0].error = Some(
        "TypeError: x is undefined\n    at run (/srv/a.js:3:9)\n    at node:internal/main".into(),
    );
    failed.agents[1].error = Some("    at run (/srv/a.js:3:9)".into());
    let view = project_workflow_run(&failed, None);
    assert_eq!(view.failure_count, 4);
    let shown: Vec<_> = view
        .inline_failures
        .iter()
        .map(|failure| (failure.index, failure.message.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [(0, Some("TypeError: x is undefined")), (1, None), (2, None)]
    );
}

#[test]
fn failures_lose_traces_and_keep_the_message() {
    for (raw, clean) in [
        ("plain", Some("plain")),
        (
            "\u{1b}[31mError:\u{1b}[0m  no   space",
            Some("Error: no space"),
        ),
        (
            "Error: boom at run (/srv/a.js:3:9) at main (/srv/b.js:1:1)",
            Some("Error: boom"),
        ),
        (
            "Error: boom at async Pool.run (file:///srv/a.js:3:9)",
            Some("Error: boom"),
        ),
        ("Error: boom at file:///srv/a.js:3:9", Some("Error: boom")),
        (
            "Failed at least 3 checks (see log)",
            Some("Failed at least 3 checks (see log)"),
        ),
        ("The job stopped at 10:30", Some("The job stopped at 10:30")),
        (
            "Traceback (most recent call last):\n  File \"a.py\", line 3, in <module>\n    run()\nValueError: bad id",
            Some("ValueError: bad id"),
        ),
        (
            "thread 'main' panicked at src/a.rs:4:5:\nindex out of bounds\nstack backtrace:\n   0: core::panicking::panic\n             at /rustc/x.rs:1:1",
            Some("index out of bounds"),
        ),
        ("\tat com.example.Job.run(Job.java:12)\n\t... 3 more", None),
        ("   at Jobs.Run() in C:\\src\\Job.cs:line 12", None),
        (" \n\t\n", None),
    ] {
        assert_eq!(clean_failure(raw).as_deref(), clean, "{raw:?}");
    }
    let long = clean_failure(&"가".repeat(500)).expect("text");
    assert_eq!(long.chars().count(), 160);
    assert!(long.ends_with('…'));
}

#[test]
fn live_work_belongs_to_one_subscription_and_never_goes_back() {
    let frame: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/host_frame/thread_live_work.json"
    ))
    .expect("fixture");
    let work: ThreadLiveWork = serde_json::from_value(frame["work"].clone()).expect("work");
    let none = |revision| ThreadLiveWork {
        revision,
        ..Default::default()
    };
    let mut state = ThreadLiveWorkState::default();
    assert!(!state.apply("sub", work.clone()), "not subscribed");
    state.subscribed("sub");
    assert!(!state.apply("other", work.clone()));
    assert!(state.apply("sub", work.clone()));
    assert_eq!(state.views().len(), 2);
    assert!(!state.apply("sub", none(work.revision - 1)), "older");
    assert_eq!(state.views().len(), 2);
    assert!(
        state.apply("sub", none(work.revision)),
        "the host cleared it"
    );
    assert!(state.views().is_empty());

    // A restarted host counts from the start again, under a new subscription.
    state.subscribed("again");
    assert!(state.apply(
        "again",
        ThreadLiveWork {
            total: 66,
            revision: 1,
            ..work
        }
    ));
    assert_eq!(state.hidden_count(), 64);
}
