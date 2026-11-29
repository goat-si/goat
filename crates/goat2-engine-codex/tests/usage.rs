//! Codex rate limits as the host's usage snapshot (src/usage.rs; v1 codexUsageLimits.ts).

use goat2_contracts::{ProviderInstanceId, UsageWindowKind};
use goat2_engine_codex::usage::{AccountUsage, RateLimitSnapshot, RateLimitsRead, merge, windows};
use serde_json::{Value, json};

fn snap(v: Value) -> RateLimitSnapshot {
    serde_json::from_value(v).unwrap()
}

fn ids(s: &RateLimitSnapshot) -> Vec<(String, UsageWindowKind, f64)> {
    windows(s)
        .into_iter()
        .map(|w| (w.id, w.kind, w.used_percent))
        .collect()
}

#[test]
fn paid_plans_have_a_session_and_a_weekly_window() {
    let s = snap(json!({"limitId": "codex", "planType": "plus",
        "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300},
        "secondary": {"usedPercent": 7, "resetsAt": null}}));
    let w = windows(&s);
    assert_eq!(w.len(), 2);
    assert_eq!(
        (w[0].id.as_str(), w[0].label.as_str()),
        ("primary", "Session")
    );
    assert_eq!(w[0].used_percent, 42.0);
    assert_eq!(w[0].window_duration_mins, Some(300));
    assert_eq!(w[0].resets_at.as_deref(), Some("2026-11-29T12:00:00.000Z"));
    assert_eq!(
        (w[1].id.as_str(), w[1].label.as_str()),
        ("secondary", "Weekly")
    );
    assert_eq!(w[1].window_duration_mins, Some(7 * 24 * 60));
    assert_eq!(w[1].resets_at, None);
}

#[test]
fn free_and_go_plans_have_a_monthly_primary() {
    let s = snap(json!({"planType": "free", "primary": {"usedPercent": 150}}));
    assert_eq!(
        ids(&s),
        [("primary".to_string(), UsageWindowKind::Monthly, 100.0)]
    );
}

#[test]
fn updates_are_sparse_and_model_limits_never_replace_the_main_one() {
    let first = snap(json!({"limitId": "codex", "planType": "pro",
        "primary": {"usedPercent": 10}, "secondary": {"usedPercent": 20}}));
    // Omitted keeps, null clears.
    let merged = merge(Some(first), snap(json!({"primary": {"usedPercent": 11}}))).unwrap();
    assert_eq!(ids(&merged).len(), 2);
    assert_eq!(ids(&merged)[0].2, 11.0);
    let merged = merge(Some(merged), snap(json!({"secondary": null}))).unwrap();
    assert_eq!(ids(&merged).len(), 1);
    // A model-specific snapshot is ignored.
    let kept = merge(
        Some(merged.clone()),
        snap(json!({"limitId": "gpt-6-luna", "primary": {"usedPercent": 99}})),
    );
    assert_eq!(kept, Some(merged));
    assert!(
        windows(&snap(
            json!({"limitId": "other", "primary": {"usedPercent": 5}})
        ))
        .is_empty()
    );
}

#[test]
fn a_spent_credit_limit_beside_plan_windows_does_not_exhaust_the_account() {
    let s = snap(json!({"primary": {"usedPercent": 50},
        "individualLimit": {"limit": "100", "used": "100", "remainingPercent": 0, "resetsAt": 1795953600}}));
    let w = windows(&s);
    let credit = w.iter().find(|w| w.id == "individual").unwrap();
    assert_eq!(credit.kind, UsageWindowKind::Monthly);
    assert_eq!(credit.label, "Monthly credit limit");
    assert_eq!(credit.used_percent, 100.0);
    assert_eq!(credit.exhausted, Some(false));
    // Alone, nothing overrides the full percentage.
    let alone = snap(
        json!({"individualLimit": {"limit": "1", "used": "1", "remainingPercent": 0, "resetsAt": 1}}),
    );
    assert_eq!(windows(&alone)[0].exhausted, None);
}

#[test]
fn the_host_gets_a_snapshot_only_when_windows_change() {
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    assert!(
        usage.changed(&instance, "t0".into()).is_none(),
        "nothing known yet"
    );
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    let first = usage.changed(&instance, "t1".into()).unwrap();
    assert_eq!(first.provider_instance_id, instance);
    assert_eq!(first.checked_at, "t1");
    assert_eq!(first.windows.len(), 1);
    // A token tick repeating the same limits: nothing new.
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(usage.changed(&instance, "t2".into()).is_none());
    usage.on_update(snap(json!({"primary": {"usedPercent": 12}})));
    assert_eq!(
        usage.changed(&instance, "t3".into()).unwrap().windows[0].used_percent,
        12.0
    );
}

#[test]
fn a_read_answered_after_a_notification_does_not_overwrite_it() {
    let instance = ProviderInstanceId::new("codex-2");
    let mut usage = AccountUsage::default();
    let read: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "acct-1",
        "rateLimits": {"primary": {"usedPercent": 1}},
        "rateLimitsByLimitId": {"codex": {"primary": {"usedPercent": 30}}, "other": {"primary": {"usedPercent": 90}}}
    }))
    .unwrap();
    // Sent before a notification, answered after it: the notification's value stays.
    let sent = usage.generation();
    usage.on_update(snap(json!({"primary": {"usedPercent": 55}})));
    usage.on_read(sent, read.clone());
    let s = usage.changed(&instance, "t".into()).unwrap();
    assert_eq!(s.windows[0].used_percent, 55.0);
    assert_eq!(s.account_id.as_deref(), Some("acct-1"));
    // Answered with nothing newer: the codex entry of rateLimitsByLimitId wins over rateLimits.
    let mut fresh = AccountUsage::default();
    let sent = fresh.generation();
    fresh.on_read(sent, read);
    assert_eq!(
        fresh.changed(&instance, "t".into()).unwrap().windows[0].used_percent,
        30.0
    );
}
