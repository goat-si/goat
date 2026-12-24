//! Tries again when a removed phone or machine could not be written down, or its values could not be deleted.

use std::sync::{Arc, Weak};
use std::time::Duration;

use super::SecretIntake;

/// Waits before each new attempt. The last one repeats.
const DELAYS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
];

impl Drop for SecretIntake {
    fn drop(&mut self) {
        self.removals.notify_one();
    }
}

impl SecretIntake {
    /// Starts [retry_removals] for this intake.
    pub fn keep_removing(self: &Arc<Self>, now_ms: fn() -> i64) -> tokio::task::JoinHandle<()> {
        tokio::spawn(retry_removals(Arc::downgrade(self), now_ms))
    }
}

/// Runs until the intake is dropped. It sleeps while nothing is left to delete, and a new revoke starts the waits over.
pub async fn retry_removals(intake: Weak<SecretIntake>, now_ms: fn() -> i64) {
    let Some(wake) = intake.upgrade().map(|intake| intake.removals.clone()) else {
        return;
    };
    loop {
        wake.notified().await;
        let mut attempt = 0;
        loop {
            tokio::select! {
                () = wake.notified() => {
                    if intake.strong_count() == 0 {
                        return;
                    }
                    attempt = 0;
                    continue;
                }
                () = tokio::time::sleep(DELAYS[attempt]) => {}
            }
            attempt = (attempt + 1).min(DELAYS.len() - 1);
            let Some(intake) = intake.upgrade() else {
                return;
            };
            // Deletes files and writes the ledger.
            let done = tokio::task::spawn_blocking(move || intake.try_again(now_ms())).await;
            if matches!(done, Ok(true)) {
                break;
            }
        }
        if intake.strong_count() == 0 {
            return;
        }
    }
}
