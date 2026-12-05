use std::time::Duration;
use tokio::time::Instant;

pub(super) struct Schedule {
    deadline: Instant,
    grid: Instant,
    interval: Duration,
    fixed: Option<Duration>,
}

impl Schedule {
    pub(super) fn new(now: Instant, fixed: Option<Duration>) -> Self {
        Self {
            deadline: now,
            grid: now,
            interval: fixed.unwrap_or(Duration::from_secs(30)),
            fixed,
        }
    }
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }
    pub(super) fn interval(&self) -> Duration {
        self.interval
    }
    pub(super) fn sampled(
        &mut self,
        now: Instant,
        active: bool,
        pressure: bool,
        battery: Option<bool>,
    ) {
        self.interval = self.fixed.unwrap_or_else(|| {
            Duration::from_secs(if active || pressure {
                30
            } else if battery == Some(true) {
                300
            } else {
                120
            })
        });
        let nominal = now + self.interval;
        // Idle maintenance can share this five-second monotonic grid with later probes.
        // Fast pressure checks and explicit intervals retain exact deadlines.
        self.deadline = if self.fixed.is_none() && !active && !pressure {
            let elapsed = nominal.duration_since(self.grid);
            let quantum = Duration::from_secs(5).as_nanos();
            let remainder = elapsed.as_nanos() % quantum;
            nominal
                + Duration::from_nanos(if remainder == 0 {
                    0
                } else {
                    (quantum - remainder) as u64
                })
        } else {
            nominal
        };
    }
    pub(super) fn hint(&mut self, now: Instant, active: bool) {
        if self.fixed.is_none() && active {
            self.deadline = self.deadline.min(now);
        }
    }
    pub(super) fn defer(&mut self, now: Instant) {
        self.deadline = now + self.interval;
    }
}

pub(super) async fn read_once<T: Send + 'static>(
    stuck: &mut Option<tokio::task::JoinHandle<T>>,
    timeout: Duration,
    read: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    if stuck.as_ref().is_some_and(|read| !read.is_finished()) {
        return None;
    }
    let mut job = tokio::task::spawn_blocking(read);
    match tokio::time::timeout(timeout, &mut job).await {
        Ok(Ok(value)) => {
            *stuck = None;
            Some(value)
        }
        Ok(Err(_)) => {
            *stuck = None;
            None
        }
        Err(_) => {
            *stuck = Some(job);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn adaptive_schedule_transitions_and_coalesces_hints() {
        let start = tokio::time::Instant::now();
        let mut s = Schedule::new(start, None);
        assert_eq!(s.deadline(), start);
        s.sampled(start, false, false, Some(true));
        assert_eq!(s.interval(), Duration::from_secs(300));
        s.hint(start + Duration::from_secs(10), true);
        s.hint(start + Duration::from_secs(11), true);
        assert_eq!(s.deadline(), start + Duration::from_secs(10));
        s.sampled(start + Duration::from_secs(10), true, false, Some(true));
        assert_eq!(s.interval(), Duration::from_secs(30));
        s.sampled(start + Duration::from_secs(500), false, true, Some(false));
        assert_eq!(s.deadline(), start + Duration::from_secs(530));
        s.sampled(start + Duration::from_secs(530), false, false, Some(false));
        assert_eq!(s.interval(), Duration::from_secs(120));
    }

    #[test]
    fn idle_ticks_use_bounded_grid_and_fast_ticks_do_not() {
        let start = tokio::time::Instant::now();
        let mut s = Schedule::new(start, None);
        s.sampled(start + Duration::from_secs(1), false, false, None);
        assert_eq!(s.deadline(), start + Duration::from_secs(125));
        s.sampled(start + Duration::from_secs(1), false, true, None);
        assert_eq!(s.deadline(), start + Duration::from_secs(31));
    }

    #[tokio::test]
    async fn stuck_read_blocks_another_until_it_finishes() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut stuck;
        let calls_first = calls.clone();
        stuck = Some(tokio::task::spawn_blocking(move || {
            calls_first.fetch_add(1, Ordering::SeqCst);
            let _ = ready_tx.send(());
            release_rx.recv().unwrap();
            1
        }));
        ready_rx.await.unwrap();
        let calls_second = calls.clone();
        assert_eq!(
            read_once(&mut stuck, Duration::from_secs(1), move || {
                calls_second.fetch_add(1, Ordering::SeqCst);
                2
            })
            .await,
            None
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        release_tx.send(()).unwrap();
        stuck.take().unwrap().await.unwrap();
        assert_eq!(
            read_once(&mut stuck, Duration::from_secs(1), || 3).await,
            Some(3)
        );
    }

    #[test]
    fn explicit_interval_is_preserved() {
        let now = tokio::time::Instant::now();
        let mut s = Schedule::new(now, Some(Duration::from_secs(7)));
        s.sampled(now, false, false, Some(true));
        assert_eq!(s.interval(), Duration::from_secs(7));
        s.hint(now + Duration::from_secs(1), true);
        assert_eq!(s.deadline(), now + Duration::from_secs(7));
    }
}
