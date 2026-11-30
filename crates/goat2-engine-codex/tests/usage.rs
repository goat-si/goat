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
    let go = snap(json!({"planType": "go", "primary": {"usedPercent": -5}}));
    assert_eq!(
        ids(&go),
        [("primary".to_string(), UsageWindowKind::Monthly, 0.0)]
    );
}

#[test]
fn odd_but_schema_valid_frames_decode_and_map_like_v1() {
    // Unknown plan, fractional percent, extra fields: decoded, not dropped.
    let s = snap(
        json!({"limitId": "", "planType": "plus_2027", "limitName": "x", "credits": null,
        "primary": {"usedPercent": 12.5, "windowDurationMins": 0, "extra": true},
        "secondary": {"usedPercent": 3, "windowDurationMins": -60}}),
    );
    let w = windows(&s);
    // An empty limitId is the main allowance (v1 truthiness); 0 and negative lengths are taken
    // as given, so both windows read as session windows.
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].used_percent, 12.5);
    assert_eq!(w[0].window_duration_mins, Some(0));
    assert_eq!(w[1].kind, UsageWindowKind::Session);
    assert_eq!(
        w[1].window_duration_mins, None,
        "negative has no u64 length"
    );
    // A length beyond the wire's safe integer is left out rather than failing the frame.
    let huge =
        snap(json!({"primary": {"usedPercent": 1, "windowDurationMins": 9007199254740992_i64}}));
    assert_eq!(windows(&huge)[0].window_duration_mins, None);
    assert_eq!(windows(&huge)[0].kind, UsageWindowKind::Monthly);
    // An empty-limitId update merges into the main allowance.
    let merged = merge(
        Some(snap(json!({"primary": {"usedPercent": 1}}))),
        snap(json!({"limitId": "", "primary": {"usedPercent": 2}})),
    );
    assert_eq!(ids(&merged.unwrap())[0].2, 2.0);
}

#[test]
fn clearing_the_last_window_reaches_the_host_and_restoring_it_does_too() {
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert_eq!(usage.changed(&instance, 1_000).unwrap().windows.len(), 1);
    usage.on_update(snap(json!({"primary": null})));
    let cleared = usage.changed(&instance, 2_000).expect("the clear goes out");
    assert!(cleared.windows.is_empty());
    assert!(usage.changed(&instance, 3_000).is_none(), "once");
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert_eq!(usage.changed(&instance, 4_000).unwrap().windows.len(), 1);
    // A repeat after a change is still quiet; a new value is not.
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(usage.changed(&instance, 5_000).is_none());
    usage.on_update(snap(json!({"primary": {"usedPercent": 11}})));
    assert!(usage.changed(&instance, 6_000).is_some());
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
        usage.changed(&instance, 0_000).is_none(),
        "nothing known yet"
    );
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    let first = usage.changed(&instance, 1_000).unwrap();
    assert_eq!(first.provider_instance_id, instance);
    assert_eq!(first.checked_at, "1970-01-01T00:00:01.000Z");
    assert_eq!(first.windows.len(), 1);
    // A token tick repeating the same limits: nothing new.
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(usage.changed(&instance, 2_000).is_none());
    usage.on_update(snap(json!({"primary": {"usedPercent": 12}})));
    assert_eq!(
        usage.changed(&instance, 3_000).unwrap().windows[0].used_percent,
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
    let s = usage.changed(&instance, 0).unwrap();
    assert_eq!(s.windows[0].used_percent, 55.0);
    assert_eq!(s.account_id.as_deref(), Some("acct-1"));
    // Answered with nothing newer: the codex entry of rateLimitsByLimitId wins over rateLimits.
    let mut fresh = AccountUsage::default();
    let sent = fresh.generation();
    fresh.on_read(sent, read);
    assert_eq!(
        fresh.changed(&instance, 0).unwrap().windows[0].used_percent,
        30.0
    );
}

/// The same windows go out again once a minute has passed, so checkedAt says when they were
/// last verified (lane E2's usage freshness; REVERIFY_MS); changed windows go out at once.
#[test]
fn unchanged_windows_are_verified_again_after_a_minute() {
    use goat2_engine_codex::usage::REVERIFY_MS;
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    let t0 = 1_795_900_000_000_i64;
    let first = usage.changed(&instance, t0).unwrap();
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(
        usage.changed(&instance, t0 + REVERIFY_MS - 1).is_none(),
        "within a minute"
    );
    let again = usage
        .changed(&instance, t0 + REVERIFY_MS)
        .expect("verified again");
    assert_eq!(again.windows, first.windows);
    assert!(
        again.checked_at > first.checked_at,
        "{} vs {}",
        again.checked_at,
        first.checked_at
    );
    // The minute counts from the last one handed over.
    assert!(usage.changed(&instance, t0 + REVERIFY_MS + 1).is_none());
    usage.on_update(snap(json!({"primary": {"usedPercent": 11}})));
    assert!(
        usage.changed(&instance, t0 + REVERIFY_MS + 2).is_some(),
        "a change goes out at once"
    );
    // A clock that went back never re-sends early.
    assert!(usage.changed(&instance, t0).is_none());
}

/// A model-specific limit observes nothing of the main allowance (pen-cc-03 round 2 on ff5760d):
/// it is not merged and does not count as verifying the windows.
#[test]
fn a_model_specific_update_verifies_nothing() {
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    assert!(usage.on_update(snap(json!({"primary": {"usedPercent": 10}}))));
    assert!(usage.changed(&instance, 0).is_some());
    assert!(!usage.on_update(snap(
        json!({"limitId": "gpt-x", "primary": {"usedPercent": 90}})
    )));
    assert_eq!(
        usage
            .changed(&instance, 1)
            .map(|s| s.windows[0].used_percent),
        None
    );
}

/// A read answered after a sparse notification keeps the notification's windows and fills the
/// ones it did not mention (pen-cc-03 round 2).
#[test]
fn a_late_read_fills_what_newer_notifications_did_not_set() {
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    let sent = usage.generation();
    usage.on_update(snap(
        json!({"primary": {"usedPercent": 55, "windowDurationMins": 300}}),
    ));
    let read: RateLimitsRead = serde_json::from_value(json!({"rateLimits": {
        "primary": {"usedPercent": 1, "windowDurationMins": 300},
        "secondary": {"usedPercent": 20, "windowDurationMins": 10080}}}))
    .unwrap();
    usage.on_read(sent, read);
    let s = usage.changed(&instance, 0).unwrap();
    let percent: Vec<f64> = s.windows.iter().map(|w| w.used_percent).collect();
    assert_eq!(percent, [55.0, 20.0], "{s:?}");
}

/// The account a read names is part of what the host is told: the same windows with a newly
/// known account go out at once (pen-cc-03 round 2).
#[test]
fn a_newly_known_account_goes_out_at_once() {
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    let sent = usage.generation();
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(usage.changed(&instance, 0).unwrap().account_id.is_none());
    let read: RateLimitsRead =
        serde_json::from_value(json!({"accountId": "acct-1", "rateLimits": {}})).unwrap();
    usage.on_read(sent, read);
    assert_eq!(
        usage.changed(&instance, 1).unwrap().account_id.as_deref(),
        Some("acct-1")
    );
}

/// A failed read reports unavailable with the windows the session holds, or none (lane C C5-17);
/// the next successful observation clears the status at once.
#[test]
fn a_failed_read_is_unavailable_with_what_the_session_holds() {
    use goat2_contracts::ProviderUsageStatus;
    let instance = ProviderInstanceId::new("codex");
    let mut fresh = AccountUsage::default();
    let none = fresh.unavailable(&instance, 0).unwrap();
    assert_eq!(none.status, Some(ProviderUsageStatus::Unavailable));
    assert!(none.windows.is_empty());
    let mut usage = AccountUsage::default();
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    usage.changed(&instance, 0).unwrap();
    let held = usage.unavailable(&instance, 1).unwrap();
    assert_eq!(held.status, Some(ProviderUsageStatus::Unavailable));
    assert_eq!(held.windows.len(), 1);
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    let ok = usage
        .changed(&instance, 2)
        .expect("the status clears at once");
    assert_eq!(ok.status, None);
}
