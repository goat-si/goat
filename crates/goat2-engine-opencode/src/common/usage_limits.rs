//! apps/engine-helper/src/usageLimitsCommon.ts.
/// apps/engine-helper/src/usageLimitsCommon.ts:4: maximum response size.
pub(crate) const MAX_USAGE_BODY_BYTES: usize = 1024 * 1024;
/// apps/engine-helper/src/usageLimitsCommon.ts:6: clamp non-finite and out-of-range percentages.
pub(crate) fn clamp_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// apps/engine-helper/src/usageLimitsCommon.ts:14: failed reads report an unavailable snapshot.
pub(crate) fn unavailable_usage_snapshot(
    provider_instance_id: goat2_contracts::ProviderInstanceId,
    checked_at: String,
) -> goat2_contracts::ProviderUsageSnapshot {
    goat2_contracts::ProviderUsageSnapshot {
        provider_instance_id,
        account_id: None,
        checked_at,
        windows: Vec::new(),
        status: Some(goat2_contracts::ProviderUsageStatus::Unavailable),
        status_detail: None,
        credits: None,
        reset_credits: None,
    }
}
/// apps/engine-helper/src/usageLimitsCommon.ts:10: JSON objects exclude null and arrays.
pub(crate) fn is_record(value: &serde_json::Value) -> bool {
    value.is_object()
}

/// apps/engine-helper/src/usageLimitsCommon.ts:30: decode a response already bounded by runtime HTTP.
/// Callers must also set Request::max_bytes before receiving, so oversized bodies never accumulate.
pub(crate) fn read_bounded_json(
    body: &[u8],
    max_bytes: usize,
) -> Result<serde_json::Value, &'static str> {
    if body.len() > max_bytes {
        return Err("Usage response exceeded size limit.");
    }
    serde_json::from_slice(body).map_err(|_| "Invalid usage response.")
}
