use goat2_contracts::RuntimeMode;
use serde_json::{Map, Value, json};

use super::*;

fn rule(permission: &str, pattern: &str, action: &str) -> Rule {
    Rule::new(permission, pattern, action)
}

fn meta(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[test]
fn full_access_and_restricted_bases_match_the_helper() {
    assert_eq!(
        permission_rules(&RuntimeMode::FullAccess),
        vec![
            rule("*", "*", "allow"),
            rule("external_directory", "*", "allow")
        ]
    );
    let approval = permission_rules(&RuntimeMode::ApprovalRequired);
    assert_eq!(approval.len(), 1 + 7 + 1 + 7 + 8 + 3);
    assert_eq!(approval[0], rule("*", "*", "deny"));
    assert_eq!(
        approval.last(),
        Some(&rule("read", "*.env.example", "allow"))
    );
    let edits = permission_rules(&RuntimeMode::AutoAcceptEdits);
    assert_eq!(edits.last(), Some(&rule("edit", "*", "allow")));
    // An unknown mode never widens: it is approval-required.
    assert_eq!(
        permission_rules(&RuntimeMode::Unknown("yolo".into())),
        approval
    );
}

/// The action OpenCode takes for a permission with no more specific pattern: the last match wins.
fn action<'a>(rules: &'a [Rule], permission: &str) -> Option<&'a str> {
    rules
        .iter()
        .rfind(|r| (r.permission == permission || r.permission == "*") && r.pattern == "*")
        .map(|r| r.action.as_str())
}

#[test]
fn auto_allows_workspace_edits_and_still_asks_for_the_rest() {
    let auto = permission_rules(&RuntimeMode::Auto);
    assert_eq!(auto, permission_rules(&RuntimeMode::AutoAcceptEdits));
    assert_eq!(action(&auto, "edit"), Some("allow"));
    for gated in ["bash", "external_directory", "webfetch", "doom_loop"] {
        assert_eq!(action(&auto, gated), Some("ask"), "{gated}");
    }
    let approval = permission_rules(&RuntimeMode::ApprovalRequired);
    assert_eq!(action(&approval, "edit"), Some("ask"));
}

#[test]
fn child_rules_keep_native_restrictions_and_drop_child_allows() {
    let native = vec![
        rule("bash", "*", "allow"),
        rule("edit", "/private/*", "deny"),
    ];
    let rules = child_permission_rules(
        &permission_rules(&RuntimeMode::ApprovalRequired),
        &native,
        &[],
        false,
        None,
    );
    assert!(
        rules
            .iter()
            .any(|r| r.permission == "read" && r.action == "allow")
    );
    assert!(
        !rules
            .iter()
            .any(|r| r.permission == "bash" && r.action == "allow")
    );
    assert_eq!(rules.last(), Some(&rule("edit", "/private/*", "deny")));
}

#[test]
fn child_rules_strip_an_earlier_parent_base_and_keep_the_owned_subagent_deny() {
    let prior = vec![rule("*", "*", "deny"), rule("bash", "*", "deny")];
    let mut native = prior.clone();
    native.push(rule("edit", "/private/*", "deny"));
    let rules = child_permission_rules(
        &permission_rules(&RuntimeMode::FullAccess),
        &native,
        &[prior],
        true,
        None,
    );
    assert!(
        !rules
            .iter()
            .any(|r| r.permission == "*" && r.action == "deny")
    );
    assert!(rules.contains(&rule("edit", "/private/*", "deny")));
    assert_eq!(rules.last(), Some(&subagent_deny()));
    // A GOAT-owned trailing deny is removed before the native rules are read, then re-added once.
    let mut owned = permission_rules(&RuntimeMode::FullAccess);
    owned.push(subagent_deny());
    let metadata = meta(json!({"goatSubagentDeny": true}));
    let again = child_permission_rules(
        &permission_rules(&RuntimeMode::FullAccess),
        &owned,
        &[],
        true,
        Some(&metadata),
    );
    assert_eq!(again.iter().filter(|r| **r == subagent_deny()).count(), 1);
}

#[test]
fn parent_bases_take_the_last_sixteen_recorded_and_the_native_rules() {
    let base = json!([{"permission": "*", "pattern": "*", "action": "allow"}]);
    let many: Vec<Value> = (0..20).map(|_| base.clone()).collect();
    let metadata = meta(json!({"goatPreviousPermissionBases": many, "goatPermissionBase": "bad"}));
    let native = vec![rule("x", "*", "deny")];
    let bases = parent_permission_bases(&native, Some(&metadata));
    // 20 previous + the (unparsable) current base, last 16 kept: 15 parse, then native.
    assert_eq!(bases.len(), 16);
    assert_eq!(bases.last(), Some(&native));
    assert!(parent_permission_bases(&[], None).is_empty());
}

#[test]
fn resume_replaces_the_recorded_base_and_records_the_previous_one() {
    let old = permission_rules(&RuntimeMode::FullAccess);
    let metadata = meta(json!({"goatPermissionBase": rules_json(&old), "keep": 1}));
    let mut native = old.clone();
    native.push(rule("edit", "/protected/*", "deny"));
    let policy = resume_permission_rules(
        &permission_rules(&RuntimeMode::ApprovalRequired),
        &native,
        Some(&metadata),
    );
    let base = permission_rules(&RuntimeMode::ApprovalRequired);
    assert_eq!(&policy.permission[..base.len()], &base[..]);
    assert_eq!(
        policy.permission.last(),
        Some(&rule("edit", "/protected/*", "deny"))
    );
    assert_eq!(
        policy.metadata["goatPreviousPermissionBases"],
        json!([rules_json(&old)])
    );
    assert_eq!(policy.metadata["goatPermissionBase"], rules_json(&base));
    assert_eq!(policy.metadata["goatSubagentDeny"], json!(false));
    assert_eq!(policy.metadata["keep"], json!(1));
    assert!(!policy.dropped_unverified_allows);
}

#[test]
fn resume_finds_a_previous_base_after_a_native_prefix() {
    let old = permission_rules(&RuntimeMode::FullAccess);
    let mut native = vec![rule("old-prefix", "*", "allow")];
    native.extend(old.clone());
    native.push(rule("edit", "/protected/*", "deny"));
    let metadata = meta(json!({
        "goatPermissionBase": [{"permission": "unmatched", "pattern": "*", "action": "ask"}],
        "goatPreviousPermissionBases": [rules_json(&old)],
    }));
    let policy = resume_permission_rules(
        &permission_rules(&RuntimeMode::ApprovalRequired),
        &native,
        Some(&metadata),
    );
    assert!(
        !policy
            .permission
            .iter()
            .any(|r| r.permission == "old-prefix")
    );
    assert!(
        !policy
            .permission
            .iter()
            .any(|r| r.permission == "*" && r.action == "allow")
    );
    assert!(
        policy
            .permission
            .contains(&rule("edit", "/protected/*", "deny"))
    );
}

#[test]
fn resume_without_metadata_recognizes_a_known_base_or_keeps_only_restrictions() {
    let mut native = permission_rules(&RuntimeMode::FullAccess);
    native.push(rule("edit", "*", "deny"));
    let policy = resume_permission_rules(
        &permission_rules(&RuntimeMode::ApprovalRequired),
        &native,
        None,
    );
    assert_eq!(policy.permission.last(), Some(&rule("edit", "*", "deny")));
    assert!(!policy.dropped_unverified_allows);

    let legacy = vec![
        rule("*", "*", "allow"),
        rule("bash", "*", "ask"),
        rule("edit", "/private/*", "deny"),
        rule("bash", "*", "allow"),
    ];
    let policy = resume_permission_rules(
        &permission_rules(&RuntimeMode::ApprovalRequired),
        &legacy,
        None,
    );
    assert!(policy.dropped_unverified_allows);
    assert!(
        policy
            .permission
            .contains(&rule("edit", "/private/*", "deny"))
    );
    let base = permission_rules(&RuntimeMode::ApprovalRequired).len();
    assert!(
        !policy
            .permission
            .iter()
            .skip(base)
            .any(|r| r.action == "allow")
    );
    assert_eq!(policy.permission.len(), base + 2);
}

#[test]
fn unchanged_policies_need_no_update() {
    let base = permission_rules(&RuntimeMode::FullAccess);
    assert!(!permission_update_needed(&base, &base));
    let mut longer = base.clone();
    longer.push(subagent_deny());
    assert!(permission_update_needed(&base, &longer));
    // OpenCode adds what GOAT writes to the rules the session has.
    let mut added = permission_rules(&RuntimeMode::ApprovalRequired);
    added.extend(base.clone());
    assert!(!permission_update_needed(&added, &base));
    base_after_another_mode_is_the_one_that_counts(&added);
}

/// Without metadata too (an older server), a stricter mode never keeps the allows of the last one.
fn base_after_another_mode_is_the_one_that_counts(native: &[Rule]) {
    let policy = resume_permission_rules(
        &permission_rules(&RuntimeMode::ApprovalRequired),
        native,
        None,
    );
    assert_eq!(
        policy.permission,
        permission_rules(&RuntimeMode::ApprovalRequired)
    );
}

#[test]
fn malformed_native_rules_fail_closed() {
    assert_eq!(parse_rules(None), Ok(vec![]));
    assert_eq!(parse_rules(Some(&Value::Null)), Ok(vec![]));
    assert!(parse_rules(Some(&json!([{"permission": "bash"}]))).is_err());
    assert_eq!(
        parse_rules(Some(
            &json!([{"permission": "bash", "pattern": "*", "action": "deny", "extra": 1}])
        )),
        Ok(vec![rule("bash", "*", "deny")])
    );
}

#[test]
fn question_ids_slug_the_header() {
    assert_eq!(question_id(0, "Color"), "question-0-color");
    assert_eq!(
        question_id(2, "  Pick a file!  "),
        "question-2-pick-a-file-"
    );
    assert_eq!(question_id(1, "   "), "question-1");
    assert_eq!(question_id(3, "Größe"), "question-3-gr-e");
}

#[test]
fn plan_denies_edits_in_every_mode_and_leaves_no_trace_when_it_ends() {
    for mode in [
        RuntimeMode::FullAccess,
        RuntimeMode::Auto,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::ApprovalRequired,
    ] {
        let mut native = permission_rules(&mode);
        native.push(rule("edit", "*", "deny"));
        native.push(rule("webfetch", "*", "allow"));
        native.push(subagent_deny());
        let metadata = meta(json!({
            "goatPermissionBase": rules_json(&permission_rules(&mode)),
            "goatSubagentDeny": true,
        }));
        let plan = session_policy(&permission_rules(&mode), true, &native, Some(&metadata));
        assert_eq!(action(&plan.permission, "edit"), Some("deny"));
        assert_eq!(plan.permission.last(), Some(&subagent_deny()));
        assert!(owns_plan_deny(Some(&plan.metadata)));
        assert!(owns_subagent_deny(&plan.permission, Some(&plan.metadata)));
        // Again in Plan nothing changes, and after it the session's own edit deny is still there.
        let again = session_policy(
            &permission_rules(&mode),
            true,
            &plan.permission,
            Some(&plan.metadata),
        );
        assert_eq!(again.permission, plan.permission);
        let after = session_policy(
            &permission_rules(&mode),
            false,
            &plan.permission,
            Some(&plan.metadata),
        );
        assert_eq!(after.permission, native);
        assert!(!owns_plan_deny(Some(&after.metadata)));
    }
    let plain = session_policy(&permission_rules(&RuntimeMode::Auto), false, &[], None);
    assert!(!plain.metadata.contains_key("goatPlanDeny"));
}

#[test]
fn a_child_keeps_an_edit_deny_that_follows_its_parents_base() {
    let mode = RuntimeMode::Auto;
    let mut native = inherited_only(&permission_rules(&mode));
    native.push(plan_deny());
    let rules = child_permission_rules(&permission_rules(&mode), &native, &[], false, None);
    assert_eq!(action(&rules, "edit"), Some("deny"));
    let base = permission_rules(&mode);
    let parent = |plan, was_plan| Parent {
        base: &base,
        plan,
        was_plan,
        subagents_denied: true,
    };
    let (rules, metadata) = child_policy(&parent(false, true), &native, &[], None);
    assert_eq!(action(&rules, "edit"), Some("allow"));
    assert_eq!(rules.last(), Some(&subagent_deny()));
    assert_eq!(metadata["goatPlanDeny"], json!(false));
    // Without Plan the deny is the child's own.
    let (rules, _) = child_policy(&parent(false, false), &native, &[], None);
    assert_eq!(action(&rules, "edit"), Some("deny"));
}

#[cfg(unix)]
#[test]
fn granted_folders_open_only_themselves() {
    let roots = |paths: &[&str]| -> Vec<(String, String)> {
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        external_directory_rules(&paths)
            .into_iter()
            .map(|rule| {
                assert_eq!(rule.permission, "external_directory");
                (rule.pattern, rule.action)
            })
            .collect()
    };
    let allow = |pattern: &str| (pattern.to_owned(), "allow".to_owned());
    assert_eq!(
        roots(&["/work/extra/", "/work/extra", "/a b"]),
        [
            allow("/work/extra"),
            allow("/work/extra/**"),
            allow("/a b"),
            allow("/a b/**")
        ]
    );
    assert!(
        roots(&[
            "/",
            "",
            "extra",
            "../up",
            "/work/../etc",
            "/work/*",
            "/w?rk"
        ])
        .is_empty()
    );
}

/// A server that keeps no metadata forgets which folders GOAT opened.
#[cfg(unix)]
#[test]
fn folders_that_nobody_recorded_are_closed_again() {
    let mode = RuntimeMode::ApprovalRequired;
    let mut native = session_base(&mode, &external_directory_rules(&["/work/old".into()]));
    native.push(rule("edit", "/protected/*", "deny"));
    let folders = external_directory_rules(&["/work/new".into()]);
    let policy = session_policy(&session_base(&mode, &folders), false, &native, None);
    let mut expected = permission_rules(&mode);
    expected.extend(folders);
    expected.push(rule("edit", "/protected/*", "deny"));
    assert_eq!(policy.permission, expected);
}
