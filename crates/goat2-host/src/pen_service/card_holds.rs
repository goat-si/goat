//! The remote card-hold reconcile of one Pen service run (Perf-R7,
//! docs/design/devlog/2026-12-12-perf-r7-host-idle-timers.md).

use std::sync::Arc;
use std::time::Duration;

use goat2_host_kit::scan_loop::{AdaptiveScanLoop, ScanCadence};
use tokio::sync::{Notify, watch};

/// Remote card holds are reconciled at most this often after binding changes.
pub(super) const CARD_HOLDS_MIN_SPACING: Duration = Duration::from_secs(60);
/// With no binding change, how often remote card holds are reconciled so seven-day holds expire.
pub(super) const CARD_HOLDS_EXPIRY_CHECK: Duration = Duration::from_secs(60 * 60);

/// Reconciles when a TOFU binding arrives after the first snapshot (at most once per
/// [CARD_HOLDS_MIN_SPACING]) and every [CARD_HOLDS_EXPIRY_CHECK] otherwise, so seven-day holds
/// still expire on a host that stays running. The caller ran the first reconcile.
pub(super) async fn card_holds_loop(mut bindings: watch::Receiver<u64>, reconcile: impl Fn()) {
    let cadence = ScanCadence {
        active: CARD_HOLDS_MIN_SPACING,
        idle: CARD_HOLDS_EXPIRY_CHECK,
        idle_streak: 1,
    };
    let mut scan = AdaptiveScanLoop::new(cadence, Arc::new(Notify::new()));
    // The caller's reconcile was the first pass: wait idle from here.
    scan.record(false);
    let mut bindings_open = true;
    loop {
        tokio::select! {
            () = scan.next_pass() => {
                reconcile();
                scan.record(false);
            }
            res = bindings.changed(), if bindings_open => {
                bindings_open = res.is_ok();
                if bindings_open {
                    scan.waker().notify_one();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn card_holds_reconcile_on_binding_changes_and_hourly_instead_of_every_minute() {
        let (bindings, rx) = watch::channel(0u64);
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        let task = tokio::spawn(card_holds_loop(rx, move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        // Before Perf-R7 a fixed minute timer reconciled 120 times in two quiet hours.
        tokio::time::sleep(Duration::from_secs(2 * 3600 + 300)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 2, "two hourly expiry checks");

        // A binding arrives: reconcile at once.
        bindings.send_modify(|n| *n += 1);
        settle().await;
        assert_eq!(runs.load(Ordering::SeqCst), 3);

        // Another one 10 s later is coalesced to one minute after the last pass.
        tokio::time::sleep(Duration::from_secs(10)).await;
        bindings.send_modify(|n| *n += 1);
        settle().await;
        assert_eq!(runs.load(Ordering::SeqCst), 3);
        tokio::time::sleep(Duration::from_secs(50)).await;
        settle().await;
        assert_eq!(runs.load(Ordering::SeqCst), 4);
        task.abort();
    }
}
