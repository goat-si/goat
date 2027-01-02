//! Regression tests for call pipeline decoding.

use super::*;

#[test]
fn rejected_vault_arguments_are_never_quoted() {
    let e = entry("control.run").unwrap();
    let args = json!({"plan":"ink", "actions":[{"type":"create_secret","value":"ink"}]});
    let refusal = decode::validate_decoding("control.run", args, e).unwrap();
    assert!(!serde_json::to_string(&refusal).unwrap().contains("ink"));
}

#[test]
fn malformed_workspace_read_returns_invalid_instead_of_panicking() {
    let entry = entry("workspace.read").expect("workspace.read is registered");
    let result = validate::validate_args("workspace.read", serde_json::json!({"path": 12}), entry);
    assert!(matches!(result, Some(SurfaceResult::Error { .. })));
}

#[test]
fn worktree_cleanup_rejects_null_repo_after_valid_request_id() {
    let e = entry("worktree.cleanup").expect("worktree.cleanup is registered");
    let result = validate::validate_args(
        "worktree.cleanup",
        json!({"clientRequestId": "req-1", "repo": null}),
        e,
    );
    match result {
        Some(SurfaceResult::Error { error }) => {
            assert!(error.message.contains("repo must be an absolute path"));
        }
        other => panic!("expected invalid repo error, got {other:?}"),
    }
}

#[test]
fn control_write_gate_target_decodes_machine_trust_and_forget_by_ref() {
    let trust_entry = entry("machine.trust").expect("machine.trust is registered");
    let trust = authorize::control_write_gate_target(
        "machine.trust",
        &json!({"clientRequestId": "k1", "penNodeId": "pen-1", "deviceId": "dev-1"}),
        trust_entry,
    )
    .expect("valid machine.trust decodes");
    assert_eq!(trust.as_deref(), Some("pen-1:dev-1"));

    let forget_entry = entry("machine.forget").expect("machine.forget is registered");
    let forget = authorize::control_write_gate_target(
        "machine.forget",
        &json!({"clientRequestId": "k2", "nodeId": "node-1"}),
        forget_entry,
    )
    .expect("valid machine.forget decodes");
    assert_eq!(forget.as_deref(), Some("node-1"));

    assert!(
        authorize::control_write_gate_target("machine.forget", &json!({}), forget_entry).is_err()
    );
}
