//! Steer-cut attempts (TS-23) and child wakes (IA1-07) across the FFI.

use serde_json::json;

use super::*;

#[test]
fn steer_cut_attempts_cross_the_ffi() {
    let lines = json!([
        {"seq": 1, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
        {"seq": 2, "type": "item.completed", "runId": "r1",
         "item": {"id": "cmd", "type": "command_execution", "status": "completed"}},
        {"seq": 3, "type": "input.accepted", "inputId": "in2", "mode": "interrupt"},
        {"seq": 4, "type": "run.finished", "runId": "r1", "outcome": "interrupted"},
        "not a line",
    ]);
    let found = project_thread_steer_cut_attempts(lines.to_string()).expect("lines");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].attempt_id, "attempt:r1");
    assert_eq!(found[0].steer_input_id, "in2");
    assert_eq!(found[0].hidden_item_ids, ["cmd"]);
    assert_eq!(project_thread_steer_cut_attempts("[]".into()), Ok(vec![]));
    for bad in ["", "{}", "[1"] {
        assert!(matches!(
            project_thread_steer_cut_attempts(bad.into()),
            Err(FfiMobileWireError::InvalidJson { .. })
        ));
    }
}

#[test]
fn child_wakes_cross_the_ffi() {
    let failed = parse_child_wake(
        "[child thread t1 \"Docs\" workspace preparation failed]\nNo such branch.\n".into(),
    )
    .expect("wake");
    assert_eq!(
        failed,
        FfiChildWake {
            child_thread_id: "t1".into(),
            title: "Docs".into(),
            status: "failed".into(),
            outcome: FfiChildWakeOutcome::Failed,
            workspace_preparation_failed: true,
            report: "No such branch.".into(),
        }
    );
    for (status, outcome) in [
        ("completed", FfiChildWakeOutcome::Completed),
        ("failed", FfiChildWakeOutcome::Failed),
        ("interrupted_by_restart", FfiChildWakeOutcome::Stopped),
        ("not_started", FfiChildWakeOutcome::Stopped),
    ] {
        let wake = parse_child_wake(format!("[child thread t1 \"Docs\" finished: {status}]"))
            .expect("wake");
        assert_eq!((wake.status.as_str(), wake.outcome), (status, outcome));
        assert_eq!(wake.report, "");
        assert!(!wake.workspace_preparation_failed);
    }
    assert_eq!(parse_child_wake("hello".into()), None);
}
