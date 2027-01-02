//! Awake-time worker silence measurement and bounded planned-sleep tracking.
//!
//! Measures worker silence strictly in awake system time:
//! - Any detected system-sleep wakeup jump (`wall_delta - awake_delta > 60s`) resets the silence
//!   timer while keeping the true `last_activity_wall_ms` timestamp untouched.
//! - Planned-sleep items (e.g. explicit sleep/wait steps) suppress stall detection up to a hard
//!   12-hour cap (`MAX_PLANNED_SLEEP_MS`) and are cleared immediately on the next step or turn end.

use std::collections::BTreeMap;

/// Sleep wakeup jump threshold (`> 60 s`) that resets the awake silence timer.
pub const SLEEP_WAKEUP_JUMP_THRESHOLD_MS: u64 = 60_000;

/// Maximum duration tracked for a single planned-sleep item (12 hours).
pub const MAX_PLANNED_SLEEP_MS: u64 = 12 * 60 * 60 * 1_000;

/// Tracks worker silence strictly in awake time while preserving the true last-activity wall
/// timestamp across sleep/wake transitions and NTP clock rollbacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwakeSilenceClock {
    true_last_activity_wall_ms: i64,
    silence_anchor_awake_ms: u64,
    last_sample_wall_ms: i64,
    last_sample_awake_ms: u64,
    wakeup_resets: u64,
}

impl AwakeSilenceClock {
    /// Starts tracking from an initial `(wall_ms, awake_ms)` observation.
    pub fn new(wall_ms: i64, awake_ms: u64) -> Self {
        Self {
            true_last_activity_wall_ms: wall_ms,
            silence_anchor_awake_ms: awake_ms,
            last_sample_wall_ms: wall_ms,
            last_sample_awake_ms: awake_ms,
            wakeup_resets: 0,
        }
    }

    /// Records genuine worker activity, updating both the true last-activity wall timestamp and
    /// the awake silence anchor.
    pub fn record_activity(&mut self, wall_ms: i64, awake_ms: u64) {
        self.true_last_activity_wall_ms = wall_ms;
        self.silence_anchor_awake_ms = awake_ms;
        self.last_sample_wall_ms = wall_ms;
        self.last_sample_awake_ms = awake_ms;
    }

    /// Observes a clock sample `(wall_ms, awake_ms)`.
    ///
    /// If wall time jumped ahead of awake time by strictly more than
    /// [SLEEP_WAKEUP_JUMP_THRESHOLD_MS] (`60 s`), resets the silence timer to `awake_ms` while
    /// preserving `true_last_activity_wall_ms`, and returns `true`. Backward wall-clock jumps
    /// (NTP rollback) are safely ignored (`sleep_gap = 0`) and never shorten silence tracking.
    pub fn observe_sample(&mut self, wall_ms: i64, awake_ms: u64) -> bool {
        let wall_delta_i64 = wall_ms.saturating_sub(self.last_sample_wall_ms);
        let wall_delta = u64::try_from(wall_delta_i64).unwrap_or(0);
        let awake_delta = awake_ms.saturating_sub(self.last_sample_awake_ms);
        let sleep_gap = wall_delta.saturating_sub(awake_delta);

        self.last_sample_wall_ms = wall_ms;
        self.last_sample_awake_ms = awake_ms;

        if sleep_gap > SLEEP_WAKEUP_JUMP_THRESHOLD_MS {
            self.silence_anchor_awake_ms = awake_ms;
            self.wakeup_resets = self.wakeup_resets.saturating_add(1);
            return true;
        }
        false
    }

    /// Explicitly applies an OS sleep-wakeup notification (e.g. from `SleepEventBus::DidWake`)
    /// when `sleep_duration_ms > 60_000`, resetting the silence anchor while preserving
    /// `true_last_activity_wall_ms`.
    pub fn on_sleep_wakeup(&mut self, wall_ms: i64, awake_ms: u64, sleep_duration_ms: u64) -> bool {
        self.last_sample_wall_ms = wall_ms;
        self.last_sample_awake_ms = awake_ms;
        if sleep_duration_ms > SLEEP_WAKEUP_JUMP_THRESHOLD_MS {
            self.silence_anchor_awake_ms = awake_ms;
            self.wakeup_resets = self.wakeup_resets.saturating_add(1);
            return true;
        }
        false
    }

    /// Worker silence measured strictly in awake milliseconds since the last activity or wakeup
    /// reset.
    pub fn awake_silence_ms(&self, now_awake_ms: u64) -> u64 {
        now_awake_ms.saturating_sub(self.silence_anchor_awake_ms)
    }

    /// True wall-clock timestamp of the worker's last real activity (never overwritten by wakeup
    /// resets).
    pub const fn last_activity_wall_ms(&self) -> i64 {
        self.true_last_activity_wall_ms
    }

    /// Awake timestamp anchor currently used for silence calculation.
    pub const fn silence_anchor_awake_ms(&self) -> u64 {
        self.silence_anchor_awake_ms
    }

    /// Count of sleep-wakeup silence resets applied so far.
    pub const fn wakeup_resets(&self) -> u64 {
        self.wakeup_resets
    }
}

/// One active planned-sleep entry bounded to at most [MAX_PLANNED_SLEEP_MS].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSleepItem {
    pub item_id: String,
    pub started_awake_ms: u64,
    pub requested_ms: u64,
    pub capped_ms: u64,
    pub expires_awake_ms: u64,
}

/// Tracks planned-sleep items for an active worker turn, capped at 12 hours and cleared on the
/// next step or turn end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlannedSleepTracker {
    items: BTreeMap<String, PlannedSleepItem>,
}

impl PlannedSleepTracker {
    /// Registers or refreshes a planned-sleep item, clamping duration to `<= 12h`.
    pub fn register(
        &mut self,
        item_id: impl Into<String>,
        now_awake_ms: u64,
        requested_ms: u64,
    ) -> PlannedSleepItem {
        let item_id = item_id.into();
        let capped_ms = requested_ms.min(MAX_PLANNED_SLEEP_MS);
        let entry = PlannedSleepItem {
            item_id: item_id.clone(),
            started_awake_ms: now_awake_ms,
            requested_ms,
            capped_ms,
            expires_awake_ms: now_awake_ms.saturating_add(capped_ms),
        };
        self.items.insert(item_id, entry.clone());
        entry
    }

    /// Removes one planned-sleep item when its wait completes.
    pub fn clear_item(&mut self, item_id: &str) -> bool {
        self.items.remove(item_id).is_some()
    }

    /// Clears all planned-sleep items when the worker advances to its next step.
    pub fn on_next_step(&mut self) {
        self.items.clear();
    }

    /// Clears all planned-sleep items when the worker's turn ends.
    pub fn on_turn_end(&mut self) {
        self.items.clear();
    }

    /// Prunes expired planned-sleep items at `now_awake_ms` and returns whether any remain active.
    pub fn is_sleeping(&mut self, now_awake_ms: u64) -> bool {
        self.items
            .retain(|_, item| item.expires_awake_ms > now_awake_ms);
        !self.items.is_empty()
    }

    /// Earliest awake expiry among currently tracked planned-sleep items, if any.
    pub fn next_expiry_awake_ms(&self) -> Option<u64> {
        self.items.values().map(|i| i.expires_awake_ms).min()
    }

    pub fn active_count(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakeup_jump_over_60s_resets_silence_timer_while_keeping_true_last_activity() {
        let mut clock = AwakeSilenceClock::new(1_000_000, 10_000);
        // Normal 40s awake work with no activity.
        assert!(!clock.observe_sample(1_040_000, 50_000));
        assert_eq!(clock.awake_silence_ms(50_000), 40_000);
        assert_eq!(clock.last_activity_wall_ms(), 1_000_000);

        // Exactly 60s gap does NOT reset (strictly > 60s).
        assert!(!clock.observe_sample(1_100_000, 50_000));
        assert_eq!(clock.awake_silence_ms(50_000), 40_000);

        // 5-minute system sleep jump: wall advances 300s, awake advances 1s -> gap 299s > 60s.
        assert!(clock.observe_sample(1_400_000, 51_000));
        assert_eq!(clock.awake_silence_ms(51_000), 0);
        assert_eq!(clock.awake_silence_ms(71_000), 20_000);
        assert_eq!(
            clock.last_activity_wall_ms(),
            1_000_000,
            "true last-activity wall timestamp must stay unchanged across wakeup reset"
        );
        assert_eq!(clock.wakeup_resets(), 1);

        // NTP backward wall jump never panics or resets silence.
        assert!(!clock.observe_sample(1_300_000, 81_000));
        assert_eq!(clock.awake_silence_ms(81_000), 30_000);
    }

    #[test]
    fn planned_sleep_caps_at_12h_and_clears_on_next_step_or_turn_end() {
        let mut sleeps = PlannedSleepTracker::default();
        // 24h request is clamped to 12h.
        let item = sleeps.register("sleep_1", 1_000, 24 * 60 * 60 * 1_000);
        assert_eq!(item.capped_ms, MAX_PLANNED_SLEEP_MS);
        assert_eq!(item.expires_awake_ms, 1_000 + MAX_PLANNED_SLEEP_MS);
        assert!(sleeps.is_sleeping(1_000 + MAX_PLANNED_SLEEP_MS - 1));
        assert!(!sleeps.is_sleeping(1_000 + MAX_PLANNED_SLEEP_MS));

        // Cleared immediately on next step.
        sleeps.register("sleep_2", 5_000, 60_000);
        assert!(sleeps.is_sleeping(10_000));
        sleeps.on_next_step();
        assert!(!sleeps.is_sleeping(10_000));

        // Cleared immediately on turn end.
        sleeps.register("sleep_3", 20_000, 60_000);
        assert!(sleeps.is_sleeping(25_000));
        sleeps.on_turn_end();
        assert!(!sleeps.is_sleeping(25_000));
    }
}
