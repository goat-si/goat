//! Waits longer after each answer of a locked or busy system keychain and each prompt a person cancelled, so that a waiting
//! agent does not ask it, and the person, again and again.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{KeyStoreUnavailable, KeychainProbeFailure as Failure};

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(30);

struct Pause {
    failure: Failure,
    wait: Duration,
    until: Instant,
}

#[derive(Default)]
pub(super) struct Backoff(Mutex<Option<Pause>>);

impl Backoff {
    /// The last failure again, while its pause lasts.
    pub(super) fn check(&self, now: Instant) -> Result<(), KeyStoreUnavailable> {
        let pause = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &*pause {
            Some(pause) if now < pause.until => Err(pause.failure.into()),
            _ => Ok(()),
        }
    }

    pub(super) fn note<T>(&self, result: &Result<T, KeyStoreUnavailable>, now: Instant) {
        let busy = result
            .as_ref()
            .err()
            .map(|error| error.failure)
            .filter(|failure| {
                matches!(
                    failure,
                    Failure::KeychainLocked
                        | Failure::InteractionNotAllowed
                        | Failure::BiometricAuthRequired
                        | Failure::Timeout
                )
            });
        let mut pause = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *pause = busy.map(|failure| {
            let wait = pause
                .as_ref()
                .map_or(FIRST, |last| (last.wait * 2).min(LONGEST));
            Pause {
                failure,
                wait,
                until: now + wait,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_keychain_is_asked_less_and_less_often() {
        let backoff = Backoff::default();
        let locked = Err::<(), _>(Failure::KeychainLocked.into());
        let mut now = Instant::now();
        assert!(backoff.check(now).is_ok());
        for seconds in [1, 2, 4, 8, 16, 30, 30] {
            backoff.note(&locked, now);
            now += Duration::from_secs(seconds);
            let early = backoff.check(now - Duration::from_millis(1)).unwrap_err();
            assert_eq!(early.failure, Failure::KeychainLocked, "{seconds}");
            assert!(backoff.check(now).is_ok(), "{seconds}");
        }
        // An answer ends it, and so does another kind of failure.
        for end in [Ok(()), Err(KeyStoreUnavailable::unavailable())] {
            backoff.note(&locked, now);
            backoff.note(&end, now);
            assert!(backoff.check(now).is_ok());
        }
    }
}
