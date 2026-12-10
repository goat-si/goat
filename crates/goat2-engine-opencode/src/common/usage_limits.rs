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
