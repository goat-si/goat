use serde_json::json;

use super::grants::*;
use super::{AppLeases, AppNeed, ScreenPause};
use goat2_contracts::ThreadId;

#[test]
fn wildcard_grant_never_escalates_to_foreground_or_desktop_wide() {
    let mut store = AgentGrantStore::default();
    store
        .grant_persistent("agent-1", "*", GrantAccess::Write, 1_000)
        .unwrap();

    // Background window-scoped write on a host-resolved non-excluded app is allowed.
    let bg_click = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "click",
        &json!({"pid": 42, "window_id": 7}),
        Some("com.apple.TextEdit"),
        GrantAccess::Write,
    );
    assert_eq!(
        store.evaluate(&bg_click),
        GrantVerdict::Allowed {
            source: GrantSource::PersistentWildcard
        }
    );

    // Negative: explicit foreground delivery NEVER escalates via wildcard `*`.
    let fg_click = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "click",
        &json!({"pid": 42, "window_id": 7, "delivery_mode": "foreground"}),
        Some("com.apple.TextEdit"),
        GrantAccess::Write,
    );
    assert_eq!(
        store.evaluate(&fg_click),
        GrantVerdict::EscalationDenied(EscalationReason::WildcardCannotEscalateForeground)
    );

    // Negative: bring_to_front / launch_app / nested foreground flag NEVER escalate.
    for (tool, args) in [
        ("bring_to_front", json!({"pid": 42})),
        ("launch_app", json!({"bundle_id": "com.apple.TextEdit"})),
        (
            "run_steps",
            json!({
                "app_scope": {"pid": 42, "window_id": 7},
                "steps": [{"tool": "click", "use_foreground": true}]
            }),
        ),
        (
            "run_steps",
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": {"apps": ["com.apple.TextEdit"], "delivery": "foreground"},
                "steps": [{"tool": "click", "args": {"pid": 42, "window_id": 7}}]
            }),
        ),
    ] {
        let check = GrantCheck::for_tool_call(
            "agent-1",
            "task-1",
            tool,
            &args,
            Some("com.apple.TextEdit"),
            GrantAccess::Write,
        );
        assert_eq!(
            store.evaluate(&check),
            GrantVerdict::EscalationDenied(EscalationReason::WildcardCannotEscalateForeground),
            "tool {tool} must not escalate via wildcard"
        );
    }

    // Negative: desktop-wide unscoped call (`AppNeed::Every`) NEVER escalates via wildcard.
    let desktop_hotkey = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "hotkey",
        &json!({"keys": ["cmd", "c"]}),
        None,
        GrantAccess::Write,
    );
    assert_eq!(
        store.evaluate(&desktop_hotkey),
        GrantVerdict::EscalationDenied(EscalationReason::WildcardCannotCoverDesktopWide)
    );

    // Negative: unresolved PID-only target NEVER escalates via wildcard.
    let unresolved = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "click",
        &json!({"pid": 42, "window_id": 7}),
        None,
        GrantAccess::Write,
    );
    assert_eq!(
        store.evaluate(&unresolved),
        GrantVerdict::EscalationDenied(EscalationReason::WildcardRequiresResolvedApp)
    );

    // Negative: excluded app is ALWAYS Excluded even with wildcard write grant.
    let excluded = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "click",
        &json!({"pid": 42, "window_id": 7}),
        Some("com.apple.keychainaccess"),
        GrantAccess::Write,
    );
    assert_eq!(store.evaluate(&excluded), GrantVerdict::Excluded);
}

#[test]
fn read_grant_never_escalates_to_write_and_rejects_partial_globs() {
    let mut store = AgentGrantStore::default();
    store
        .grant_persistent("agent-1", "com.apple.TextEdit", GrantAccess::Read, 10)
        .unwrap();

    let read_check = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "get_window_state",
        &json!({"pid": 7, "window_id": 3}),
        Some("com.apple.TextEdit"),
        GrantAccess::Read,
    );
    assert_eq!(
        store.evaluate(&read_check),
        GrantVerdict::Allowed {
            source: GrantSource::PersistentExact
        }
    );

    let write_check = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "click",
        &json!({"pid": 7, "window_id": 3}),
        Some("com.apple.TextEdit"),
        GrantAccess::Write,
    );
    assert_eq!(store.evaluate(&write_check), GrantVerdict::Ask);

    // Partial globs, newlines, ephemeral PIDs, and excluded apps are rejected.
    for bad in [
        "com.apple.*",
        "com.apple.TextEdit?",
        "com.apple.TextEdit\nfoo",
        "pid 123",
        "pid:123",
        "",
        "  com.apple.TextEdit  ",
    ] {
        assert!(
            store
                .grant_persistent("agent-1", bad, GrantAccess::Read, 10)
                .is_err(),
            "expected rejection for {bad:?}"
        );
    }
}

#[test]
fn per_task_memoization_declined_overrides_allowed_and_persistent_and_stays_in_memory() {
    let mut store = AgentGrantStore::default();
    store
        .grant_persistent("agent-1", "com.apple.TextEdit", GrantAccess::Write, 1_000)
        .unwrap();
    store
        .memo_mut()
        .record_allow_in_task("task-1", "com.apple.Notes", GrantAccess::Write)
        .unwrap();

    // Allowed in task works for task-1, not task-2.
    let notes_t1 = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "type_text",
        &json!({"pid": 8, "window_id": 2, "text": "hi"}),
        Some("com.apple.Notes"),
        GrantAccess::Write,
    );
    assert_eq!(
        store.evaluate(&notes_t1),
        GrantVerdict::Allowed {
            source: GrantSource::AllowedInTask
        }
    );
    let notes_t2 = GrantCheck {
        task_id: "task-2",
        ..notes_t1.clone()
    };
    assert_eq!(store.evaluate(&notes_t2), GrantVerdict::Ask);

    // Declining in task-1 evicts allowed_in_task AND overrides persistent grant for task-1.
    store
        .memo_mut()
        .record_decline_in_task("task-1", "com.apple.Notes", GrantAccess::Read)
        .unwrap();
    store
        .memo_mut()
        .record_decline_in_task("task-1", "com.apple.TextEdit", GrantAccess::Write)
        .unwrap();

    assert_eq!(store.evaluate(&notes_t1), GrantVerdict::DeclinedInTask);
    assert_eq!(
        store
            .memo_mut()
            .record_allow_in_task("task-1", "com.apple.Notes", GrantAccess::Write),
        Err(GrantError::DeclinedInTask)
    );

    let textedit_t1 = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "click",
        &json!({"pid": 7, "window_id": 3}),
        Some("com.apple.TextEdit"),
        GrantAccess::Write,
    );
    assert_eq!(store.evaluate(&textedit_t1), GrantVerdict::DeclinedInTask);

    // Clearing task-1 restores persistent grant evaluation without affecting disk state.
    store.memo_mut().clear_task("task-1");
    assert_eq!(
        store.evaluate(&textedit_t1),
        GrantVerdict::Allowed {
            source: GrantSource::PersistentExact
        }
    );

    // Persistence round-trip stores durable grants only, never task memos, and rejects bad schema.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent-grants.json");
    store
        .memo_mut()
        .record_allow_in_task("task-9", "com.apple.Notes", GrantAccess::Write)
        .unwrap();
    store.save_to_path(&path).unwrap();

    let reloaded = AgentGrantStore::load_from_path(&path).unwrap();
    assert_eq!(reloaded.memo().allowed_count("task-9"), 0);
    assert_eq!(
        reloaded.evaluate(&textedit_t1),
        GrantVerdict::Allowed {
            source: GrantSource::PersistentExact
        }
    );

    std::fs::write(&path, r#"{"schemaVersion":99,"grants":{}}"#).unwrap();
    assert_eq!(
        AgentGrantStore::load_from_path(&path).unwrap_err(),
        GrantError::UnsupportedSchemaVersion(99)
    );
}

#[test]
fn admit_with_grants_combines_lease_and_non_escalation_gates() {
    let pause = ScreenPause::default();
    let leases = AppLeases::default();
    let mut grants = AgentGrantStore::default();
    grants
        .grant_persistent("agent-1", "*", GrantAccess::Write, 1_000)
        .unwrap();

    let fg = GrantCheck::for_tool_call(
        "agent-1",
        "task-1",
        "bring_to_front",
        &json!({"pid": 7}),
        Some("com.apple.TextEdit"),
        GrantAccess::Write,
    );
    assert_eq!(
        admit_with_grants(&pause, &leases, &grants, &ThreadId::new("t1"), &fg, 2_000),
        Err(AdmitWithGrantsError::Grant(
            GrantVerdict::EscalationDenied(EscalationReason::WildcardCannotEscalateForeground)
        ))
    );

    let bg = GrantCheck {
        agent_id: "agent-1",
        task_id: "task-1",
        need: AppNeed::App {
            pid: 7,
            window_id: 3,
            app: Some("com.apple.TextEdit".into()),
        },
        access: GrantAccess::Write,
        foreground_takeover: false,
        read_app: Some("com.apple.TextEdit"),
    };
    assert_eq!(
        admit_with_grants(&pause, &leases, &grants, &ThreadId::new("t1"), &bg, 2_000),
        Ok(GrantSource::PersistentWildcard)
    );
}
