//! Per-peer backoff for outbound memory sync. Every local memory write dialed every bound peer Pen
//! reported online, so a peer whose memory stream kept failing was dialed and logged again after
//! each write (devlog 2026-12-21-host-cpu-autohub-livelock). A peer that failed waits 5 s, doubling
//! up to 5 minutes. A new connection or member incarnation, an offline observation, a successful
//! round or a person's Sync now for that machine retries it at once.
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(super) const FIRST: Duration = Duration::from_secs(5);
pub(super) const CAP: Duration = Duration::from_secs(300);

/// The member incarnation and connection a failure was seen on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Incarnation {
    pub(super) member_gen: u64,
    pub(super) conn_gen: u64,
}

struct Failure {
    at: Incarnation,
    failures: u32,
    until: Instant,
}

#[derive(Default)]
pub(super) struct MemorySyncBackoff(HashMap<String, Failure>);

/// The wait after the `failures`-th failure in a row: 5 s, 10 s, 20 s, ... capped at [CAP].
pub(super) fn delay(failures: u32) -> Duration {
    FIRST
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(CAP)
}

impl MemorySyncBackoff {
    /// How long the peer still waits, or `None` to dial it now.
    pub(super) fn remaining(&self, node: &str, at: Incarnation, now: Instant) -> Option<Duration> {
        let failure = self.0.get(node).filter(|f| f.at == at)?;
        let left = failure.until.saturating_duration_since(now);
        (!left.is_zero()).then_some(left)
    }

    /// Record a failed round. Returns how many rounds in a row failed on this incarnation.
    pub(super) fn failed(&mut self, node: &str, at: Incarnation, now: Instant) -> u32 {
        let failures = self
            .0
            .get(node)
            .filter(|f| f.at == at)
            .map_or(0, |f| f.failures)
            .saturating_add(1);
        self.0.insert(
            node.to_owned(),
            Failure {
                at,
                failures,
                until: now + delay(failures),
            },
        );
        failures
    }

    pub(super) fn clear(&mut self, node: &str) {
        self.0.remove(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Incarnation = Incarnation {
        member_gen: 1,
        conn_gen: 2,
    };

    #[test]
    fn delay_doubles_from_five_seconds_and_caps_at_five_minutes() {
        let seconds: Vec<u64> = (1..=8).map(|n| delay(n).as_secs()).collect();
        assert_eq!(seconds, [5, 10, 20, 40, 80, 160, 300, 300]);
        assert_eq!(delay(u32::MAX), CAP);
    }

    #[test]
    fn a_failed_peer_waits_until_it_reconnects_succeeds_or_the_delay_passes() {
        let now = Instant::now();
        let mut backoff = MemorySyncBackoff::default();
        assert_eq!(backoff.remaining("peer", AT, now), None);
        assert_eq!(backoff.failed("peer", AT, now), 1);
        assert_eq!(backoff.remaining("peer", AT, now), Some(FIRST));
        assert_eq!(backoff.remaining("other", AT, now), None, "per peer");
        assert_eq!(backoff.remaining("peer", AT, now + FIRST), None);
        assert_eq!(backoff.failed("peer", AT, now + FIRST), 2);
        assert_eq!(backoff.remaining("peer", AT, now + FIRST), Some(2 * FIRST));
        let reconnected = Incarnation { conn_gen: 3, ..AT };
        assert_eq!(backoff.remaining("peer", reconnected, now + FIRST), None);
        assert_eq!(
            backoff.failed("peer", reconnected, now + FIRST),
            1,
            "a new connection starts over"
        );
        let rejoined = Incarnation {
            member_gen: 4,
            ..reconnected
        };
        assert_eq!(backoff.remaining("peer", rejoined, now + FIRST), None);
        backoff.clear("peer");
        assert_eq!(backoff.remaining("peer", reconnected, now + FIRST), None);
        assert_eq!(backoff.failed("peer", reconnected, now + FIRST), 1);
    }
}
