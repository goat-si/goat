//! Codex rate limits as the host's usage snapshot (`goat2_usage::codex::usage`; v1 codexUsageLimits.ts).

use goat2_contracts::{ProviderInstanceId, UsageWindowKind};
use goat2_usage::codex::usage::{
    AccountUsage, RateLimitSnapshot, RateLimitsRead, merge, read_has_main_limit,
    snapshot_from_read, windows,
};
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
fn unlimited_spend_control_limit_is_ignored_and_clears_prior_finite_limit() {
    // Codex 0.179.0: limit="unlimited" carries remainingPercent=100 for compatibility and must be
    // ignored for display and warnings.
    let unlimited = snap(json!({
        "primary": {"usedPercent": 25, "resetsAt": 1_795_953_600},
        "individualLimit": {
            "limit": "unlimited",
            "used": "12.50",
            "remainingPercent": 100,
            "resetsAt": 1_795_953_600,
            "unit": "usd"
        }
    }));
    let w = windows(&unlimited);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].id, "primary");

    // Case-insensitive and whitespace-tolerant matching on "unlimited".
    let only_unlimited = snap(json!({
        "individualLimit": {
            "limit": " Unlimited ",
            "used": "0",
            "remainingPercent": 100,
            "resetsAt": 1_795_953_600,
            "unit": "credit"
        }
    }));
    assert!(windows(&only_unlimited).is_empty());

    // Finite cap with 0.179.0 "unit": "usd" still emits the individual window.
    let finite_usd = snap(json!({
        "individualLimit": {
            "limit": "50.00",
            "used": "30.00",
            "remainingPercent": 40,
            "resetsAt": 1_795_953_600,
            "unit": "usd"
        }
    }));
    let finite_w = windows(&finite_usd);
    assert_eq!(finite_w.len(), 1);
    assert_eq!(finite_w[0].id, "individual");
    assert_eq!(finite_w[0].used_percent, 60.0);

    // AccountUsage transition: finite exhausted individual limit -> unlimited clears the window
    // and clears usage_limit_reset_at.
    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    usage.on_update(snap(json!({
        "individualLimit": {
            "limit": "100",
            "used": "100",
            "remainingPercent": 0,
            "resetsAt": 1_900_003_600,
            "unit": "credit"
        }
    })));
    let first = usage.changed(&instance, 1_900_000_000_000).unwrap();
    assert_eq!(first.windows.len(), 1);
    assert_eq!(
        usage.usage_limit_reset_at(1_900_000_000_000),
        Some(goat2_engine_codex::items::rfc3339_ms(1_900_003_600_000))
    );
    usage.on_update(snap(json!({
        "individualLimit": {
            "limit": "unlimited",
            "used": "100",
            "remainingPercent": 100,
            "resetsAt": 1_900_003_600,
            "unit": "usd"
        }
    })));
    let cleared = usage.changed(&instance, 1_900_000_001_000).unwrap();
    assert!(cleared.windows.is_empty());
    assert_eq!(usage.usage_limit_reset_at(1_900_000_001_000), None);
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
    use goat2_usage::codex::usage::REVERIFY_MS;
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

#[test]
fn token_usage_updated_payload_maps_to_thread_token_usage_snapshot() {
    use goat2_usage::codex::usage::parse_token_usage;

    let payload = json!({
        "total": {
            "totalTokens": 47211,
            "inputTokens": 47195,
            "cachedInputTokens": 32256,
            "cacheWriteInputTokens": 0,
            "outputTokens": 16,
            "reasoningOutputTokens": 4
        },
        "last": {
            "totalTokens": 25785,
            "inputTokens": 25777,
            "cachedInputTokens": 21248,
            "cacheWriteInputTokens": 0,
            "outputTokens": 8,
            "reasoningOutputTokens": 2
        },
        "modelContextWindow": 258400
    });
    let snap = parse_token_usage(&payload).expect("parsed token usage");
    assert_eq!(snap.used_tokens, 25785);
    assert_eq!(snap.total_processed_tokens, Some(47211));
    assert_eq!(snap.max_tokens, Some(258400));
    assert_eq!(snap.input_tokens, Some(47195));
    assert_eq!(snap.cached_input_tokens, Some(32256));
    assert_eq!(snap.output_tokens, Some(16));
    assert_eq!(snap.reasoning_output_tokens, Some(4));
    assert_eq!(snap.last_used_tokens, Some(25785));
    assert_eq!(snap.last_input_tokens, Some(25777));
    assert_eq!(snap.last_cached_input_tokens, Some(21248));
    assert_eq!(snap.last_output_tokens, Some(8));
    assert_eq!(snap.last_reasoning_output_tokens, Some(2));

    // Malformed or empty payloads are ignored cleanly; non-positive context window is omitted.
    assert!(parse_token_usage(&Value::Null).is_none());
    assert!(parse_token_usage(&json!({})).is_none());
    let no_window = parse_token_usage(&json!({
        "last": {"totalTokens": 100, "inputTokens": 80, "outputTokens": 20},
        "modelContextWindow": 0
    }))
    .expect("valid without window");
    assert_eq!(no_window.used_tokens, 100);
    assert_eq!(no_window.max_tokens, None);
}

#[test]
fn snapshot_from_read_maps_session_and_weekly_windows() {
    let instance = ProviderInstanceId::new("codex");
    let read: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "acct-pro-1",
        "rateLimits": {
            "limitId": "codex",
            "planType": "pro",
            "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300},
            "secondary": {"usedPercent": 12, "resetsAt": 1796558400, "windowDurationMins": 10080}
        }
    }))
    .unwrap();
    assert!(read_has_main_limit(&read));
    let snap = snapshot_from_read(&instance, read, 1_795_953_600_000);
    assert_eq!(snap.provider_instance_id, instance);
    assert_eq!(snap.account_id.as_deref(), Some("acct-pro-1"));
    assert_eq!(snap.checked_at, "2026-11-29T12:00:00.000Z");
    assert_eq!(snap.status, None);
    assert_eq!(snap.windows.len(), 2);
    assert_eq!(snap.windows[0].kind, UsageWindowKind::Session);
    assert_eq!(snap.windows[0].label, "Session");
    assert_eq!(snap.windows[0].used_percent, 42.0);
    assert_eq!(snap.windows[0].window_duration_mins, Some(300));
    assert_eq!(snap.windows[1].kind, UsageWindowKind::Weekly);
    assert_eq!(snap.windows[1].label, "Weekly");
    assert_eq!(snap.windows[1].used_percent, 12.0);
    assert_eq!(snap.windows[1].window_duration_mins, Some(10080));
}

#[test]
fn snapshot_from_read_handles_weekly_only_and_limit_id_selection() {
    let instance = ProviderInstanceId::new("codex");

    // Weekly-only (primary null).
    let weekly_only: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "acct-weekly",
        "rateLimits": {
            "limitId": "codex",
            "planType": "plus",
            "primary": null,
            "secondary": {"usedPercent": 25, "resetsAt": 1796558400}
        }
    }))
    .unwrap();
    assert!(read_has_main_limit(&weekly_only));
    let snap = snapshot_from_read(&instance, weekly_only, 1_000);
    assert_eq!(snap.account_id.as_deref(), Some("acct-weekly"));
    assert_eq!(snap.status, None);
    assert_eq!(snap.windows.len(), 1);
    assert_eq!(snap.windows[0].kind, UsageWindowKind::Weekly);
    assert_eq!(snap.windows[0].used_percent, 25.0);

    // rateLimitsByLimitId["codex"] is preferred over a non-codex rateLimits entry.
    let by_id_preferred: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "acct-2",
        "rateLimits": {
            "limitId": "gpt-5",
            "primary": {"usedPercent": 99}
        },
        "rateLimitsByLimitId": {
            "codex": {"limitId": "codex", "primary": {"usedPercent": 18}},
            "gpt-5": {"limitId": "gpt-5", "primary": {"usedPercent": 99}}
        }
    }))
    .unwrap();
    assert!(read_has_main_limit(&by_id_preferred));
    let snap = snapshot_from_read(&instance, by_id_preferred, 2_000);
    assert_eq!(snap.windows.len(), 1);
    assert_eq!(snap.windows[0].used_percent, 18.0);

    // Non-codex-only limitId produces empty windows and read_has_main_limit == false.
    let non_codex_only: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "acct-3",
        "rateLimits": {
            "limitId": "codex_other",
            "primary": {"usedPercent": 77}
        },
        "rateLimitsByLimitId": {
            "codex_other": {"limitId": "codex_other", "primary": {"usedPercent": 77}}
        }
    }))
    .unwrap();
    assert!(!read_has_main_limit(&non_codex_only));
    let snap = snapshot_from_read(&instance, non_codex_only, 3_000);
    assert!(snap.windows.is_empty());
    assert_eq!(snap.status, None);

    // A "codex" map entry whose internal limitId contradicts "codex" is rejected.
    let contradictory: RateLimitsRead = serde_json::from_value(json!({
        "rateLimits": {
            "limitId": "codex",
            "primary": {"usedPercent": 10}
        },
        "rateLimitsByLimitId": {
            "codex": {"limitId": "other", "primary": {"usedPercent": 88}}
        }
    }))
    .unwrap();
    assert!(!read_has_main_limit(&contradictory));
    let snap = snapshot_from_read(&instance, contradictory, 4_000);
    assert!(snap.windows.is_empty());

    // Omitted or null `rateLimits` still resolves from `rateLimitsByLimitId["codex"]`.
    let null_top_level: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "acct-4",
        "rateLimits": null,
        "rateLimitsByLimitId": {
            "codex": {"limitId": "codex", "primary": {"usedPercent": 42}}
        }
    }))
    .unwrap();
    assert!(read_has_main_limit(&null_top_level));
    let snap = snapshot_from_read(&instance, null_top_level, 5_000);
    assert_eq!(snap.windows.len(), 1);
    assert_eq!(snap.windows[0].used_percent, 42.0);
}

#[test]
fn routed_usage_clear_and_update_never_leaks_local_account_id() {
    let instance = ProviderInstanceId::new("codex");
    let mut account = AccountUsage::default();
    let generation = account.generation();
    let native_read: RateLimitsRead = serde_json::from_value(json!({
        "accountId": "local-chatgpt-acct",
        "rateLimits": {"limitId": "codex", "primary": {"usedPercent": 100}}
    }))
    .unwrap();
    account.on_read(generation, native_read);
    // Resolving as routed clears pre-route ChatGPT limits & account_id.
    account.clear();
    assert_eq!(account.changed(&instance, 1_000), None);
    // Subsequent live routed update from endpoint response headers populates windows with account_id = None.
    let routed_update: RateLimitSnapshot = serde_json::from_value(json!({
        "limitId": "codex",
        "primary": {"usedPercent": 24, "windowDurationMins": 300, "resetsAt": 1_900_003_617},
        "secondary": {"usedPercent": 61, "windowDurationMins": 10080, "resetsAt": 1_900_500_045}
    }))
    .unwrap();
    account.on_update_routed(routed_update);
    let snap = account.changed(&instance, 2_000).expect("routed snapshot");
    assert_eq!(snap.account_id, None);
    assert_eq!(snap.windows.len(), 2);
    assert_eq!(snap.windows[0].used_percent, 24.0);
    assert_eq!(snap.windows[1].used_percent, 61.0);
}
