//! The lock a person puts on the Vault, and how often a passphrase may be tried on it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, TryLockError};
use std::time::{Duration, Instant};

use super::VaultError;

/// The longest pause after a wrong passphrase.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Wrong {
    pause: Duration,
    until: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct PersonLock {
    locked: AtomicBool,
    wrong: Mutex<Wrong>,
}

impl PersonLock {
    pub(super) fn is_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }

    pub(super) fn lock(&self) {
        self.locked.store(true, Ordering::SeqCst);
    }

    /// Opens the lock when `is_right` says so. One try at a time, because each takes a lot of memory, and after a wrong one
    /// the next has to wait: 1 second, then twice as long each time.
    pub(super) fn open(
        &self,
        now: impl Fn() -> Instant,
        is_right: impl FnOnce() -> Result<bool, VaultError>,
    ) -> Result<(), VaultError> {
        let mut wrong = match self.wrong.try_lock() {
            Ok(wrong) => wrong,
            Err(TryLockError::Poisoned(wrong)) => wrong.into_inner(),
            Err(TryLockError::WouldBlock) => return Err(VaultError::TryLater),
        };
        if wrong.until.is_some_and(|until| now() < until) {
            return Err(VaultError::TryLater);
        }
        if is_right()? {
            *wrong = Wrong::default();
            self.locked.store(false, Ordering::SeqCst);
        } else {
            wrong.pause = (wrong.pause * 2).clamp(Duration::from_secs(1), LONGEST_PAUSE);
            // From the end of this try, which can itself take longer than the pause.
            wrong.until = Some(now() + wrong.pause);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn each_wrong_passphrase_makes_the_next_one_wait_longer() {
        let lock = PersonLock::default();
        lock.lock();
        let time = Cell::new(Instant::now());
        let pass = |span| time.set(time.get() + span);
        let right = || lock.open(|| time.get(), || Ok(true));
        for round in 0..2 {
            for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
                let wrong = || {
                    // One try at a time, and a slow one does not use up its own pause.
                    assert_eq!(right(), Err(VaultError::TryLater));
                    pass(Duration::from_secs(90));
                    Ok(false)
                };
                assert_eq!(lock.open(|| time.get(), wrong), Ok(()));
                pass(Duration::from_secs(seconds) - Duration::from_millis(1));
                assert_eq!(right(), Err(VaultError::TryLater), "{seconds}");
                assert!(lock.is_locked());
                pass(Duration::from_millis(1));
            }
            // The right one opens it and ends the pauses.
            assert_eq!(right(), Ok(()));
            assert!(!lock.is_locked(), "{round}");
            lock.lock();
        }
    }
}
