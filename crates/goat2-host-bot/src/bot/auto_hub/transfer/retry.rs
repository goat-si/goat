//! Bounded exponential retry for Hub work that keeps failing in the same state. Without it the
//! coordinator retried a failed export or replication every 0.25-2.25 s, re-reading every
//! attachment or re-hashing the sealed copy each time (devlog 2026-12-21-host-cpu-autohub-livelock).
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

pub(super) const FIRST: Duration = Duration::from_secs(1);
pub(super) const CAP: Duration = Duration::from_secs(60);

/// The wait after the `failures`-th failure in a row: 1 s, 2 s, 4 s, ... capped at [CAP].
pub(super) fn delay(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    FIRST.saturating_mul(1 << doublings).min(CAP)
}

struct Failure<K> {
    key: K,
    failures: u32,
    until: Instant,
    error: String,
}

/// The last failure of one kind of Hub work. `K` is the state the work ran in: another state
/// runs at once, the same state waits out its delay.
pub(super) struct Backoff<K>(Mutex<Option<Failure<K>>>);

impl<K> Default for Backoff<K> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<K: PartialEq> Backoff<K> {
    /// The reason to report instead of running the work again, while it waits in the same state.
    pub(super) fn wait(&self, key: &K) -> Option<String> {
        let held = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let failure = held.as_ref().filter(|f| f.key == *key)?;
        let left = failure.until.checked_duration_since(Instant::now())?;
        (!left.is_zero()).then(|| {
            format!(
                "{} (Hub retry in {} s)",
                failure.error,
                left.as_secs_f64().ceil() as u64
            )
        })
    }

    /// Record how the work went: a success clears the delay, a failure doubles it.
    pub(super) fn record<T>(&self, key: K, result: &Result<T, String>) {
        let mut held = self.0.lock().unwrap_or_else(|p| p.into_inner());
        match result {
            Ok(_) => *held = None,
            Err(error) => {
                let failures = held
                    .as_ref()
                    .filter(|f| f.key == key)
                    .map_or(0, |f| f.failures)
                    .saturating_add(1);
                *held = Some(Failure {
                    key,
                    failures,
                    until: Instant::now() + delay(failures),
                    error: error.clone(),
                });
            }
        }
    }
}

/// Lock contention and a copy superseded by a newer write clear on their own; they never extend
/// a delay.
pub(super) fn busy(error: &str) -> bool {
    matches!(
        error,
        "Hub copy in progress" | "Hub writes still active" | super::SUPERSEDED
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_doubles_from_one_second_and_caps_at_a_minute() {
        let seconds: Vec<u64> = (1..=9).map(|n| delay(n).as_secs()).collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(delay(u32::MAX), CAP);
    }

    #[tokio::test(start_paused = true)]
    async fn same_state_waits_another_state_or_a_success_runs_at_once() {
        let backoff = Backoff::<u32>::default();
        assert_eq!(backoff.wait(&1), None);
        backoff.record(1, &Err::<(), _>("nonportable".to_owned()));
        let waiting = backoff.wait(&1).expect("same state waits");
        assert!(
            waiting.starts_with("nonportable (Hub retry in 1 s"),
            "{waiting}"
        );
        assert_eq!(backoff.wait(&2), None, "a changed state runs at once");
        tokio::time::advance(FIRST).await;
        assert_eq!(backoff.wait(&1), None, "the delay has passed");
        backoff.record(1, &Err::<(), _>("nonportable".to_owned()));
        tokio::time::advance(Duration::from_millis(1_500)).await;
        assert!(backoff.wait(&1).is_some(), "the second failure waits 2 s");
        tokio::time::advance(Duration::from_millis(500)).await;
        assert_eq!(backoff.wait(&1), None);
        backoff.record(1, &Ok(()));
        backoff.record(1, &Err::<(), _>("again".to_owned()));
        tokio::time::advance(FIRST).await;
        assert_eq!(backoff.wait(&1), None, "a success restarted the schedule");
        backoff.record(2, &Err::<(), _>("other".to_owned()));
        tokio::time::advance(FIRST).await;
        assert_eq!(
            backoff.wait(&2),
            None,
            "a new state starts at the first delay"
        );
    }

    #[test]
    fn only_lock_contention_is_busy() {
        assert!(busy("Hub copy in progress"));
        assert!(busy("Hub writes still active"));
        assert!(!busy("nonportable or excessive attachment"));
    }
}
