//! Pacing of the unlinked reachability probe (tasks.rs) and relay-uplink retire cooldowns
//! (relay_uplink.rs). A machine that is online in Pen but runs no GOAT answers no probe, so each
//! failure in a row doubles its wait up to four probe intervals (15, 30 and 60 s) with bounded
//! jitter so dead peers do not hammer in lockstep. Coming online, a stream it opens to us and a
//! new observer (rate-limited across bursts) start it over.
use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

/// Base and maximum per-node cooldown between consecutive relay-uplink retires on a flapping relay.
const RELAY_RETIRE_BASE: Duration = Duration::from_secs(10);
const RELAY_RETIRE_MAX: Duration = Duration::from_secs(60);
const RELAY_RETIRE_RESET: Duration = Duration::from_secs(120);

struct Wait {
    member_gen: u64,
    failures: u32,
    until: Instant,
}

struct RelayRetireCooldown {
    strikes: u32,
    last_at: Instant,
    until: Instant,
}

#[derive(Default)]
pub(super) struct ProbeWaits {
    waits: HashMap<String, Wait>,
    relay_retires: HashMap<String, RelayRetireCooldown>,
}

impl ProbeWaits {
    pub(super) fn due(&self, node: &str, member_gen: u64, now: Instant) -> bool {
        self.waits
            .get(node)
            .is_none_or(|wait| wait.member_gen != member_gen || now >= wait.until)
    }

    pub(super) fn failed(&mut self, node: &str, member_gen: u64, interval: Duration, now: Instant) {
        let held = self.waits.get(node).filter(|w| w.member_gen == member_gen);
        let failures = held.map_or(0, |w| w.failures).saturating_add(1);
        let base = interval.saturating_mul(1u32 << (failures - 1).min(2));
        // Bounded [85%, 100%] jitter spreads synchronized dead-peer waves without exceeding the
        // 4x interval recovery bound (60 s at 15 s interval).
        let jitter_factor = 0.85 + 0.15 * rand::random::<f64>().clamp(0.0, 1.0);
        let until = now + base.mul_f64(jitter_factor);
        self.waits.insert(
            node.to_owned(),
            Wait {
                member_gen,
                failures,
                until,
            },
        );
    }

    pub(super) fn clear(&mut self, node: &str) {
        self.waits.remove(node);
    }

    pub(super) fn clear_all(&mut self) {
        self.waits.clear();
    }

    /// Returns true and arms an exponential per-node cooldown when `node` may be retired due to a
    /// lost relay uplink; returns false while `node` is still cooling down from a recent retire.
    pub(super) fn allow_relay_retire(&mut self, node: &str, now: Instant) -> bool {
        self.relay_retires
            .retain(|_, c| now.saturating_duration_since(c.last_at) < RELAY_RETIRE_RESET);
        if let Some(cur) = self.relay_retires.get(node)
            && now < cur.until
        {
            return false;
        }
        let strikes = self
            .relay_retires
            .get(node)
            .filter(|c| now.saturating_duration_since(c.last_at) < RELAY_RETIRE_RESET)
            .map_or(0, |c| c.strikes)
            .saturating_add(1);
        let cooldown = RELAY_RETIRE_BASE
            .saturating_mul(1u32 << strikes.saturating_sub(1).min(4))
            .min(RELAY_RETIRE_MAX);
        self.relay_retires.insert(
            node.to_owned(),
            RelayRetireCooldown {
                strikes,
                last_at: now,
                until: now + cooldown,
            },
        );
        true
    }
}
