//! The finger that a pause or an emergency stop has to lift. The lease that put it down is over by then, so its own
//! TouchEnd no longer counts, and a release that failed would leave it down for whoever controls the phone next.

use super::*;

/// How long one release may take. Input waits for it.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

impl CommandEngine {
    /// Lifts the finger when a stop still owes that. True when nothing is owed any more.
    pub(super) async fn settle_release(&self, device_id: &str) -> bool {
        let turn = {
            let state = self.state.lock().await;
            match state.sessions.get(device_id) {
                Some(session) if session.release_owed => Arc::clone(&session.release_turn),
                _ => return true,
            }
        };
        let _turn = turn.lock().await;
        let driver = {
            let state = self.state.lock().await;
            match state.sessions.get(device_id) {
                Some(session) if session.release_owed => Arc::clone(&session.driver),
                _ => return true,
            }
        };
        match tokio::time::timeout(RELEASE_TIMEOUT, driver.release_hid(device_id)).await {
            // A driver without a release holds no finger down.
            Ok(Ok(()) | Err(PhoneError::Unimplemented(_))) => {
                self.release_done(device_id).await;
                true
            }
            Ok(Err(err)) if execution::release_never_left(&err) => false,
            _ => {
                self.record_release_taint(device_id, 0).await;
                false
            }
        }
    }

    pub(super) async fn release_done(&self, device_id: &str) {
        if let Some(session) = self.state.lock().await.sessions.get_mut(device_id) {
            session.release_owed = false;
        }
    }

    /// [Self::settle_release] for an input that is about to be admitted. Input that is refused anyway does not try.
    pub(super) async fn settle_release_before_input(&self, device_id: &str) {
        let runs = {
            let state = self.state.lock().await;
            !state.emergency_stopped
                && state.locks.get(device_id).is_some_and(|l| !l.paused)
                && state.sessions.get(device_id).is_some_and(|s| {
                    s.release_owed && !s.emergency_stopped && !s.taint.is_tainted()
                })
        };
        if runs {
            self.settle_release(device_id).await;
        }
    }
}
