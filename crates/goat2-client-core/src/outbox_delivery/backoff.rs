//! Deterministic bounded exponential retry backoff policy with injectable clock (`now_ms`).

use serde::{Deserialize, Serialize};

use crate::contracts::CoreContractError;
use crate::outbox_delivery::OutboxDeliveryError;

/// Default initial retry backoff delay (1 second).
pub const DEFAULT_BASE_DELAY_MS: u64 = 1_000;

/// Default maximum retry backoff cap (30 seconds).
pub const DEFAULT_MAX_DELAY_MS: u64 = 30_000;

/// Default maximum delivery attempts before transitioning to `FailedPermanent`.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;

/// Maximum permitted jitter fraction in basis points (50% = 5,000 bps).
pub const MAX_JITTER_BASIS_POINTS: u16 = 5_000;

/// Bounded exponential retry policy evaluated purely against caller-supplied `now_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryPolicy {
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub max_attempts: u32,
    /// Optional deterministic hash-derived jitter in basis points (`0..=5000`).
    /// Default is `0` for strict deterministic schedules.
    pub jitter_basis_points: u16,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: DEFAULT_BASE_DELAY_MS,
            max_delay_ms: DEFAULT_MAX_DELAY_MS,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            jitter_basis_points: 0,
        }
    }
}

impl RetryPolicy {
    pub fn validate(&self) -> Result<(), OutboxDeliveryError> {
        if self.base_delay_ms == 0 {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "base_delay_ms".into(),
                    reason: "base_delay_ms must be > 0".into(),
                },
            ));
        }
        if self.max_delay_ms < self.base_delay_ms {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "max_delay_ms".into(),
                    reason: "max_delay_ms must be >= base_delay_ms".into(),
                },
            ));
        }
        if self.max_attempts == 0 {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "max_attempts".into(),
                    reason: "max_attempts must be > 0".into(),
                },
            ));
        }
        if self.jitter_basis_points > MAX_JITTER_BASIS_POINTS {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "jitter_basis_points".into(),
                    reason: format!("jitter_basis_points must be <= {MAX_JITTER_BASIS_POINTS}"),
                },
            ));
        }
        Ok(())
    }

    /// Compute the bounded exponential backoff delay after `attempt_count` failed attempts,
    /// returning `None` when `attempt_count >= max_attempts`.
    pub fn delay_for_attempt(&self, attempt_count: u32, client_request_id: &str) -> Option<u64> {
        if attempt_count >= self.max_attempts {
            return None;
        }
        let exp = attempt_count.saturating_sub(1).min(30);
        let multiplier = 1u64.checked_shl(exp).unwrap_or(u64::MAX);
        let raw_delay = self
            .base_delay_ms
            .saturating_mul(multiplier)
            .min(self.max_delay_ms);

        if self.jitter_basis_points == 0 {
            return Some(raw_delay);
        }

        let max_jitter = raw_delay.saturating_mul(u64::from(self.jitter_basis_points)) / 10_000;
        if max_jitter == 0 {
            return Some(raw_delay);
        }
        let hash = fnv1a_hash(client_request_id.as_bytes(), attempt_count);
        let jitter = hash % (max_jitter.saturating_add(1));
        Some(raw_delay.saturating_add(jitter).min(self.max_delay_ms))
    }

    /// Compute the absolute next retry timestamp (`now_ms + delay`), or `None` if exhausted.
    pub fn next_retry_at_ms(
        &self,
        attempt_count: u32,
        now_ms: u64,
        client_request_id: &str,
    ) -> Option<u64> {
        let delay = self.delay_for_attempt(attempt_count, client_request_id)?;
        Some(now_ms.saturating_add(delay))
    }
}

fn fnv1a_hash(bytes: &[u8], attempt: u32) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    for b in attempt.to_le_bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
