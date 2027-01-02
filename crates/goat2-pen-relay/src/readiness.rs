//! Non-Go-parity-breaking relay readiness & capacity snapshot for multi-relay HA health
//! supervision (Issue #7114).
//!
//! Leaves `/healthz` ([`crate::contract::HEALTHZ_BODY`]) and all Go-parity HTTP routes untouched,
//! while giving Rust embedders and operators a clean lock-free-pressure readiness view of socket,
//! queue, read-pool, and cgroup memory headroom.

/// High-level readiness state of a running [`crate::Relay`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayReadinessState {
    /// Accepting new uplinks and client sessions normally.
    Ready,
    /// Accepting traffic, but socket or memory-budget utilization crossed the soft watermark.
    Degraded,
    /// At or above hard socket/budget limits or under cgroup memory pressure (`1013 busy` / `429`).
    Overloaded,
    /// Relay shutdown is in progress; new sockets are refused.
    Closing,
}

/// Point-in-time load and readiness snapshot of a [`crate::Relay`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayReadiness {
    pub ready: bool,
    pub state: RelayReadinessState,
    pub sockets: usize,
    pub max_sockets: usize,
    pub rooms: usize,
    pub queued_bytes: i64,
    pub max_queued_bytes: i64,
    pub reading_bytes: i64,
    pub max_reading_bytes: i64,
    pub memory_tight: bool,
    pub closing: bool,
}

/// Raw counters sampled from a [`crate::Relay`] to compute [`RelayReadiness`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelayReadinessInput {
    pub closing: bool,
    pub memory_tight: bool,
    pub sockets: usize,
    pub max_sockets: usize,
    pub rooms: usize,
    pub queued_bytes: i64,
    pub max_queued_bytes: i64,
    pub reading_bytes: i64,
    pub max_reading_bytes: i64,
}

impl RelayReadiness {
    /// Build a readiness snapshot from raw counters. Soft degradation starts at 80% of socket,
    /// queue, or read-pool ceilings; overload triggers at 100% or under cgroup memory pressure.
    pub fn evaluate(input: RelayReadinessInput) -> Self {
        let at_cap = |used: i64, max: i64| max > 0 && used >= max;
        let near_cap =
            |used: i64, max: i64| max > 0 && used.saturating_mul(5) >= max.saturating_mul(4);

        let sockets_i64 = i64::try_from(input.sockets).unwrap_or(i64::MAX);
        let max_sockets_i64 = i64::try_from(input.max_sockets).unwrap_or(i64::MAX);

        let state = if input.closing {
            RelayReadinessState::Closing
        } else if input.memory_tight
            || at_cap(sockets_i64, max_sockets_i64)
            || at_cap(input.queued_bytes, input.max_queued_bytes)
            || at_cap(input.reading_bytes, input.max_reading_bytes)
        {
            RelayReadinessState::Overloaded
        } else if near_cap(sockets_i64, max_sockets_i64)
            || near_cap(input.queued_bytes, input.max_queued_bytes)
            || near_cap(input.reading_bytes, input.max_reading_bytes)
        {
            RelayReadinessState::Degraded
        } else {
            RelayReadinessState::Ready
        };

        Self {
            ready: matches!(
                state,
                RelayReadinessState::Ready | RelayReadinessState::Degraded
            ),
            state,
            sockets: input.sockets,
            max_sockets: input.max_sockets,
            rooms: input.rooms,
            queued_bytes: input.queued_bytes,
            max_queued_bytes: input.max_queued_bytes,
            reading_bytes: input.reading_bytes,
            max_reading_bytes: input.max_reading_bytes,
            memory_tight: input.memory_tight,
            closing: input.closing,
        }
    }

    /// Utilization ratio `[0.0, 1.0+]` across sockets, queued bytes, and reading bytes.
    pub fn peak_utilization(&self) -> f64 {
        let ratio = |used: i64, max: i64| -> f64 {
            if max <= 0 {
                0.0
            } else {
                (used.max(0) as f64) / (max as f64)
            }
        };
        ratio(
            i64::try_from(self.sockets).unwrap_or(i64::MAX),
            i64::try_from(self.max_sockets).unwrap_or(i64::MAX),
        )
        .max(ratio(self.queued_bytes, self.max_queued_bytes))
        .max(ratio(self.reading_bytes, self.max_reading_bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_classifies_ready_degraded_overloaded_and_closing() {
        let base = RelayReadinessInput {
            max_sockets: 100,
            rooms: 5,
            max_queued_bytes: 1000,
            max_reading_bytes: 1000,
            ..RelayReadinessInput::default()
        };
        let ready = RelayReadiness::evaluate(RelayReadinessInput {
            sockets: 10,
            queued_bytes: 100,
            ..base
        });
        assert!(ready.ready);
        assert_eq!(ready.state, RelayReadinessState::Ready);

        let degraded = RelayReadiness::evaluate(RelayReadinessInput {
            sockets: 80,
            queued_bytes: 100,
            ..base
        });
        assert!(degraded.ready);
        assert_eq!(degraded.state, RelayReadinessState::Degraded);
        assert!((degraded.peak_utilization() - 0.8).abs() < 1e-9);

        let tight = RelayReadiness::evaluate(RelayReadinessInput {
            memory_tight: true,
            sockets: 10,
            ..base
        });
        assert!(!tight.ready);
        assert_eq!(tight.state, RelayReadinessState::Overloaded);

        let full = RelayReadiness::evaluate(RelayReadinessInput {
            sockets: 100,
            ..base
        });
        assert!(!full.ready);
        assert_eq!(full.state, RelayReadinessState::Overloaded);

        let closing = RelayReadiness::evaluate(RelayReadinessInput {
            closing: true,
            ..base
        });
        assert!(!closing.ready);
        assert_eq!(closing.state, RelayReadinessState::Closing);
    }
}
