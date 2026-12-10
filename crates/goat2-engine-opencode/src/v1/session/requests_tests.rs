use serde_json::json;

use super::{Approval, format_approval};

#[test]
fn a_plain_permission_names_its_tool_and_call() {
    let request = json!({"id": "per_1", "permission": "Bash", "patterns": ["*"], "metadata": {}, "tool": {"callID": "call-7"}});
    let tracked = json!({"type": "tool", "callID": "call-7", "tool": "bash", "state": {"input": {"command": "rm -rf /secret"}}});
    assert_eq!(
        format_approval(&request, Some(&tracked)),
        Approval {
            summary: "OpenCode bash approval".into(),
            prompt: "OpenCode bash approval".into(),
            reason: Some("Tool: bash; call call-7".into()),
            is_screen: false,
            non_cacheable: false,
        }
    );
    // Without a tracked tool or metadata tool there is no reason line.
    let bare = format_approval(&json!({"id": "per_2", "permission": "edit"}), None);
    assert_eq!(
        (bare.prompt.as_str(), bare.reason),
        ("OpenCode edit approval", None)
    );
}

#[test]
fn goat_screen_runners_get_fixed_copy_and_are_never_cached() {
    let direct = format_approval(
        &json!({"id": "per_3", "permission": "goat_goat_screen_run", "metadata": {}}),
        None,
    );
    assert!(direct.is_screen && direct.non_cacheable);
    assert_eq!(direct.summary, "Screen tool");
    assert_eq!(
        direct.reason.as_deref(),
        Some("Tool: goat.goat_screen_run; call per_3")
    );
    let dispatched = format_approval(
        &json!({"id": "per_4", "permission": "goat_goat_call", "metadata": {"toolName": "goat_goat_call", "path": "screen.run"}}),
        None,
    );
    assert!(dispatched.is_screen);
    assert_eq!(
        dispatched.reason.as_deref(),
        Some("Tool: goat.goat_call (screen.run); call per_4")
    );
    let other = format_approval(
        &json!({"id": "per_5", "permission": "goat_goat_run", "metadata": {"toolName": "goat_goat_run"}}),
        None,
    );
    assert!(!other.is_screen && other.non_cacheable);
}
