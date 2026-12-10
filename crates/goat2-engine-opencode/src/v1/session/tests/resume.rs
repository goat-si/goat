//! Creating and resuming sessions: permission bases, native children, ownership checks and
//! GOAT's MCP server (`opencode-admission-lifecycle.test.ts›).
//!
//! Not ported here: the generation, probe and owned-server launch scenarios of that file
//! (`a different running server generation is rejected›, `probe ...›, `owned OpenCode server ...›)
//! belong to `v1::server› / `v1::probe› / `runtime::server› and are covered by their own tests.

use serde_json::{Value, json};

use super::*;
use mock::SESSION;

fn full_access() -> Value {
    json!([{"permission": "*", "pattern": "*", "action": "allow"}, {"permission": "external_directory", "pattern": "*", "action": "allow"}])
}

fn resumed(mode: RuntimeMode) -> StartParams {
    StartParams {
        resume: Some(SESSION.into()),
        settings: settings_for("test/model", mode),
        ..params()
    }
}

fn rules(update: &Value) -> Vec<Value> {
    update["permission"].as_array().cloned().unwrap_or_default()
}

fn has(rules: &[Value], permission: &str, pattern: &str, action: &str) -> bool {
    rules.iter().any(|rule| {
        rule["permission"] == permission && rule["pattern"] == pattern && rule["action"] == action
    })
}

#[tokio::test]
async fn resumed_children_keep_native_approval_requirements() {
    let fake = Fake::start().await;
    fake.set_children(SESSION, &["child-1"]);
    fake.set_permission(
        "child-1",
        json!([{"permission": "read", "pattern": "/private/*", "action": "ask"}]),
    );
    let h = start_with(&fake, resumed(RuntimeMode::FullAccess)).await;
    assert!(has(
        &rules(&fake.updates_of("child-1")[0]),
        "read",
        "/private/*",
        "ask"
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn new_sessions_record_the_installed_permission_base() {
    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            settings: settings_for("test/model", RuntimeMode::ApprovalRequired),
            ..params()
        },
    )
    .await;
    let created = &fake.calls_of("create")[0];
    assert_eq!(
        created["metadata"]["goatPermissionBase"],
        created["permission"]
    );
    assert_eq!(created["metadata"]["goatSubagentDeny"], false);
    h.shutdown().await;
}

#[tokio::test]
async fn native_subagents_off_appends_an_owned_deny_for_the_session_and_its_children() {
    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            native_subagent_limit: Some(0),
            ..params()
        },
    )
    .await;
    let created = &fake.calls_of("create")[0];
    let permission = rules(created);
    assert_eq!(
        permission.last(),
        Some(&json!({"permission": "task", "pattern": "*", "action": "deny"}))
    );
    assert_eq!(created["metadata"]["goatSubagentDeny"], true);
    assert_eq!(created["metadata"]["goatPermissionBase"], full_access());
    h.send(
        "session.created",
        json!({"info": {"id": "child-1", "parentID": SESSION, "permission": []}}),
    )
    .await;
    let child = rules(&fake.updates_of("child-1")[0]);
    assert_eq!(
        child.last(),
        Some(&json!({"permission": "task", "pattern": "*", "action": "deny"}))
    );
    h.shutdown().await;
}

#[tokio::test]
async fn resumed_sessions_restore_policies_for_existing_children() {
    let fake = Fake::start().await;
    fake.set_children(SESSION, &["existing-child"]);
    fake.set_permission(
        SESSION,
        json!([{"permission": "edit", "pattern": "/protected/*", "action": "deny"}]),
    );
    fake.set_permission("existing-child", json!([{"permission": "bash", "pattern": "*", "action": "allow"}, {"permission": "edit", "pattern": "/child-private/*", "action": "deny"}]));
    let h = start_with(&fake, resumed(RuntimeMode::ApprovalRequired)).await;
    assert!(has(
        &rules(&fake.updates_of(SESSION)[0]),
        "edit",
        "/protected/*",
        "deny"
    ));
    let child = rules(&fake.updates_of("existing-child")[0]);
    assert!(!has(&child, "bash", "*", "allow"));
    assert!(has(&child, "edit", "/child-private/*", "deny"));
    h.shutdown().await;
}

#[tokio::test]
async fn resume_refuses_unowned_root_or_descendant_work_before_policies_or_mcp() {
    for busy in [SESSION, "child-1"] {
        let fake = Fake::start().await;
        fake.set_children(SESSION, &["child-1"]);
        fake.set_status(busy, "busy");
        let params = StartParams {
            mcp: McpEndpoint {
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "synthetic".into(),
            },
            ..resumed(RuntimeMode::FullAccess)
        };
        let Err((error, _, server)) = try_start(&fake, params, "", false).await else {
            panic!("{busy}: resumed")
        };
        assert_eq!(
            error.to_string(),
            "engine start failed: OpenCode session has unowned active work"
        );
        assert!(
            fake.count("update") == 0 && fake.count("mcp.add") == 0,
            "{busy}"
        );
        assert_eq!(server.closes(), 1);
    }
}

#[tokio::test]
async fn a_resumed_session_id_travels_as_one_path_segment() {
    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            resume: Some("ses/with space".into()),
            ..params()
        },
    )
    .await;
    assert_eq!(fake.calls_of("get")[0]["sessionID"], "ses/with space");
    assert_eq!(h.engine_ref(), "ses/with space");
    h.shutdown().await;
}

#[tokio::test]
async fn resume_does_not_rewrite_unchanged_policies_with_or_without_metadata() {
    for with_metadata in [true, false] {
        let fake = Fake::start().await;
        for id in [SESSION, "child-1"] {
            fake.set_permission(id, full_access());
            if with_metadata {
                fake.set_metadata(
                    id,
                    json!({"goatPermissionBase": full_access(), "goatSubagentDeny": false}),
                );
            }
        }
        fake.set_children(SESSION, &["child-1"]);
        let h = start_with(&fake, resumed(RuntimeMode::FullAccess)).await;
        assert_eq!(fake.count("update"), 0, "metadata={with_metadata}");
        h.shutdown().await;
    }
}

#[tokio::test]
async fn a_metadata_less_resume_keeps_a_native_deny_added_after_the_base() {
    let fake = Fake::start().await;
    fake.set_permission(SESSION, full_access());
    let first = start_with(&fake, resumed(RuntimeMode::FullAccess)).await;
    assert_eq!(fake.count("update"), 0);
    first.shutdown().await;
    let mut native = full_access();
    native
        .as_array_mut()
        .unwrap()
        .push(json!({"permission": "edit", "pattern": "*", "action": "deny"}));
    fake.set_permission(SESSION, native);
    let second = start_with(&fake, resumed(RuntimeMode::ApprovalRequired)).await;
    let update = fake.updates_of(SESSION).pop().unwrap();
    let edit = rules(&update)
        .into_iter()
        .filter(|rule| rule["permission"] == "edit" && rule["pattern"] == "*")
        .last();
    assert_eq!(edit.unwrap()["action"], "deny");
    second.shutdown().await;
}

#[tokio::test]
async fn unknown_legacy_bases_keep_restrictions_and_warn_about_dropped_allows() {
    let cases = [
        (
            json!([
                {"permission": "*", "pattern": "*", "action": "allow"},
                {"permission": "bash", "pattern": "*", "action": "ask"},
                {"permission": "edit", "pattern": "/private/*", "action": "deny"},
                {"permission": "bash", "pattern": "*", "action": "allow"},
            ]),
            RuntimeMode::ApprovalRequired,
            ("edit", "/private/*", "deny"),
        ),
        (
            json!([
                {"permission": "*", "pattern": "*", "action": "allow"},
                {"permission": "bash", "pattern": "/sensitive/*", "action": "ask"},
            ]),
            RuntimeMode::FullAccess,
            ("bash", "/sensitive/*", "ask"),
        ),
    ];
    for (native, mode, (permission, pattern, action)) in cases {
        let fake = Fake::start().await;
        fake.set_permission(SESSION, native);
        let h = start_with(&fake, resumed(mode)).await;
        let update = rules(&fake.updates_of(SESSION).pop().unwrap());
        assert!(has(&update, permission, pattern, action));
        assert!(!has(&update, "bash", "*", "allow"));
        let warnings: Vec<String> = h
            .sink
            .logs()
            .into_iter()
            .filter(|(level, _)| *level == LogLevel::Warn)
            .map(|(_, message)| message)
            .collect();
        assert!(
            warnings.iter().any(|message| message.contains(SESSION)
                && message.contains("unverified allow overrides were dropped")),
            "{warnings:?}"
        );
        h.shutdown().await;
    }
}

#[tokio::test]
async fn resume_checks_idle_before_applying_changed_root_and_child_policies() {
    let fake = Fake::start().await;
    fake.set_children(SESSION, &["child-1"]);
    let h = start_with(&fake, resumed(RuntimeMode::ApprovalRequired)).await;
    let calls = fake.calls();
    let index =
        |matches: &dyn Fn(&(String, Value)) -> bool| calls.iter().position(matches).unwrap();
    let status = index(&|(method, _)| method == "status");
    let root = index(&|(method, args)| method == "update" && args["sessionID"] == SESSION);
    let child = index(&|(method, args)| method == "update" && args["sessionID"] == "child-1");
    assert!(status < root && root < child, "{calls:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn the_goat_mcp_server_must_report_connected() {
    for status in ["failed", "disabled", "needs_auth", "missing"] {
        let fake = Fake::start().await;
        fake.set_mcp_status(status);
        let params = StartParams {
            mcp: McpEndpoint {
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "synthetic".into(),
            },
            ..params()
        };
        let Err((error, _, server)) = try_start(&fake, params, "", false).await else {
            panic!("{status}: started")
        };
        assert_eq!(
            error.to_string(),
            "engine start failed: OpenCode GOAT MCP server is not connected"
        );
        assert_eq!(fake.count("prompt"), 0);
        assert_eq!(server.closes(), 1);
    }
}

#[tokio::test]
async fn resume_removes_inherited_child_policy_from_an_earlier_parent_mode() {
    let fake = Fake::start().await;
    let prior = json!([{"permission": "*", "pattern": "*", "action": "deny"}, {"permission": "bash", "pattern": "*", "action": "deny"}]);
    fake.set_permission(SESSION, full_access());
    fake.set_metadata(SESSION, json!({"goatPermissionBase": full_access(), "goatPreviousPermissionBases": [prior.clone()]}));
    fake.set_children(SESSION, &["child-1"]);
    let mut child = prior.as_array().cloned().unwrap();
    child.push(json!({"permission": "edit", "pattern": "/private/*", "action": "deny"}));
    fake.set_permission("child-1", Value::Array(child));
    let h = start_with(&fake, resumed(RuntimeMode::FullAccess)).await;
    let update = rules(&fake.updates_of("child-1")[0]);
    assert!(!has(&update, "*", "*", "deny"));
    assert!(has(&update, "edit", "/private/*", "deny"));
    h.shutdown().await;
}

#[tokio::test]
async fn resume_replaces_a_childs_own_recorded_base_and_keeps_its_native_deny() {
    let fake = Fake::start().await;
    let old = json!([{"permission": "*", "pattern": "*", "action": "deny"}, {"permission": "bash", "pattern": "*", "action": "deny"}]);
    fake.set_children(SESSION, &["child-1"]);
    let mut child = old.as_array().cloned().unwrap();
    child.push(json!({"permission": "edit", "pattern": "/child-private/*", "action": "deny"}));
    fake.set_permission("child-1", Value::Array(child));
    fake.set_metadata("child-1", json!({"goatPermissionBase": old}));
    let h = start_with(&fake, resumed(RuntimeMode::FullAccess)).await;
    let update = rules(&fake.updates_of("child-1")[0]);
    assert!(!has(&update, "*", "*", "deny"));
    assert!(has(&update, "edit", "/child-private/*", "deny"));
    h.shutdown().await;
}

#[tokio::test]
async fn resume_records_the_previous_permission_base() {
    let fake = Fake::start().await;
    fake.set_permission(SESSION, full_access());
    fake.set_metadata(SESSION, json!({"goatPermissionBase": full_access()}));
    fake.set_children(SESSION, &["child-1"]);
    let h = start_with(&fake, resumed(RuntimeMode::ApprovalRequired)).await;
    assert_eq!(
        fake.updates_of(SESSION)[0]["metadata"]["goatPreviousPermissionBases"],
        json!([full_access()])
    );
    h.shutdown().await;
}

#[tokio::test]
async fn resume_keeps_a_goat_owned_subagent_deny_for_existing_children() {
    let fake = Fake::start().await;
    let deny = json!({"permission": "task", "pattern": "*", "action": "deny"});
    let mut root = full_access().as_array().cloned().unwrap();
    root.push(deny.clone());
    fake.set_permission(SESSION, Value::Array(root));
    fake.set_metadata(
        SESSION,
        json!({"goatPermissionBase": full_access(), "goatSubagentDeny": true}),
    );
    fake.set_children(SESSION, &["child-1"]);
    let h = start_with(&fake, resumed(RuntimeMode::FullAccess)).await;
    assert_eq!(rules(&fake.updates_of("child-1")[0]).last(), Some(&deny));
    h.shutdown().await;
}

#[tokio::test]
async fn resume_recognizes_a_previous_base_after_a_native_prefix() {
    let fake = Fake::start().await;
    let mut native = vec![json!({"permission": "old-prefix", "pattern": "*", "action": "allow"})];
    native.extend(full_access().as_array().cloned().unwrap());
    native.push(json!({"permission": "edit", "pattern": "/protected/*", "action": "deny"}));
    fake.set_permission(SESSION, Value::Array(native));
    fake.set_metadata(SESSION, json!({"goatPermissionBase": [{"permission": "unmatched", "pattern": "*", "action": "ask"}], "goatPreviousPermissionBases": [full_access()]}));
    let h = start_with(&fake, resumed(RuntimeMode::ApprovalRequired)).await;
    let update = rules(&fake.updates_of(SESSION)[0]);
    assert!(!update.iter().any(|rule| rule["permission"] == "old-prefix"
        || (rule["permission"] == "*" && rule["action"] == "allow")));
    assert!(has(&update, "edit", "/protected/*", "deny"));
    h.shutdown().await;
}
