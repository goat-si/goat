// Parity-Pair: packages/goat2-client/src/backoff.ts
//! Deterministic splitmix64 PRNG and AWS Full Jitter reconnect backoff controller (`backoff.ts` parity).

use super::types::{
    PEN_OVER_CAP_BACKOFF_MS, RECONNECT_BASE_DELAY_MS, RECONNECT_HEALTHY_RESET_MS,
    RECONNECT_MAX_DELAY_MS,
};

const MAX_BACKOFF_EXPONENT: u32 = 30;

/// Deterministic splitmix64 PRNG for zero-sleep, reproducible jitter tests (zero external deps).
#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Returns a deterministic sample in `[0.0, 1.0)`.
    pub fn next_unit_f64(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        (bits as f64) / ((1u64 << 53) as f64)
    }
}

/// Per-host AWS Full Jitter reconnect backoff controller (`backoff.ts` parity).
#[derive(Debug, Clone)]
pub struct BackoffController {
    base_ms: u64,
    max_ms: u64,
    healthy_reset_ms: u64,
    attempt: u32,
    connected_at_ms: Option<u64>,
    over_cap_until_ms: Option<u64>,
}

impl Default for BackoffController {
    fn default() -> Self {
        Self {
            base_ms: RECONNECT_BASE_DELAY_MS,
            max_ms: RECONNECT_MAX_DELAY_MS,
            healthy_reset_ms: RECONNECT_HEALTHY_RESET_MS,
            attempt: 0,
            connected_at_ms: None,
            over_cap_until_ms: None,
        }
    }
}

impl BackoffController {
    pub fn new(base_ms: u64, max_ms: u64, healthy_reset_ms: u64) -> Self {
        Self {
            base_ms: base_ms.max(1),
            max_ms: max_ms.max(base_ms.max(1)),
            healthy_reset_ms,
            attempt: 0,
            connected_at_ms: None,
            over_cap_until_ms: None,
        }
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// Ceiling `min(max_ms, base_ms * 2^attempt)`.
    pub fn ceiling_ms(&self, attempt: u32) -> u64 {
        let shift = attempt.min(MAX_BACKOFF_EXPONENT);
        let multiplier = 1u64.checked_shl(shift).unwrap_or(u64::MAX);
        self.base_ms.saturating_mul(multiplier).min(self.max_ms)
    }

    /// Compute the next Full Jitter delay using an injectable unit sample in `[0.0, 1.0]`
    /// and advance the attempt counter.
    pub fn next_delay_ms(&mut self, now_ms: u64, unit_sample: f64) -> u64 {
        let clamped = if unit_sample.is_finite() {
            unit_sample.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let ceiling = self.ceiling_ms(self.attempt);
        let jitter_delay = ((ceiling as f64) * clamped).floor() as u64;
        self.attempt = self.attempt.saturating_add(1);

        if let Some(until) = self.over_cap_until_ms {
            if until <= now_ms {
                self.over_cap_until_ms = None;
                return jitter_delay;
            }
            return jitter_delay.max(until.saturating_sub(now_ms));
        }
        jitter_delay
    }

    pub fn on_connected(&mut self, now_ms: u64) {
        self.connected_at_ms = Some(now_ms);
    }

    pub fn on_disconnected(&mut self, now_ms: u64) {
        if let Some(connected_at) = self.connected_at_ms
            && now_ms.saturating_sub(connected_at) >= self.healthy_reset_ms
        {
            self.attempt = 0;
        }
        self.connected_at_ms = None;
    }

    pub fn record_over_cap(&mut self, now_ms: u64, retry_after_ms: Option<u64>) -> u64 {
        let floor = retry_after_ms
            .unwrap_or(PEN_OVER_CAP_BACKOFF_MS)
            .max(PEN_OVER_CAP_BACKOFF_MS);
        let until = now_ms.saturating_add(floor);
        let next = self.over_cap_until_ms.map_or(until, |prev| prev.max(until));
        self.over_cap_until_ms = Some(next);
        next
    }

    pub fn over_cap_until_ms(&self, now_ms: u64) -> Option<u64> {
        self.over_cap_until_ms.filter(|&until| until > now_ms)
    }

    pub fn reset_on_network_change(&mut self) {
        self.attempt = 0;
    }
}
