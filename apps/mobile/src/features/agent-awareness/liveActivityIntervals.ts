/** Standard progress coalesce floor (>= 2s) to protect ActivityKit update budget and battery. */
export const LIVE_ACTIVITY_PROGRESS_COALESCE_MS = 2_000;
/** Wider progress coalesce interval when iOS Low Power Mode is active (urgent flushes stay 0ms). */
export const LIVE_ACTIVITY_LOW_POWER_COALESCE_MS = 5_000;
