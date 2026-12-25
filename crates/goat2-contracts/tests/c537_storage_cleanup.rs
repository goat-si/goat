use goat2_contracts::{ClientFrame, HostSettingsFile, storage_cleanup::*};
use serde_json::json;

#[test]
fn old_settings_read_owner_defaults_and_v1_null_override() {
    let s: HostSettingsFile =
        serde_json::from_value(json!({"version":1,"settings":{"worktreeCleanup":null}})).unwrap();
    let s = s.settings;
    assert!(s.worktree_cleanup.is_none());
    assert_eq!(s.storage_cleanup, StorageCleanupSettings::default());
    assert!(s.storage_cleanup.worktree_on_merge);
    assert!(s.storage_cleanup.worktree_cleanup_preview);
    assert_eq!(s.storage_cleanup.worktree_after_days, Some(7));
}

#[test]
fn patch_distinguishes_null_from_absent_and_rejects_unknown() {
    let frame: ClientFrame = serde_json::from_value(json!({"type":"update_settings","reqId":"r","clientRequestId":"k","storageCleanup":{"worktreeAfterDays":null}})).unwrap();
    let ClientFrame::UpdateSettings {
        storage_cleanup: Some(patch),
        ..
    } = frame
    else {
        panic!("expected update")
    };
    assert_eq!(patch.worktree_after_days, Some(None));
    assert_eq!(patch.worktree_keep_recent, None);
    let mut s = StorageCleanupSettings::default();
    patch.apply(&mut s);
    assert_eq!(s.worktree_after_days, None);
    assert_eq!(s.worktree_keep_recent, Some(15));
    let bad = json!({"type":"update_settings","reqId":"r","clientRequestId":"k","storageCleanup":{"worktreeKeepWhen":"private-future"}});
    let error = serde_json::from_value::<ClientFrame>(bad)
        .unwrap_err()
        .to_string();
    assert_eq!(error, "invalid client frame");
}

#[test]
fn open_enums_roundtrip_and_bad_writes_fail() {
    let s: StorageCleanupSettings =
        serde_json::from_value(json!({"worktreeKeepWhen":"future"})).unwrap();
    assert_eq!(
        serde_json::to_value(&s).unwrap()["worktreeKeepWhen"],
        "future"
    );
    let mut s = s;
    s.worktree_after_days = Some(3651);
    assert!(serde_json::to_value(&s).is_err());
    let raw = json!({"trigger":"future-trigger","startedAt":"2026-11-30T00:00:00Z","finishedAt":"2026-11-30T00:00:00Z","entries":[],"counts":{"removed":0,"kept":0,"failed":0},"omittedCount":0,"bytesFreed":0});
    let mut report: StorageCleanupReport = serde_json::from_value(raw).unwrap();
    assert_eq!(
        serde_json::to_value(&report).unwrap()["trigger"],
        "future-trigger"
    );
    report.omitted_count = 9_007_199_254_740_992;
    assert!(serde_json::to_value(report).is_err());
}

#[test]
fn old_custom_rules_and_partial_patches_keep_unspecified_values() {
    let rules: WorktreeCleanupRules = serde_json::from_value(json!({
        "worktreeAfterDays": 8, "worktreeOnMerge": false,
        "worktreeOnDelete": true, "worktreeUnchanged": false
    }))
    .unwrap();
    assert_eq!(
        rules.worktree_keep_when,
        WorktreeKeepWhen::UncommittedChanges
    );
    assert_eq!(rules.worktree_settled_after_days, None);
    assert!(!rules.worktree_on_archive);
    assert!(!rules.worktree_snapshot_changes);
    assert_eq!(rules.worktree_keep_recent, None);
    let mut rules = rules;
    let patch: WorktreeCleanupRulesPatch =
        serde_json::from_value(json!({"worktreeAfterDays":null})).unwrap();
    patch.apply(&mut rules);
    assert_eq!(rules.worktree_after_days, None);
    assert!(rules.worktree_on_delete);
    let invalid = StorageCleanupSettingsPatch {
        worktree_keep_recent: Some(Some(1001)),
        ..Default::default()
    };
    assert!(serde_json::to_value(invalid).is_err());
}

#[test]
fn host_written_values_are_checked_before_sending() {
    let mut preview: WorktreeCleanupPreview = serde_json::from_value(json!({"id":"p","plannedCount":0,"startedAt":"2026-11-30T00:00:00Z","seenAt":null,"activatesAt":null,"requiresConfirmation":true})).unwrap();
    preview.id.0 = "".into();
    assert!(serde_json::to_value(&preview).is_err());
    preview.id.0 = "p".into();
    preview.started_at.0 = "not-a-time".into();
    assert!(serde_json::to_value(preview).is_err());
    let secret = "private-count";
    let raw = json!({"id":"p","plannedCount":secret,"startedAt":"2026-11-30T00:00:00Z","seenAt":null,"activatesAt":null,"requiresConfirmation":true});
    assert!(
        !serde_json::from_value::<WorktreeCleanupPreview>(raw)
            .unwrap_err()
            .to_string()
            .contains(secret)
    );
}

#[test]
fn report_enforces_serialized_byte_budget_as_well_as_entry_count() {
    let entry: StorageCleanupReportEntry = serde_json::from_value(json!({
        "kind":"worktree", "outcome":"kept", "reason":"x", "path":null,
        "projectPath":null, "threadId":null, "threadTitle":null, "bytes":null, "files":null
    }))
    .unwrap();
    let mut report: StorageCleanupReport = serde_json::from_value(json!({
        "trigger":"manual", "startedAt":"2026-11-30T00:00:00Z", "finishedAt":"2026-11-30T00:00:00Z",
        "entries":[], "counts":{"removed":0,"kept":0,"failed":0}, "omittedCount":0,"bytesFreed":0
    }))
    .unwrap();
    let mut large = entry;
    large.path = Some(CleanupPath("\0".repeat(4096)));
    large.project_path = Some(CleanupPath("\0".repeat(4096)));
    report.entries = vec![large; 100];
    assert!(serde_json::to_value(&report).is_err());
    let mut raw = json!({"trigger":"manual", "startedAt":"2026-11-30T00:00:00Z", "finishedAt":"2026-11-30T00:00:00Z", "entries":[], "counts":{"removed":0,"kept":0,"failed":0}, "omittedCount":0,"bytesFreed":0});
    let entries: Vec<_> = report
        .entries
        .iter()
        .map(|e| serde_json::to_value(e).unwrap())
        .collect();
    raw["entries"] = json!(entries);
    assert!(serde_json::from_value::<StorageCleanupReport>(raw).is_err());
}

#[test]
fn file_settings_preserve_duplicate_field_refusal() {
    let duplicate = r#"{"version":1,"settings":{"worktreeOnMerge":true,"goatBotAlerts":"off","goatBotAlerts":"needs_you"}}"#;
    assert!(serde_json::from_str::<HostSettingsFile>(duplicate).is_err());
    let nested_duplicate = r#"{"version":1,"settings":{"storageCleanup":{"worktreeOnMerge":true,"worktreeOnMerge":false}}}"#;
    assert!(serde_json::from_str::<HostSettingsFile>(nested_duplicate).is_err());
}

/// Every client loads the settings when it starts, so the defaults of these two stay off the wire.
#[test]
fn build_output_settings_are_sent_only_when_they_are_not_the_default() {
    let keys = ["worktreeBuildOutputHours", "worktreeBuildOutputBudgetGib"];
    let mut settings = StorageCleanupSettings::default();
    let sent = json!(settings);
    let shown = settings.shown();
    for (key, default) in keys.iter().zip([24, 50]) {
        assert_eq!(sent.get(key), None);
        assert_eq!(shown[key], json!(default));
    }
    settings.worktree_build_output_hours = None;
    settings.worktree_build_output_budget_gib = Some(7);
    let sent = json!(settings);
    assert_eq!(
        sent.get(keys[0]),
        Some(&json!(null)),
        "off is not the default"
    );
    assert_eq!(sent[keys[1]], json!(7));
    assert_eq!(settings.shown(), sent);
    let back: StorageCleanupSettings = serde_json::from_value(sent).unwrap();
    assert_eq!(back, settings);
}
