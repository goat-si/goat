//! Go's `tokenBucket` (`pen/internal/relayserver/quota.go:50-71`) as the tunnel uses it: the OPEN bucket
//! (`allowTunnelOpen`, `tunnel.go:47-56`) and the rejected-open bucket (`consumeTunnelReject`, `tunnel.go:58-67`).
//!
//! Times are [`Instant`]s from the relay's traffic clock (Go's `traffic.clock`). Go subtracts two `time.Now` readings, which
//! uses the monotonic clock, so a monotonic instant keeps Go's behaviour when the wall clock steps; tests step a fixed
//! base instant as Go's tests step `fakeClock`.

use std::time::Instant;

/// A token bucket that starts full on its first refill.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TokenBucket {
    tokens: f64,
    /// When it was last refilled; `None` is Go's zero `refilled`.
    refilled: Option<Instant>,
}

impl TokenBucket {
    /// `refill`: the first call fills the bucket to `burst`; later calls add `rate` tokens per second since the
    /// last refill, up to `burst`. A time at or before the last refill changes nothing (Go's `d > 0`).
    pub fn refill(&mut self, now: Instant, rate: f64, burst: f64) {
        let Some(refilled) = self.refilled else {
            self.tokens = burst;
            self.refilled = Some(now);
            return;
        };
        match now.checked_duration_since(refilled) {
            Some(d) if !d.is_zero() => {
                self.tokens = burst.min(self.tokens + d.as_secs_f64() * rate);
                self.refilled = Some(now);
            }
            _ => {}
        }
    }

    /// `full`: whether the bucket holds its whole burst after a refill; a rate at or below zero is always full.
    pub fn full(&mut self, now: Instant, rate: f64, burst: f64) -> bool {
        if rate <= 0.0 {
            return true;
        }
        self.refill(now, rate, burst);
        self.tokens >= burst
    }

    /// Refill, then take one token if a whole one is there (the body of `allowTunnelOpen` and
    /// `consumeTunnelReject`). False leaves the bucket as refilled.
    pub fn take(&mut self, now: Instant, rate: f64, burst: f64) -> bool {
        self.refill(now, rate, burst);
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }

    /// The tokens left after the last refill or take.
    pub fn tokens(&self) -> f64 {
        self.tokens
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn starts_full_then_refills_at_its_rate_up_to_the_burst() {
        let t0 = Instant::now();
        let mut b = TokenBucket::default();
        for _ in 0..3 {
            assert!(b.take(t0, 1.0, 3.0));
        }
        assert!(!b.take(t0, 1.0, 3.0));
        // Half a second refills half a token: still not a whole one.
        assert!(!b.take(t0 + Duration::from_millis(500), 1.0, 3.0));
        assert_eq!(b.tokens(), 0.5);
        assert!(b.take(t0 + Duration::from_millis(1000), 1.0, 3.0));
        // A long pause refills to the burst, never past it.
        b.refill(t0 + Duration::from_secs(100), 1.0, 3.0);
        assert_eq!(b.tokens(), 3.0);
    }

    #[test]
    fn an_earlier_or_equal_time_changes_nothing() {
        let t0 = Instant::now() + Duration::from_secs(10);
        let mut b = TokenBucket::default();
        assert!(b.take(t0, 64.0, 2.0));
        b.refill(t0 - Duration::from_secs(5), 64.0, 2.0);
        assert_eq!(b.tokens(), 1.0);
        b.refill(t0, 64.0, 2.0);
        assert_eq!(b.tokens(), 1.0);
        // The stamp did not move back: a later refill counts from t0.
        b.refill(t0 + Duration::from_millis(1), 64.0, 2.0);
        assert!((b.tokens() - 1.064).abs() < 1e-9);
    }

    #[test]
    fn full_is_true_without_a_rate_and_after_a_refill_to_the_burst() {
        let t0 = Instant::now();
        let mut b = TokenBucket::default();
        assert!(b.full(t0, 0.0, 5.0));
        assert_eq!(b.tokens(), 0.0, "a zero rate never touches the bucket");
        assert!(b.full(t0, 1.0, 5.0));
        assert!(b.take(t0, 1.0, 5.0));
        assert!(!b.full(t0, 1.0, 5.0));
        assert!(b.full(t0 + Duration::from_secs(1), 1.0, 5.0));
    }
}
