//! Workflow snapshots and live work: counts before caps, bounds, and readers and writers of either age.

use goat2_contracts::*;
use serde_json::json;

fn agent(index: u32, state: &str, phase: Option<u32>) -> WorkflowAgentSnapshot {
    serde_json::from_value(
        json!({"index": index, "label": format!("agent {index}"), "state": state,
        "phaseIndex": phase}),
    )
    .unwrap()
}

fn phase(index: u32) -> WorkflowPhaseSnapshot {
    serde_json::from_value(json!({"index": index, "title": format!("phase {index}")})).unwrap()
}

#[test]
fn agents_are_counted_before_the_list_is_cut_and_counted_once() {
    let mut run = WorkflowRunSnapshot::new("t", WorkflowRunStatus::Running);
    run.phases = vec![phase(7), phase(9), phase(9)];
    run.agents = (0..100).map(|n| agent(n, "completed", Some(7))).collect();
    run.agents.push(agent(100, "queued", Some(9)));
    run.agents.push(agent(101, "running", Some(9)));
    run.agents.push(agent(102, "failed", Some(9)));
    run.agents.push(agent(103, "paused", Some(9)));
    // No phase of this run.
    run.agents.push(agent(104, "completed", Some(8)));
    run.agents.push(agent(105, "running", None));
    run.normalize();

    assert_eq!(run.phases.len(), 2, "a phase is listed once");
    assert_eq!(
        (run.phases[0].counts.total, run.phases[0].counts.completed),
        (100, 100)
    );
    let second = run.phases[1].counts;
    assert_eq!(
        (
            second.total,
            second.queued,
            second.running,
            second.failed,
            second.completed
        ),
        (4, 1, 1, 1, 0),
        "an unknown state counts in the total only"
    );
    assert_eq!(
        (run.unphased_counts.total, run.unphased_counts.running),
        (2, 1)
    );
    assert_eq!(run.counts().total, 106);
    assert_eq!(run.agents.len(), WORKFLOW_AGENTS_MAX);
    let first: Vec<_> = run.agents.iter().take(5).map(|a| a.index).collect();
    assert_eq!(first, [102, 101, 105, 100, 0]);

    let once = run.clone();
    run.normalize();
    assert_eq!(run, once, "counting a cut list again changes nothing");
    run.limit_agents(3);
    run.normalize();
    assert_eq!(run.counts(), once.counts());
}

#[test]
fn agents_of_phases_past_the_limit_stay_in_the_total() {
    let mut run = WorkflowRunSnapshot::new("t", WorkflowRunStatus::Running);
    let count = u32::try_from(WORKFLOW_PHASES_MAX).unwrap() + 6;
    run.phases = (0..count).map(phase).collect();
    run.agents = (0..count).map(|n| agent(n, "running", Some(n))).collect();
    run.normalize();
    assert_eq!(run.phases.len(), WORKFLOW_PHASES_MAX);
    assert_eq!(
        (run.unphased_counts.running, run.counts().total),
        (6, count)
    );
    let once = run.clone();
    run.normalize();
    assert_eq!(run, once);
}

#[test]
fn texts_are_bounded_and_all_free_text_is_reachable_for_redaction() {
    let text = || Some("가".repeat(5000));
    let mut run = WorkflowRunSnapshot::new("t", WorkflowRunStatus::Failed);
    run.workflow_name = text();
    run.last_tool_summary = text();
    run.interruption_reason = text();
    run.script_path = text();
    run.phases = vec![WorkflowPhaseSnapshot {
        title: "가".repeat(5000),
        detail: text(),
        ..phase(0)
    }];
    run.agents = vec![WorkflowAgentSnapshot {
        label: "가".repeat(5000),
        error: text(),
        model: text(),
        last_tool_name: text(),
        last_tool_summary: text(),
        ..agent(0, "failed", Some(0))
    }];
    run.normalize();
    assert_eq!(
        run.workflow_name.as_ref().unwrap().chars().count(),
        WORKFLOW_NAME_MAX_CHARS
    );
    assert_eq!(
        run.agents[0].error.as_ref().unwrap().chars().count(),
        WORKFLOW_TEXT_MAX_CHARS
    );
    assert_eq!(
        run.script_path.as_ref().unwrap().chars().count(),
        WORKFLOW_PATH_MAX_CHARS
    );
    run.for_each_text(|text| *text = "x".into());
    assert!(!serde_json::to_string(&run).unwrap().contains('가'));
}

#[test]
fn one_frame_stays_small_however_much_runs() {
    let mut run = WorkflowRunSnapshot::new("t", WorkflowRunStatus::Running);
    run.agents = (0..500).map(|n| agent(n, "running", None)).collect();
    for agent in &mut run.agents {
        agent.last_tool_summary = Some("가".repeat(5000));
        agent.error = Some("가".repeat(5000));
    }
    let item = |n: usize| {
        let mut item: LiveWorkItem = serde_json::from_value(json!({"taskId": format!("t{n}"),
            "kind": "workflow", "driver": "claudeAgent", "status": "running",
            "startedAt": "2026-12-27T00:00:00Z", "updatedAt": "2026-12-27T00:00:00Z"}))
        .unwrap();
        item.workflow = Some(Box::new(run.clone()));
        item.normalize();
        item
    };
    let work = ThreadLiveWork::bounded(1, (0..100).map(item).collect());
    assert_eq!((work.items.len(), work.total), (LIVE_WORK_ITEMS_MAX, 100));
    let workflow = work.items[0].workflow.as_ref().unwrap();
    assert_eq!((workflow.agents.len(), workflow.counts().total), (2, 500));
    let bytes = serde_json::to_vec(&work).unwrap().len();
    assert!(bytes < limits::HOST_FRAME_MAX_BYTES / 8, "{bytes}");
}

#[test]
fn older_and_newer_builds_read_each_other() {
    // Written before workflows: the same bytes again.
    let old = r#"{"type":"subagent","subagentId":"s","origin":"provider_native","driver":"d","providerInstanceId":"p","childThreadId":null,"prompt":"go","result":null}"#;
    let item: TurnItemBody = serde_json::from_str(old).unwrap();
    assert!(matches!(
        &item,
        TurnItemBody::Subagent { workflow: None, .. }
    ));
    assert_eq!(serde_json::to_string(&item).unwrap(), old);

    // A newer build's statuses, states, kinds and fields.
    let run: WorkflowRunSnapshot =
        serde_json::from_value(json!({"taskId": "t", "status": "paused",
        "agents": [{"index": 0, "label": "a", "state": "blocked", "new": 1}], "new": true}))
        .unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Unknown("paused".into()));
    assert!(!run.status.is_terminal());
    assert_eq!(
        serde_json::to_value(&run).unwrap()["agents"][0]["state"],
        "blocked"
    );

    let frame = json!({"type": "thread_live_work", "subId": "s", "threadId": "t",
        "work": {"revision": 1, "items": [], "total": 0}});
    let read: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert!(matches!(
        &read,
        HostFrame::ThreadLiveWork { machine: None, .. }
    ));
    assert_eq!(serde_json::to_value(&read).unwrap(), frame);
}
