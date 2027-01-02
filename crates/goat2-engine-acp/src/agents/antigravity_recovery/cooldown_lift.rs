//! Early cooldown lift for saved Antigravity quota cooldowns when a live usage reading taken
//! strictly more than 60 seconds after the refusal confirms available headroom for that bucket.

use goat2_contracts::{ProviderUsageSnapshot, ProviderUsageWindow};

/// Minimum elapsed time after a quota refusal before a live Antigravity usage reading may lift
/// the saved cooldown early. Readings at or within 60 s can reflect cached pre-refusal quota.
pub const ANTIGRAVITY_COOLDOWN_LIFT_MIN_ELAPSED_MS: i64 = 60_000;

/// Whether a window belongs to Antigravity's Gemini quota family rather than third-party models.
pub fn is_gemini_window(window: &ProviderUsageWindow) -> bool {
    let id_lower = window.id.trim().to_ascii_lowercase();
    let label_lower = window.label.trim().to_ascii_lowercase();
    id_lower.starts_with("gemini") || label_lower.starts_with("gemini")
}

/// Whether `window` currently confirms available quota headroom.
///
/// Requires the live reading itself to report non-exhausted headroom (`used_percent < 100%`,
/// finite, and not explicitly marked `exhausted: true`) rather than trusting a past `resets_at`
/// timestamp on a reading that still says 100% used.
pub fn window_confirms_headroom(window: &ProviderUsageWindow, _now_ms: i64) -> bool {
    if window.exhausted == Some(true) {
        return false;
    }
    window.used_percent.is_finite() && window.used_percent < 100.0
}

/// Whether `window` applies to the Antigravity cooldown `bucket`.
fn window_matches_bucket(bucket: &str, window: &ProviderUsageWindow) -> bool {
    match bucket {
        "account" => true,
        "gemini" => is_gemini_window(window),
        "3p" => !is_gemini_window(window),
        other => window.id == other,
    }
}

/// Returns `true` when a live Antigravity usage snapshot read at `read_at_ms` confirms available
/// headroom for `bucket` strictly more than [`ANTIGRAVITY_COOLDOWN_LIFT_MIN_ELAPSED_MS`] after
/// the refusal recorded at `recorded_at_ms`, allowing the saved quota cooldown to be lifted early.
pub fn should_lift_antigravity_cooldown(
    bucket: &str,
    recorded_at_ms: i64,
    read_at_ms: i64,
    usage: &ProviderUsageSnapshot,
    now_ms: i64,
) -> bool {
    if usage.status.is_some() || usage.windows.is_empty() {
        return false;
    }
    let min_read_at = recorded_at_ms.saturating_add(ANTIGRAVITY_COOLDOWN_LIFT_MIN_ELAPSED_MS);
    if read_at_ms <= min_read_at {
        return false;
    }
    let mut matched_any = false;
    for window in &usage.windows {
        if !window_matches_bucket(bucket, window) {
            continue;
        }
        matched_any = true;
        if !window_confirms_headroom(window, now_ms) {
            return false;
        }
    }
    matched_any
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const REC: i64 = 1_760_000_000_000;

    fn snap(status: Option<&str>, windows: serde_json::Value) -> ProviderUsageSnapshot {
        let mut raw = json!({
            "providerInstanceId": "antigravity",
            "checkedAt": goat2_engine_api::rfc3339_ms(REC + 61_000),
            "windows": windows,
        });
        if let Some(s) = status {
            raw["status"] = json!(s);
        }
        serde_json::from_value(raw).unwrap()
    }

    #[test]
    fn enforces_delay_live_status_and_bucket_headroom() {
        let lift =
            |b, t, s: &ProviderUsageSnapshot| should_lift_antigravity_cooldown(b, REC, t, s, t);
        let later = REC + 90_000;
        let w =
            |id: &str, used: f64| json!({"id":id,"label":id,"kind":"weekly","usedPercent":used});

        let gem = snap(None, json!([w("gemini-w", 35.0)]));
        assert!(!lift("gemini", REC + 60_000, &gem));
        assert!(lift("gemini", REC + 60_001, &gem));

        let mixed = snap(None, json!([w("gemini-w", 20.0), w("claude-w", 100.0)]));
        assert!(lift("gemini", later, &mixed));
        assert!(!lift("3p", later, &mixed));
        assert!(!lift("account", later, &mixed));

        assert!(!lift(
            "gemini",
            later,
            &snap(Some("stale"), json!([w("gemini-w", 10.0)]))
        ));
        assert!(!lift(
            "gemini",
            later,
            &snap(
                None,
                json!([{"id":"gemini-w","label":"g","kind":"weekly","usedPercent":10.0,"exhausted":true}])
            )
        ));
        let mut nan_snap = gem.clone();
        nan_snap.windows[0].used_percent = f64::NAN;
        assert!(!lift("gemini", later, &nan_snap));
        assert!(!lift("account", later, &snap(None, json!([]))));
        let reset_at = goat2_engine_api::rfc3339_ms(later - 1_000);
        assert!(!lift(
            "gemini",
            later,
            &snap(
                None,
                json!([{"id":"gemini-5h","label":"g","kind":"fiveHour","usedPercent":100.0,"resetsAt":reset_at}])
            )
        ));
    }
}
