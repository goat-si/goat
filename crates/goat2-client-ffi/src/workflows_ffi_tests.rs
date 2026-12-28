use super::*;

const FRAME: &str =
    include_str!("../../goat2-contracts/tests/fixtures/host_frame/thread_live_work.json");
const LINE: &str =
    include_str!("../../goat2-contracts/tests/fixtures/log_line/item_subagent_workflow.json");

#[test]
fn a_live_work_frame_becomes_records_the_apps_can_draw() {
    let live = LiveWorkHandle::new();
    assert!(!live.apply_frame_json(FRAME.into()), "no subscription yet");
    live.subscribed("sub".into());
    assert!(live.apply_frame_json(FRAME.into()));
    assert!(!live.apply_frame_json("{}".into()));

    let items = live.items();
    assert_eq!(items.len(), 2);
    assert!(items[0].is_workflow && !items[0].is_pending);
    assert!(!items[1].is_workflow && items[1].is_pending);
    assert_eq!(items[1].stop_target, None, "its run is not known");

    let run = items[0].workflow.clone().expect("workflow");
    let phase = run.current_phase.expect("current phase");
    assert_eq!((phase.position, phase.count), (2, 2));
    assert_eq!(
        (phase.title.as_str(), phase.done, phase.total),
        ("Verify", 0, 3)
    );
    assert_eq!(phase.state, FfiWorkflowPhaseState::Running);
    assert_eq!(
        (run.counts.total, run.hidden_count, run.failure_count),
        (5, 2, 1)
    );
    assert!(run.auto_open && run.is_active && !run.can_resume);
    let failed = &run.visible_agents[0];
    assert_eq!(
        (failed.agent_id.as_deref(), failed.error.as_deref()),
        (Some("agent-3"), Some("exit 1"))
    );
    assert!(run.more_agents.is_empty(), "the snapshot lists three");

    let stop = run.stop_target.expect("stop");
    assert_eq!(Some(&stop), items[0].stop_target.as_ref());
    let sent: serde_json::Value = serde_json::from_str(&stop.target_json).expect("json");
    assert_eq!(
        sent,
        serde_json::json!({"kind": "native", "driver": "claudeAgent", "subagentId": "task-1",
            "expectedRunId": "run-1"})
    );

    live.disconnected();
    assert!(live.items().is_empty());
}

#[test]
fn a_finished_item_offers_resume_and_no_stop() {
    let line: serde_json::Value = serde_json::from_str(LINE).expect("line");
    let run = workflow_item_view_json(line["item"].to_string()).expect("workflow");
    assert_eq!(run.status, FfiWorkflowRunStatus::Interrupted);
    assert!(run.can_resume && !run.is_active && !run.auto_open);
    assert_eq!(run.resumable_run_id.as_deref(), Some("wf-run-1"));
    assert_eq!(run.stop_target, None);

    let bare = workflow_run_view_json(line["item"]["workflow"].to_string()).expect("workflow");
    assert_eq!(bare, run);
    assert_eq!(workflow_item_view_json("{}".into()), None);
}
