use goat2_contracts::{ChildCounts, ProviderUsageSnapshot, ProviderWireUsage, ServerProviderEntry};
use serde_json::json;

#[test]
fn provider_toggle_false_is_serialized_and_plan_capability_is_preserved() {
    let mut old: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/server_provider_entry/codex.json")).unwrap();
    old.as_object_mut()
        .unwrap()
        .remove("showInteractionModeToggle");
    let mut entry: ServerProviderEntry = serde_json::from_value(old).unwrap();
    entry.show_interaction_mode_toggle = false;
    entry.plan_mode = goat2_contracts::ProviderPlanMode {
        supported: false,
        reason: Some("unsupported".into()),
    };
    let value = serde_json::to_value(entry).unwrap();
    assert_eq!(value["showInteractionModeToggle"], false);
    assert_eq!(
        value["planMode"],
        json!({"supported": false, "reason": "unsupported"})
    );
}

#[test]
fn child_counts_old_and_new() {
    let old: ChildCounts = serde_json::from_value(json!({"running": 1, "total": 2})).unwrap();
    assert_eq!((old.needs_you, old.failed, old.done), (0, 0, 0));
    assert_eq!(
        serde_json::to_value(old).unwrap(),
        json!({"running": 1, "total": 2})
    );
    let new = json!({"running": 1, "total": 4, "needsYou": 1, "failed": 2, "done": 1});
    let counts: ChildCounts = serde_json::from_value(new.clone()).unwrap();
    assert_eq!(serde_json::to_value(counts).unwrap(), new);
}

#[test]
fn provider_usage_is_present_without_account_id() {
    let mut entry: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/server_provider_entry/codex.json")).unwrap();
    entry["usage"] = json!({"providerInstanceId":"codex", "accountId":"private", "checkedAt":"2026-11-30T00:00:00Z", "windows":[]});
    let parsed: ServerProviderEntry = serde_json::from_value(entry).unwrap();
    let wire = serde_json::to_value(parsed).unwrap();
    assert_eq!(wire["usage"]["providerInstanceId"], "codex");
    assert!(wire["usage"].get("accountId").is_none());
    let snapshot: ProviderUsageSnapshot = serde_json::from_value(json!({"providerInstanceId":"codex", "accountId":"private", "checkedAt":"2026-11-30T00:00:00Z", "windows":[]})).unwrap();
    let safe = ProviderWireUsage::from(snapshot);
    let mut parsed: ServerProviderEntry =
        serde_json::from_str(include_str!("fixtures/server_provider_entry/codex.json")).unwrap();
    parsed.usage = Some(safe);
    let frame = goat2_contracts::HostFrame::Providers {
        sub_id: "sub".into(),
        machine: None,
        providers: vec![parsed],
        provider_handoff: false,
    };
    let wire = serde_json::to_string(&frame).unwrap();
    assert!(!wire.contains("accountId") && !wire.contains("private"));
}
