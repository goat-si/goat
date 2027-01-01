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
