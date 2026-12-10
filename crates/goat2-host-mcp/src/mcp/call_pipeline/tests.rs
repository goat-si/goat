//! Regression tests for call pipeline decoding.

use super::*;

#[test]
fn malformed_workspace_read_returns_invalid_instead_of_panicking() {
    let entry = entry("workspace.read").expect("workspace.read is registered");
    let result = validate::validate_args("workspace.read", serde_json::json!({"path": 12}), entry);
    assert!(matches!(result, Some(SurfaceResult::Error { .. })));
}
