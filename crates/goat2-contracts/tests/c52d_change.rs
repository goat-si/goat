use goat2_contracts::{ClientFrame, ThreadWorkspace, WorktreeMcpHandoffResult};
use serde_json::json;

#[test]
fn workspace_change_and_handoff_are_closed() {
    let change = json!({"type":"change_thread_workspace", "reqId":"r", "clientRequestId":"c", "threadId":"t", "workspaceStrategy":{"type":"root"}, "expectedBranch":null});
    let frame: ClientFrame = serde_json::from_value(change.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), change);
    let handoff = json!({"type":"handoff_worktree", "reqId":"r", "clientRequestId":"c", "threadId":"t", "branch":" feature ", "baseRef":" main "});
    let frame: ClientFrame = serde_json::from_value(handoff).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap()["branch"], "feature");
    for mut invalid in [
        change,
        json!({"type":"handoff_worktree", "reqId":"r", "clientRequestId":"c", "threadId":"t", "branch":"feature"}),
    ] {
        invalid["extra"] = json!("SECRET_SENTINEL");
        let err = serde_json::from_value::<ClientFrame>(invalid)
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid client frame") && !err.contains("SECRET_SENTINEL"));
    }
}

#[test]
fn workspace_path_outcomes_are_additive() {
    let workspace = json!({"mode":"worktree", "root":"/repo", "worktreePath":"/other", "branch":null, "baseRef":null, "managed":false, "preparation":null, "note":"Outside", "repository":"/another", "sameRepository":false});
    let value: ThreadWorkspace = serde_json::from_value(workspace.clone()).unwrap();
    assert_eq!(serde_json::to_value(value).unwrap(), workspace);
    let result = json!({"worktreePath":"/other", "branch":"feature", "baseRef":"main", "startedFromOrigin":false, "setupScript":{"status":"no-script"}, "continuation":{"status":"skipped"}, "note":null, "outsideManagedRoot":true, "sameRepository":false, "repository":"/another"});
    let value: WorktreeMcpHandoffResult = serde_json::from_value(result.clone()).unwrap();
    assert_eq!(serde_json::to_value(value).unwrap(), result);
}
