//! The Pool brain deadline of one MCP call (GOAT2_POOL=1): the router runs the handler of a gated
//! call of the Pool's main bot inside [CALL_BRAIN_DEADLINE], the end of the brain permit its fence
//! confirmed, so a handler that waits before it mutates checks [BrainDeadline::passed] right
//! before the mutation and writes nothing once another machine may hold the brain. Outside such a
//! call (not gated, the Pool off) there is no deadline.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The end of a brain permit, on this process's monotonic clock and on the wall clock (which keeps
/// running while a machine sleeps); passed once either clock reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrainDeadline {
    pub until: Instant,
    pub until_wall_ms: u64,
}

impl BrainDeadline {
    /// A deadline `ttl` from now, on both clocks.
    pub fn after(ttl: Duration) -> Self {
        Self {
            until: Instant::now() + ttl,
            until_wall_ms: wall_now_ms()
                .saturating_add(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX)),
        }
    }

    /// Either clock reached the deadline.
    pub fn passed(&self) -> bool {
        Instant::now() >= self.until
            || wall_now_ms() >= self.until_wall_ms
            || test_clock::expired(self)
    }
}

/// Test seam (feature `test-support`): a deadline expired here reads as passed everywhere from
/// then on, whatever the clocks say, so a test runs a call's brain deadline out at an exact point
/// instead of waiting on real time.
#[cfg(any(test, feature = "test-support"))]
pub mod test_clock {
    use super::BrainDeadline;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static EXPIRED: Mutex<Vec<BrainDeadline>> = Mutex::new(Vec::new());
    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// A test deadline `ttl` from now on the monotonic clock, unique to this call: its wall part
    /// is a value no real deadline has (far beyond any wall clock), so tests running in parallel
    /// can never make equal deadlines, and [expire] ends this one alone.
    pub fn deadline(ttl: Duration) -> BrainDeadline {
        BrainDeadline {
            until: Instant::now() + ttl,
            until_wall_ms: u64::MAX - NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// From now on `deadline.passed()` is true (make it with [deadline], so no other deadline is
    /// equal to it).
    pub fn expire(deadline: BrainDeadline) {
        EXPIRED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(deadline);
    }

    pub(super) fn expired(deadline: &BrainDeadline) -> bool {
        EXPIRED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(deadline)
    }
}

#[cfg(not(any(test, feature = "test-support")))]
mod test_clock {
    pub(super) fn expired(_deadline: &super::BrainDeadline) -> bool {
        false
    }
}

/// Milliseconds since the Unix epoch.
pub fn wall_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

tokio::task_local! {
    /// The brain deadline of the gated MCP call this task runs.
    pub static CALL_BRAIN_DEADLINE: BrainDeadline;
}

/// The brain deadline of the call this task runs, if it is gated (capture it before moving work to
/// a blocking thread, where the task-local is not visible).
pub fn call_brain_deadline() -> Option<BrainDeadline> {
    CALL_BRAIN_DEADLINE.try_with(|d| *d).ok()
}

/// Whether this task's gated call is past its brain deadline (false when not gated).
pub fn call_brain_deadline_passed() -> bool {
    call_brain_deadline().is_some_and(|d| d.passed())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_deadline_reads_as_passed_whatever_the_clocks_say() {
        let deadline = test_clock::deadline(Duration::from_secs(3600));
        let other = test_clock::deadline(Duration::from_secs(3600));
        assert_ne!(
            deadline, other,
            "test deadlines are unique even when made together"
        );
        assert!(!deadline.passed());
        test_clock::expire(deadline);
        assert!(deadline.passed());
        assert!(!other.passed(), "only the deadline expired");
    }

    #[tokio::test]
    async fn the_deadline_is_scoped_to_the_call_and_passes_on_either_clock() {
        assert_eq!(call_brain_deadline(), None);
        assert!(!call_brain_deadline_passed());
        let open = BrainDeadline {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: wall_now_ms() + 60_000,
        };
        CALL_BRAIN_DEADLINE
            .scope(open, async {
                assert_eq!(call_brain_deadline(), Some(open));
                assert!(!call_brain_deadline_passed());
            })
            .await;
        for passed in [
            BrainDeadline {
                until: Instant::now(),
                ..open
            },
            BrainDeadline {
                until_wall_ms: wall_now_ms(),
                ..open
            },
        ] {
            CALL_BRAIN_DEADLINE
                .scope(passed, async { assert!(call_brain_deadline_passed()) })
                .await;
        }
        assert_eq!(call_brain_deadline(), None);
    }
}
