use goat2_contracts::{ChildCounts, ProviderUsageSnapshot, ProviderWireUsage, ServerProviderEntry};
use serde_json::json;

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
        model_preferences: None,
        sub_id: "sub".into(),
        providers: vec![parsed],
        provider_handoff: false,
    };
    let wire = serde_json::to_string(&frame).unwrap();
    assert!(!wire.contains("accountId") && !wire.contains("private"));
}
