//! The host's startup barrier (Part 4 P4-B): the server answers on its listener (`ListenerReady`)
//! before restart recovery ends, and writes and run admission wait for `OperationalReady`.
//!
//! A barrier starts [StartupPhase::Operational], so a host that never recovers (most tests) is
//! never held. The server calls [StartupBarrier::begin] right after it opens the host, handing over
//! a guard (the scheduler's admission hold) that stays held while recovery runs:
//! [StartupBarrier::open] drops it and lets every waiter on, [StartupBarrier::fail] keeps it for
//! the life of the host. Failing closed means a queued run never starts and a write is refused
//! with the recovery error until the next host start; an interrupted turn is never lost or run
//! twice because of a recovery that did not finish.

use std::sync::Mutex;

use serde::Serialize;
use tokio::sync::watch;

/// Where the host is in its startup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum StartupPhase {
    /// Recovery runs: reads answer, writes wait, new runs are held.
    Recovering,
    /// Recovery finished: everything runs.
    Operational,
    /// Recovery failed: writes are refused with `error` and new runs stay held.
    Failed { error: String },
}

/// One host's barrier between `ListenerReady` and `OperationalReady`.
pub struct StartupBarrier {
    phase: watch::Sender<StartupPhase>,
    /// Held while recovering, dropped when the barrier opens, kept when it fails.
    hold: Mutex<Option<Box<dyn Send>>>,
}

impl Default for StartupBarrier {
    fn default() -> Self {
        Self {
            phase: watch::channel(StartupPhase::Operational).0,
            hold: Mutex::new(None),
        }
    }
}

impl std::fmt::Debug for StartupBarrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartupBarrier")
            .field("phase", &*self.phase.borrow())
            .finish_non_exhaustive()
    }
}

impl StartupBarrier {
    /// Recovery begins: `guard` is held until the barrier opens.
    pub fn begin(&self, guard: Box<dyn Send>) {
        *self.hold.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard);
        self.phase.send_replace(StartupPhase::Recovering);
    }

    /// Recovery finished: drop the guard and let waiters on. A barrier that failed stays failed.
    pub fn open(&self) {
        let opened = self.phase.send_if_modified(|phase| {
            let recovering = *phase == StartupPhase::Recovering;
            if recovering {
                *phase = StartupPhase::Operational;
            }
            recovering
        });
        if opened {
            drop(self.hold.lock().unwrap_or_else(|e| e.into_inner()).take());
        }
    }

    /// Recovery failed: keep the guard for good and refuse waiters with `error`.
    pub fn fail(&self, error: impl Into<String>) {
        let error = error.into();
        self.phase.send_if_modified(|phase| {
            let recovering = *phase == StartupPhase::Recovering;
            if recovering {
                *phase = StartupPhase::Failed { error };
            }
            recovering
        });
    }

    /// The phase now.
    pub fn phase(&self) -> StartupPhase {
        self.phase.borrow().clone()
    }

    /// How many callers wait in [StartupBarrier::wait_operational] now.
    pub fn waiting(&self) -> usize {
        self.phase.receiver_count()
    }

    /// Wait until recovery ends: Ok once operational, the recovery error once it failed.
    pub async fn wait_operational(&self) -> Result<(), String> {
        let mut phase = self.phase.subscribe();
        let ended = phase
            .wait_for(|phase| *phase != StartupPhase::Recovering)
            .await
            .map(|phase| phase.clone());
        match ended {
            Ok(StartupPhase::Operational) => Ok(()),
            Ok(StartupPhase::Failed { error }) => Err(error),
            // The sender lives as long as `self`: unreachable while borrowed.
            Ok(StartupPhase::Recovering) | Err(_) => Err("host stopped".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn a_new_barrier_is_operational_and_never_waits() {
        let barrier = StartupBarrier::default();
        assert_eq!(barrier.phase(), StartupPhase::Operational);
        assert_eq!(barrier.wait_operational().await, Ok(()));
    }

    #[tokio::test]
    async fn waiters_wait_while_recovering_and_go_on_when_it_opens() {
        let barrier = Arc::new(StartupBarrier::default());
        let dropped = Arc::new(AtomicBool::new(false));
        barrier.begin(Box::new(Flag(dropped.clone())));
        let waiter = tokio::spawn({
            let barrier = barrier.clone();
            async move { barrier.wait_operational().await }
        });
        while barrier.waiting() == 0 {
            tokio::task::yield_now().await;
        }
        assert!(!waiter.is_finished(), "a write waits while recovering");
        assert!(
            !dropped.load(Ordering::SeqCst),
            "the guard is held while recovering"
        );
        barrier.open();
        assert_eq!(waiter.await.unwrap(), Ok(()));
        assert!(dropped.load(Ordering::SeqCst), "opening drops the guard");
        assert_eq!(barrier.phase(), StartupPhase::Operational);
    }

    #[tokio::test]
    async fn a_failed_recovery_keeps_the_guard_and_refuses_waiters() {
        let barrier = Arc::new(StartupBarrier::default());
        let dropped = Arc::new(AtomicBool::new(false));
        barrier.begin(Box::new(Flag(dropped.clone())));
        let waiter = tokio::spawn({
            let barrier = barrier.clone();
            async move { barrier.wait_operational().await }
        });
        barrier.fail("settle: disk full");
        assert_eq!(waiter.await.unwrap(), Err("settle: disk full".to_owned()));
        // Opening after a failure changes nothing: the host stays closed until it restarts.
        barrier.open();
        assert!(
            !dropped.load(Ordering::SeqCst),
            "a failed recovery never releases the guard"
        );
        assert_eq!(
            barrier.wait_operational().await,
            Err("settle: disk full".to_owned())
        );
        assert_eq!(
            serde_json::to_value(barrier.phase()).unwrap(),
            serde_json::json!({ "phase": "failed", "error": "settle: disk full" })
        );
    }
}
