//! The finger that a pause, an emergency stop or the end of a lease has to lift. The lease that put it down is over by then, so its own
//! TouchEnd no longer counts, and a release that failed would leave it down for whoever controls the phone next.

use super::*;

/// How long one release may take. Input waits for it.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// The releases of one phone. They run one at a time. Whoever wants one notes a debt first, and no input runs while there is one,
/// so a release that still waits for its turn cannot end a newer touch.
#[derive(Default)]
pub(super) struct ReleaseFence {
    turn: Arc<Mutex<()>>,
    /// The number of the last debt. It only grows.
    asked: AtomicU64,
    /// The last debt that a finished release covers.
    covered: AtomicU64,
}

impl ReleaseFence {
    /// Notes a debt and gives its number. Called under the state lock, the same one that ends a lease, so no input is admitted
    /// in between.
    pub(super) fn owe(&self) -> u64 {
        self.asked.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The number of the last debt.
    pub(super) fn asked(&self) -> u64 {
        self.asked.load(Ordering::SeqCst)
    }

    pub(super) fn is_owed(&self) -> bool {
        self.covered.load(Ordering::SeqCst) < self.asked()
    }

    /// Lifts the finger for the debt of this number. Does nothing when a release that started after it was noted covers it.
    pub(super) async fn settle(
        self: &Arc<Self>,
        driver: Arc<dyn PhoneDriver>,
        device_id: &str,
        debt: u64,
    ) -> Result<(), PhoneError> {
        self.run(driver, device_id, debt, true).await
    }

    /// [Self::settle] for control that is given back. The phone may stay awake for whoever is next.
    pub(super) async fn settle_and_keep_awake(
        self: &Arc<Self>,
        driver: Arc<dyn PhoneDriver>,
        device_id: &str,
        debt: u64,
    ) -> Result<(), PhoneError> {
        self.run(driver, device_id, debt, false).await
    }

    /// The release has a task of its own. A caller that stops waiting does not take back what is on its way to the phone, so
    /// the turn ends with the release and not with the caller.
    async fn run(
        self: &Arc<Self>,
        driver: Arc<dyn PhoneDriver>,
        device_id: &str,
        debt: u64,
        end_keep_awake: bool,
    ) -> Result<(), PhoneError> {
        let fence = Arc::clone(self);
        let device_id = device_id.to_owned();
        let release = tokio::spawn(async move {
            let _turn = fence.turn.lock().await;
            if fence.covered.load(Ordering::SeqCst) >= debt {
                return Ok(());
            }
            let asked = fence.asked();
            let lift = async {
                if end_keep_awake {
                    driver.release_hid(&device_id).await
                } else {
                    let lifted = driver.release_hid_with_options(&device_id, false);
                    lifted.await.map(|_| ())
                }
            };
            let released = tokio::time::timeout(RELEASE_TIMEOUT, lift)
                .await
                .unwrap_or_else(|_| Err(PhoneError::Transport("release timed out".to_owned())));
            // A driver without a release holds no finger down.
            if matches!(released, Ok(()) | Err(PhoneError::Unimplemented(_))) {
                fence.covered.fetch_max(asked, Ordering::SeqCst);
            }
            released
        });
        release
            .await
            .unwrap_or_else(|_| Err(PhoneError::Transport("the release was cut off".to_owned())))
    }
}

impl CommandEngine {
    /// Lifts the finger when a release is owed. False when that failed.
    pub(super) async fn settle_release(&self, device_id: &str) -> bool {
        let (driver, release, debt) = {
            let state = self.state.lock().await;
            match state.sessions.get(device_id) {
                Some(s) if s.release.is_owed() => (
                    Arc::clone(&s.driver),
                    Arc::clone(&s.release),
                    s.release.asked(),
                ),
                _ => return true,
            }
        };
        match release.settle(driver, device_id, debt).await {
            Ok(()) | Err(PhoneError::Unimplemented(_)) => true,
            Err(err) if execution::release_never_left(&err) => false,
            Err(_) => {
                self.record_release_taint(device_id, 0).await;
                false
            }
        }
    }

    /// [Self::settle_release] for an input that is about to be admitted, until nothing is owed. Input that is refused anyway
    /// does not try.
    pub(super) async fn settle_release_before_input(&self, device_id: &str) {
        loop {
            let runs = {
                let state = self.state.lock().await;
                !state.emergency_stopped
                    && state.locks.get(device_id).is_some_and(|l| !l.paused)
                    && state.sessions.get(device_id).is_some_and(|s| {
                        s.release.is_owed() && !s.emergency_stopped && !s.taint.is_tainted()
                    })
            };
            if !runs || !self.settle_release(device_id).await {
                return;
            }
        }
    }
}
