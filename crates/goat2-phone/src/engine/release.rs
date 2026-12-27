//! The finger that a pause or an emergency stop has to lift. The lease that put it down is over by then, so its own
//! TouchEnd no longer counts, and a release that failed would leave it down for whoever controls the phone next.

use super::*;

/// How long one release may take. Input waits for it.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// The releases of one phone. They run one at a time, and each counts only for the stops that came before it started.
#[derive(Default)]
pub(super) struct ReleaseFence {
    turn: Arc<Mutex<()>>,
    /// How many stops asked for a release. It only grows.
    asked: AtomicU64,
    /// The last of them that a finished release covers.
    covered: AtomicU64,
}

impl ReleaseFence {
    /// Notes a stop. Called under the state lock that also ends the lease, so no input is admitted in between.
    pub(super) fn owe(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn is_owed(&self) -> bool {
        self.covered.load(Ordering::SeqCst) < self.asked.load(Ordering::SeqCst)
    }

    /// Waits until no release is running, and keeps others from starting.
    async fn turn(&self) -> tokio::sync::OwnedMutexGuard<()> {
        Arc::clone(&self.turn).lock_owned().await
    }

    /// Lifts the finger once, whether a stop asked for it or not.
    pub(super) async fn lift(
        self: &Arc<Self>,
        driver: Arc<dyn PhoneDriver>,
        device_id: &str,
    ) -> Result<(), PhoneError> {
        self.run(driver, device_id, false).await
    }

    /// Lifts the finger when control is given back. The phone may stay awake for whoever is next.
    pub(super) async fn lift_and_keep_awake(&self, driver: Arc<dyn PhoneDriver>, device_id: &str) {
        let turn = self.turn().await;
        let device_id = device_id.to_owned();
        let release = tokio::spawn(async move {
            let _turn = turn;
            let lift = driver.release_hid_with_options(&device_id, false);
            let _ = tokio::time::timeout(RELEASE_TIMEOUT, lift).await;
        });
        let _ = release.await;
    }

    /// Lifts the finger for every stop so far. Does nothing when an earlier release covers them.
    pub(super) async fn settle(
        self: &Arc<Self>,
        driver: Arc<dyn PhoneDriver>,
        device_id: &str,
    ) -> Result<(), PhoneError> {
        self.run(driver, device_id, true).await
    }

    /// The release has a task of its own. A caller that stops waiting does not take back what is on its way to the phone, so
    /// the turn ends with the release and not with the caller.
    async fn run(
        self: &Arc<Self>,
        driver: Arc<dyn PhoneDriver>,
        device_id: &str,
        only_owed: bool,
    ) -> Result<(), PhoneError> {
        let fence = Arc::clone(self);
        let device_id = device_id.to_owned();
        let release = tokio::spawn(async move {
            let _turn = fence.turn().await;
            loop {
                if only_owed && !fence.is_owed() {
                    return Ok(());
                }
                let asked = fence.asked.load(Ordering::SeqCst);
                let released =
                    tokio::time::timeout(RELEASE_TIMEOUT, driver.release_hid(&device_id))
                        .await
                        .unwrap_or_else(|_| {
                            Err(PhoneError::Transport("release timed out".to_owned()))
                        });
                // A driver without a release holds no finger down.
                if matches!(released, Ok(()) | Err(PhoneError::Unimplemented(_))) {
                    fence.covered.fetch_max(asked, Ordering::SeqCst);
                }
                // A stop that came meanwhile needs one of its own.
                if !only_owed || fence.asked.load(Ordering::SeqCst) == asked {
                    return released;
                }
            }
        });
        release
            .await
            .unwrap_or_else(|_| Err(PhoneError::Transport("the release was cut off".to_owned())))
    }
}

impl CommandEngine {
    /// Lifts the finger when a stop still owes that.
    pub(super) async fn settle_release(&self, device_id: &str) {
        let (driver, release) = {
            let state = self.state.lock().await;
            match state.sessions.get(device_id) {
                Some(s) if s.release.is_owed() => (Arc::clone(&s.driver), Arc::clone(&s.release)),
                _ => return,
            }
        };
        match release.settle(driver, device_id).await {
            Ok(()) => {}
            Err(err) if execution::release_never_left(&err) => {}
            Err(_) => self.record_release_taint(device_id, 0).await,
        }
    }

    /// [Self::settle_release] for an input that is about to be admitted. Input that is refused anyway does not try.
    pub(super) async fn settle_release_before_input(&self, device_id: &str) {
        let runs = {
            let state = self.state.lock().await;
            !state.emergency_stopped
                && state.locks.get(device_id).is_some_and(|l| !l.paused)
                && state.sessions.get(device_id).is_some_and(|s| {
                    s.release.is_owed() && !s.emergency_stopped && !s.taint.is_tainted()
                })
        };
        if runs {
            self.settle_release(device_id).await;
        }
    }
}
