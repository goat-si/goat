use super::{permission_kind, session_rules};

fn effect<'a>(rules: &'a [super::Rule], action: &str) -> Option<&'a str> {
    rules
        .iter()
        .filter(|rule| rule.action == action)
        .next_back()
        .map(|rule| rule.effect.as_str())
}

#[test]
fn kinds_follow_action_or_tool_name() {
    assert_eq!(permission_kind("external_directory", None), "file-read");
    assert_eq!(
        permission_kind("anything", Some("apply_patch")),
        "file-change"
    );
    assert_eq!(
        permission_kind("anything", Some("code_search")),
        "file-read"
    );
    assert_eq!(permission_kind("shell", None), "command");
}

#[test]
fn plan_and_runtime_modes_preserve_thread_and_screen_boundaries() {
    for mode in [
        "full-access",
        "auto",
        "auto-accept-edits",
        "approval-required",
    ] {
        let rules = session_rules(
            mode,
            true,
            &[],
            &[],
            Some(("goat-own", Some("cua-own"))),
            true,
        );
        assert_eq!(effect(&rules, "goat-*"), Some("deny"));
        assert_eq!(effect(&rules, "goat-own_*"), Some("ask"));
        assert_eq!(effect(&rules, "goat-own_goat_screen_run"), Some("deny"));
        assert_eq!(effect(&rules, "goat-own_goat_describe"), Some("allow"));
        assert_eq!(effect(&rules, "cua-driver-*"), Some("deny"));
        assert_eq!(effect(&rules, "subagent"), Some("deny"));
    }
    let full = session_rules(
        "full-access",
        false,
        &[],
        &[],
        Some(("goat-own", Some("cua-own"))),
        false,
    );
    assert_eq!(effect(&full, "goat-own_*"), Some("allow"));
    assert_eq!(effect(&full, "cua-own_*"), Some("allow"));
    let auto = session_rules(
        "auto",
        false,
        &[],
        &[],
        Some(("goat-own", Some("cua-own"))),
        false,
    );
    assert_eq!(effect(&auto, "goat-own_goat_run"), Some("allow"));
    assert_eq!(effect(&auto, "cua-own_*"), Some("ask"));
}
