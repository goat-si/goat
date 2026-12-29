//! Codex rate limits as the host's usage snapshot (`goat2_usage::codex::usage`; v1 codexUsageLimits.ts).

use goat2_contracts::{ProviderInstanceId, UsageWindowKind};
use goat2_usage::codex::usage::{
    AccountUsage, REVERIFY_MS, RateLimitSnapshot, RateLimitsRead, merge, parse_token_usage,
    read_has_main_limit, snapshot_from_read, windows,
};
use serde_json::{Value, json};

fn snap(v: Value) -> RateLimitSnapshot {
    serde_json::from_value(v).unwrap()
}

fn read(v: Value) -> RateLimitsRead {
    serde_json::from_value(v).unwrap()
}

fn ids(s: &RateLimitSnapshot) -> Vec<(String, UsageWindowKind, f64)> {
    windows(s)
        .into_iter()
        .map(|w| (w.id, w.kind, w.used_percent))
        .collect()
}

#[test]
fn plan_windows_clamping_and_odd_schema_valid_frames() {
    let s = snap(
        json!({"limitId": "codex", "planType": "plus", "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300}, "secondary": {"usedPercent": 7, "resetsAt": null}}),
    );
    let w = windows(&s);
    assert_eq!(w.len(), 2);
    assert_eq!(
        (
            w[0].id.as_str(),
            w[0].label.as_str(),
            w[0].used_percent,
            w[0].window_duration_mins,
            w[0].resets_at.as_deref()
        ),
        (
            "primary",
            "Session",
            42.0,
            Some(300),
            Some("2026-11-29T12:00:00.000Z")
        )
    );
    assert_eq!(
        (
            w[1].id.as_str(),
            w[1].label.as_str(),
            w[1].window_duration_mins,
            w[1].resets_at.as_deref()
        ),
        ("secondary", "Weekly", Some(7 * 24 * 60), None)
    );

    assert_eq!(
        ids(&snap(
            json!({"planType": "free", "primary": {"usedPercent": 150}})
        )),
        [("primary".into(), UsageWindowKind::Monthly, 100.0)]
    );
    assert_eq!(
        ids(&snap(
            json!({"planType": "go", "primary": {"usedPercent": -5}})
        )),
        [("primary".into(), UsageWindowKind::Monthly, 0.0)]
    );

    let odd = snap(
        json!({"limitId": "", "planType": "plus_2027", "limitName": "x", "credits": null, "primary": {"usedPercent": 12.5, "windowDurationMins": 0, "extra": true}, "secondary": {"usedPercent": 3, "windowDurationMins": -60}}),
    );
    let ow = windows(&odd);
    assert_eq!(
        (
            ow.len(),
            ow[0].used_percent,
            ow[0].window_duration_mins,
            &ow[1].kind,
            ow[1].window_duration_mins
        ),
        (2, 12.5, Some(0), &UsageWindowKind::Session, None)
    );
    let huge =
        snap(json!({"primary": {"usedPercent": 1, "windowDurationMins": 9007199254740992_i64}}));
    assert_eq!(
        (
            windows(&huge)[0].window_duration_mins,
            &windows(&huge)[0].kind
        ),
        (None, &UsageWindowKind::Monthly)
    );
    let merged = merge(
        Some(snap(json!({"primary": {"usedPercent": 1}}))),
        snap(json!({"limitId": "", "primary": {"usedPercent": 2}})),
    );
    assert_eq!(ids(&merged.unwrap())[0].2, 2.0);
}

#[test]
fn sparse_merges_change_detection_clearing_and_reverify() {
    let first = snap(
        json!({"limitId": "codex", "planType": "pro", "primary": {"usedPercent": 10}, "secondary": {"usedPercent": 20}}),
    );
    let merged = merge(Some(first), snap(json!({"primary": {"usedPercent": 11}}))).unwrap();
    assert_eq!((ids(&merged).len(), ids(&merged)[0].2), (2, 11.0));
    let merged = merge(Some(merged), snap(json!({"secondary": null}))).unwrap();
    assert_eq!(ids(&merged).len(), 1);
    assert_eq!(
        merge(
            Some(merged.clone()),
            snap(json!({"limitId": "gpt-6-luna", "primary": {"usedPercent": 99}}))
        ),
        Some(merged)
    );
    assert!(
        windows(&snap(
            json!({"limitId": "other", "primary": {"usedPercent": 5}})
        ))
        .is_empty()
    );

    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    assert!(usage.changed(&instance, 0).is_none());
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    let s1 = usage.changed(&instance, 1_000).unwrap();
    assert_eq!(
        (
            &s1.provider_instance_id,
            s1.checked_at.as_str(),
            s1.windows.len()
        ),
        (&instance, "1970-01-01T00:00:01.000Z", 1)
    );
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(usage.changed(&instance, 2_000).is_none());
    usage.on_update(snap(json!({"primary": null})));
    assert!(usage.changed(&instance, 3_000).unwrap().windows.is_empty());
    assert!(usage.changed(&instance, 4_000).is_none());
    usage.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert_eq!(usage.changed(&instance, 5_000).unwrap().windows.len(), 1);

    // Reverify interval & monotonic clock check.
    let t0 = 1_795_900_000_000_i64;
    let mut u2 = AccountUsage::default();
    u2.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    let f = u2.changed(&instance, t0).unwrap();
    u2.on_update(snap(json!({"primary": {"usedPercent": 10}})));
    assert!(u2.changed(&instance, t0 + REVERIFY_MS - 1).is_none());
    let again = u2
        .changed(&instance, t0 + REVERIFY_MS)
        .expect("verified again");
    assert_eq!(again.windows, f.windows);
    assert!(again.checked_at > f.checked_at);
    assert!(u2.changed(&instance, t0 + REVERIFY_MS + 1).is_none());
    u2.on_update(snap(json!({"primary": {"usedPercent": 11}})));
    assert!(u2.changed(&instance, t0 + REVERIFY_MS + 2).is_some());
    assert!(u2.changed(&instance, t0).is_none());
}

#[test]
fn spend_control_credit_limits_and_unlimited_transitions() {
    let s = snap(
        json!({"primary": {"usedPercent": 50}, "individualLimit": {"limit": "100", "used": "100", "remainingPercent": 0, "resetsAt": 1795953600}}),
    );
    let w = windows(&s);
    let credit = w.iter().find(|w| w.id == "individual").unwrap();
    assert_eq!(
        (
            &credit.kind,
            credit.label.as_str(),
            credit.used_percent,
            credit.exhausted
        ),
        (
            &UsageWindowKind::Monthly,
            "Monthly credit limit",
            100.0,
            Some(false)
        )
    );
    assert_eq!(windows(&snap(json!({"individualLimit": {"limit": "1", "used": "1", "remainingPercent": 0, "resetsAt": 1}})))[0].exhausted, None);

    let unlimited = snap(
        json!({"primary": {"usedPercent": 25, "resetsAt": 1_795_953_600}, "individualLimit": {"limit": "unlimited", "used": "12.50", "remainingPercent": 100, "resetsAt": 1_795_953_600, "unit": "usd"}}),
    );
    assert_eq!(
        (
            windows(&unlimited).len(),
            windows(&unlimited)[0].id.as_str()
        ),
        (1, "primary")
    );
    assert!(windows(&snap(json!({"individualLimit": {"limit": " Unlimited ", "used": "0", "remainingPercent": 100, "resetsAt": 1_795_953_600, "unit": "credit"}}))).is_empty());

    let finite = windows(&snap(
        json!({"individualLimit": {"limit": "50.00", "used": "30.00", "remainingPercent": 40, "resetsAt": 1_795_953_600, "unit": "usd"}}),
    ));
    assert_eq!(
        (finite.len(), finite[0].id.as_str(), finite[0].used_percent),
        (1, "individual", 60.0)
    );

    let instance = ProviderInstanceId::new("codex");
    let mut usage = AccountUsage::default();
    usage.on_update(snap(json!({"individualLimit": {"limit": "100", "used": "100", "remainingPercent": 0, "resetsAt": 1_900_003_600, "unit": "credit"}})));
    assert_eq!(
        usage
            .changed(&instance, 1_900_000_000_000)
            .unwrap()
            .windows
            .len(),
        1
    );
    assert_eq!(
        usage.usage_limit_reset_at(1_900_000_000_000),
        Some(goat2_engine_codex::items::rfc3339_ms(1_900_003_600_000))
    );
    usage.on_update(snap(json!({"individualLimit": {"limit": "unlimited", "used": "100", "remainingPercent": 100, "resetsAt": 1_900_003_600, "unit": "usd"}})));
    assert!(
        usage
            .changed(&instance, 1_900_000_001_000)
            .unwrap()
            .windows
            .is_empty()
    );
    assert_eq!(usage.usage_limit_reset_at(1_900_000_001_000), None);
}

#[test]
fn read_ordering_snapshot_from_read_limit_id_selection_and_routed_clear() {
    let instance = ProviderInstanceId::new("codex-2");
    let mut usage = AccountUsage::default();
    let r = read(
        json!({"accountId": "acct-1", "rateLimits": {"primary": {"usedPercent": 1}}, "rateLimitsByLimitId": {"codex": {"primary": {"usedPercent": 30}}, "other": {"primary": {"usedPercent": 90}}}}),
    );
    let sent = usage.generation();
    usage.on_update(snap(json!({"primary": {"usedPercent": 55}})));
    usage.on_read(sent, r.clone());
    let s = usage.changed(&instance, 0).unwrap();
    assert_eq!(
        (s.windows[0].used_percent, s.account_id.as_deref()),
        (55.0, Some("acct-1"))
    );

    let mut fresh = AccountUsage::default();
    let sent = fresh.generation();
    fresh.on_read(sent, r);
    assert_eq!(
        fresh.changed(&instance, 0).unwrap().windows[0].used_percent,
        30.0
    );

    // snapshot_from_read cases.
    let codex = ProviderInstanceId::new("codex");
    let both = read(
        json!({"accountId": "acct-pro-1", "rateLimits": {"limitId": "codex", "planType": "pro", "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300}, "secondary": {"usedPercent": 12, "resetsAt": 1796558400, "windowDurationMins": 10080}}}),
    );
    assert!(read_has_main_limit(&both));
    let sb = snapshot_from_read(&codex, both, 1_795_953_600_000);
    assert_eq!(
        (
            sb.account_id.as_deref(),
            sb.checked_at.as_str(),
            sb.windows.len(),
            sb.windows[0].used_percent,
            sb.windows[1].used_percent
        ),
        (
            Some("acct-pro-1"),
            "2026-11-29T12:00:00.000Z",
            2,
            42.0,
            12.0
        )
    );

    for (raw, has_main, expected_pcts) in [
        (
            json!({"accountId": "acct-w", "rateLimits": {"limitId": "codex", "planType": "plus", "primary": null, "secondary": {"usedPercent": 25, "resetsAt": 1796558400}}}),
            true,
            vec![25.0],
        ),
        (
            json!({"accountId": "acct-2", "rateLimits": {"limitId": "gpt-5", "primary": {"usedPercent": 99}}, "rateLimitsByLimitId": {"codex": {"limitId": "codex", "primary": {"usedPercent": 18}}, "gpt-5": {"limitId": "gpt-5", "primary": {"usedPercent": 99}}}}),
            true,
            vec![18.0],
        ),
        (
            json!({"accountId": "acct-3", "rateLimits": {"limitId": "codex_other", "primary": {"usedPercent": 77}}, "rateLimitsByLimitId": {"codex_other": {"limitId": "codex_other", "primary": {"usedPercent": 77}}}}),
            false,
            vec![],
        ),
        (
            json!({"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 10}}, "rateLimitsByLimitId": {"codex": {"limitId": "other", "primary": {"usedPercent": 88}}}}),
            false,
            vec![],
        ),
        (
            json!({"accountId": "acct-4", "rateLimits": null, "rateLimitsByLimitId": {"codex": {"limitId": "codex", "primary": {"usedPercent": 42}}}}),
            true,
            vec![42.0],
        ),
    ] {
        let rr = read(raw);
        assert_eq!(read_has_main_limit(&rr), has_main);
        let got: Vec<f64> = snapshot_from_read(&codex, rr, 1_000)
            .windows
            .into_iter()
            .map(|w| w.used_percent)
            .collect();
        assert_eq!(got, expected_pcts);
    }

    // Routed clear never leaks local account_id.
    let mut account = AccountUsage::default();
    let generation = account.generation();
    account.on_read(generation, read(json!({"accountId": "local-chatgpt-acct", "rateLimits": {"limitId": "codex", "primary": {"usedPercent": 100}}})));
    account.clear();
    assert_eq!(account.changed(&codex, 1_000), None);
    account.on_update_routed(snap(json!({"limitId": "codex", "primary": {"usedPercent": 24, "windowDurationMins": 300, "resetsAt": 1_900_003_617}, "secondary": {"usedPercent": 61, "windowDurationMins": 10080, "resetsAt": 1_900_500_045}})));
    let routed = account.changed(&codex, 2_000).expect("routed snapshot");
    assert_eq!(
        (
            routed.account_id,
            routed.windows.len(),
            routed.windows[0].used_percent,
            routed.windows[1].used_percent
        ),
        (None, 2, 24.0, 61.0)
    );
}

#[test]
fn token_usage_updated_payload_maps_to_thread_token_usage_snapshot() {
    let payload = json!({
        "total": {"totalTokens": 47211, "inputTokens": 47195, "cachedInputTokens": 32256, "cacheWriteInputTokens": 0, "outputTokens": 16, "reasoningOutputTokens": 4},
        "last": {"totalTokens": 25785, "inputTokens": 25777, "cachedInputTokens": 21248, "cacheWriteInputTokens": 0, "outputTokens": 8, "reasoningOutputTokens": 2},
        "modelContextWindow": 258400
    });
    let s = parse_token_usage(&payload).expect("parsed token usage");
    assert_eq!(
        (
            s.used_tokens,
            s.total_processed_tokens,
            s.max_tokens,
            s.input_tokens,
            s.cached_input_tokens,
            s.output_tokens,
            s.reasoning_output_tokens
        ),
        (
            25785,
            Some(47211),
            Some(258400),
            Some(47195),
            Some(32256),
            Some(16),
            Some(4)
        )
    );
    assert_eq!(
        (
            s.last_used_tokens,
            s.last_input_tokens,
            s.last_cached_input_tokens,
            s.last_output_tokens,
            s.last_reasoning_output_tokens
        ),
        (Some(25785), Some(25777), Some(21248), Some(8), Some(2))
    );
    assert!(parse_token_usage(&Value::Null).is_none() && parse_token_usage(&json!({})).is_none());
    let no_win = parse_token_usage(&json!({"last": {"totalTokens": 100, "inputTokens": 80, "outputTokens": 20}, "modelContextWindow": 0})).unwrap();
    assert_eq!((no_win.used_tokens, no_win.max_tokens), (100, None));
}
