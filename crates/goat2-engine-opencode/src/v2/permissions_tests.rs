use super::{PermissionRequest, permission_kind, permission_reply, session_rules};
use goat2_contracts::{RequestOutcome, RuntimeMode};
use serde_json::json;

fn effect<'a>(rules: &'a [super::Rule], action: &str) -> Option<&'a str> {
    rules
        .iter()
        .rfind(|rule| rule.action == action)
        .map(|rule| rule.effect.as_str())
}

#[test]
fn replies_once_and_never_caches_sensitive_approvals() {
    let save = vec!["src/*".into(), "tests/*".into()];
    let request = PermissionRequest {
        id: "p1",
        session_id: "child",
        action: "shell",
        save: &save,
    };
    let (reply, grants) =
        permission_reply(&request, &RequestOutcome::AcceptForSession, &[], false).unwrap();
    assert_eq!(
        reply,
        json!({"sessionID":"child","requestID":"p1","decision":"once"})
    );
    assert_eq!(grants.len(), 2);
    assert_eq!(
        permission_reply(&request, &RequestOutcome::AcceptAlways, &grants, false)
            .unwrap()
            .1,
        grants
    );
    let screen = PermissionRequest {
        action: "goat-abc_goat_screen_run",
        ..request
    };
    assert!(
        permission_reply(&screen, &RequestOutcome::AcceptAlways, &[], false)
            .unwrap()
            .1
            .is_empty()
    );
    assert!(
        permission_reply(&request, &RequestOutcome::AcceptAlways, &[], true)
            .unwrap()
            .1
            .is_empty()
    );
    assert_eq!(
        permission_reply(&request, &RequestOutcome::Decline, &[], false)
            .unwrap()
            .0["message"],
        "The user declined this request."
    );
    assert!(permission_reply(&request, &RequestOutcome::Answered, &[], false).is_err());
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
        RuntimeMode::FullAccess,
        RuntimeMode::Auto,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::ApprovalRequired,
    ] {
        let rules = session_rules(
            &mode,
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
        assert_eq!(effect(&rules, "edit"), Some("deny"), "{mode:?}");
    }
    let full = session_rules(
        &RuntimeMode::FullAccess,
        false,
        &[],
        &[],
        Some(("goat-own", Some("cua-own"))),
        false,
    );
    assert_eq!(effect(&full, "goat-own_*"), Some("allow"));
    assert_eq!(effect(&full, "cua-own_*"), Some("allow"));
    let auto = session_rules(
        &RuntimeMode::Auto,
        false,
        &[],
        &[],
        Some(("goat-own", Some("cua-own"))),
        false,
    );
    assert_eq!(effect(&auto, "goat-own_goat_run"), Some("allow"));
    assert_eq!(effect(&auto, "cua-own_*"), Some("ask"));
    assert_eq!(effect(&auto, "edit"), Some("allow"));
    assert_eq!(effect(&auto, "shell"), Some("ask"));
    assert_eq!(effect(&auto, "external_directory"), Some("ask"));
    let unknown: RuntimeMode = serde_json::from_str("\"future-mode\"").unwrap();
    let unknown_rules = session_rules(&unknown, false, &[], &[], None, false);
    assert_eq!(effect(&unknown_rules, "shell"), Some("ask"));
    assert_eq!(effect(&unknown_rules, "edit"), Some("ask"));
}

#[cfg(unix)]
#[test]
fn granted_folders_open_only_themselves_and_never_edits_in_plan() {
    use super::external_directory_rules;

    let granted = external_directory_rules(&["/work/extra/".into(), "/work/extra".into()]);
    let resources: Vec<&str> = granted.iter().map(|rule| rule.resource.as_str()).collect();
    assert_eq!(resources, ["/work/extra", "/work/extra/**"]);
    assert!(
        granted
            .iter()
            .all(|rule| rule.action == "external_directory" && rule.effect == "allow")
    );
    for wide in ["/", "", "extra", "/work/../etc", "/work/*", "/w?rk"] {
        assert!(
            external_directory_rules(&[wide.into()]).is_empty(),
            "{wide}"
        );
    }
    let rules = session_rules(&RuntimeMode::Auto, true, &granted, &[], None, false);
    assert_eq!(effect(&rules, "edit"), Some("deny"));
}
