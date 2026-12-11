//! Adaptive scans let idle hosts wake rarely while busy hosts react within one active
//! interval. Wake bursts coalesce into the next pass (Perf-R5,
//! docs/design/devlog/2026-12-11-perf-r5-mcp-lazy-scan-loop.md).
//!
//! Passes are never closer than [ScanCadence::active]. While active, wakes are not awaited, so any
//! burst lands in the pass already scheduled. After [ScanCadence::idle_streak] passes in a row that
//! found nothing, the loop waits [ScanCadence::idle], and a wake cuts that wait at once.

use std::{sync::Arc, time::Duration};
use tokio::{sync::Notify, time::Instant};

/// Default spacing of passes while the scanned work is busy.
pub const ACTIVE_INTERVAL: Duration = Duration::from_secs(1);
/// Default spacing of passes once the loop is idle.
pub const IDLE_INTERVAL: Duration = Duration::from_secs(30);
/// Default number of consecutive passes that found nothing before the loop is idle.
pub const IDLE_STREAK_THRESHOLD: u32 = 2;

/// A loop's two cadences; each site picks its own (the defaults are the constants above).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanCadence {
    pub active: Duration,
    pub idle: Duration,
    pub idle_streak: u32,
}

impl Default for ScanCadence {
    fn default() -> Self {
        Self {
            active: ACTIVE_INTERVAL,
            idle: IDLE_INTERVAL,
            idle_streak: IDLE_STREAK_THRESHOLD,
        }
    }
}

/// One adaptive loop: call [AdaptiveScanLoop::next_pass], run the pass, then [AdaptiveScanLoop::record].
pub struct AdaptiveScanLoop {
    cadence: ScanCadence,
    wake: Arc<Notify>,
    streak: u32,
    due: Instant,
    last_pass: Option<Instant>,
}

impl AdaptiveScanLoop {
    /// The first pass runs at once.
    pub fn new(cadence: ScanCadence, wake: Arc<Notify>) -> Self {
        Self {
            cadence,
            wake,
            streak: 0,
            due: Instant::now(),
            last_pass: None,
        }
    }

    pub fn with_first_pass_after(mut self, delay: Duration) -> Self {
        self.due = Instant::now() + delay;
        self
    }

    pub fn waker(&self) -> Arc<Notify> {
        self.wake.clone()
    }
    pub fn is_idle(&self) -> bool {
        self.streak >= self.cadence.idle_streak.max(1)
    }
    pub fn interval(&self) -> Duration {
        if self.is_idle() {
            self.cadence.idle
        } else {
            self.cadence.active
        }
    }

    /// Waits until the next pass is due. Cancel-safe: state changes only once it returns.
    pub async fn next_pass(&mut self) {
        if self.is_idle() {
            if let Some(last) = self.last_pass {
                tokio::time::sleep_until(last + self.cadence.active).await;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(self.due) => {},
                _ = self.wake.notified() => {},
            }
        } else {
            let due = self
                .last_pass
                .map_or(self.due, |last| self.due.max(last + self.cadence.active));
            tokio::time::sleep_until(due).await;
        }
        // This pass covers any permit that arrived before it started.
        tokio::select! {
            biased;
            _ = self.wake.notified() => {},
            _ = std::future::ready(()) => {},
        }
        let now = Instant::now();
        self.last_pass = Some(now);
        self.due = now + self.interval();
    }

    /// Records whether the pass just run found work; that sets the cadence of the next wait.
    pub fn record(&mut self, busy: bool) {
        self.streak = if busy {
            0
        } else {
            self.streak.saturating_add(1)
        };
        self.due = Instant::now() + self.interval();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Instant;

    fn scan() -> AdaptiveScanLoop {
        AdaptiveScanLoop::new(ScanCadence::default(), Arc::new(Notify::new()))
    }

    #[tokio::test(start_paused = true)]
    async fn active_bursts_coalesce() {
        let mut scan = scan();
        scan.next_pass().await;
        let start = Instant::now();
        for pass in 1..=5 {
            for _ in 0..100 {
                scan.waker().notify_one();
            }
            scan.next_pass().await;
            assert_eq!(start.elapsed(), ACTIVE_INTERVAL * pass);
            scan.record(true);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_after_two_empty_passes_and_busy_resets() {
        let mut scan = scan();
        scan.next_pass().await;
        scan.record(false);
        let start = Instant::now();
        scan.next_pass().await;
        assert_eq!(start.elapsed(), ACTIVE_INTERVAL);
        scan.record(false);
        let start = Instant::now();
        scan.next_pass().await;
        assert_eq!(start.elapsed(), IDLE_INTERVAL);
        scan.record(true);
        let start = Instant::now();
        scan.next_pass().await;
        assert_eq!(start.elapsed(), ACTIVE_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn wake_shortens_idle_wait() {
        let mut scan = scan();
        scan.next_pass().await;
        scan.record(false);
        scan.next_pass().await;
        scan.record(false);
        let wake = scan.waker();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            wake.notify_one();
        });
        let start = Instant::now();
        scan.next_pass().await;
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_keeps_due_time() {
        let mut scan = scan();
        scan.next_pass().await;
        scan.record(false);
        tokio::select! {
            _ = scan.next_pass() => panic!("early pass"),
            _ = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
        let start = Instant::now();
        scan.next_pass().await;
        assert_eq!(start.elapsed(), Duration::from_millis(600));
    }
}
