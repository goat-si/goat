use std::time::Duration;
use tokio::time::Instant;

pub(super) struct Schedule {
    deadline: Instant,
    grid: Instant,
    interval: Duration,
    fixed: Option<Duration>,
}

impl Schedule {
    pub(super) fn sampled_with_coverage(
        &mut self,
        now: Instant,
        active: bool,
        pressure: bool,
        battery: Option<bool>,
        coverage: bool,
    ) {
        self.sampled(now, active, pressure || !coverage, battery);
    }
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
        if self.fixed.is_some() {
            let next = self.deadline + self.interval;
            self.deadline = if next >= now {
                next
            } else {
                now + self.interval
            };
            return;
        }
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
    pub(super) fn event(&mut self, deadline: Instant) {
        self.deadline = self.deadline.min(deadline);
    }
    pub(super) fn cap_hard_hold(&mut self, now: Instant) {
        self.interval = self.interval.min(Duration::from_secs(30));
        self.deadline = self.deadline.min(now + self.interval);
    }
    pub(super) fn defer(&mut self, now: Instant, hard_hold: bool) {
        self.deadline = now
            + if hard_hold {
                self.interval.min(Duration::from_secs(30))
            } else {
                self.interval
            };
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

/// Wait for a periodic deadline, activity, or an event. Event permits coalesce while a
/// previous timed-out blocking read finishes, before the caller starts a fresh read.
pub(super) async fn wait_for_sample<T>(
    schedule: &mut Schedule,
    active: &mut tokio::sync::watch::Receiver<usize>,
    was_active: &mut bool,
    events: &tokio::sync::Notify,
    adaptive: bool,
    last_start: Option<Instant>,
    stuck: &mut Option<tokio::task::JoinHandle<T>>,
) -> bool {
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(schedule.deadline()) => break,
            _ = events.notified() => {
                let now = Instant::now();
                let earliest = last_start.map_or(now, |start| start + Duration::from_secs(1));
                schedule.event(now.max(earliest));
            }
            changed = active.changed(), if adaptive => {
                if changed.is_err() { return false; }
                let now_active = *active.borrow_and_update() > 0;
                if now_active && !*was_active { schedule.hint(Instant::now(), true); }
                *was_active = now_active;
            }
        }
    }
    if let Some(job) = stuck.take() {
        let _ = job.await;
    }
    tokio::select! { biased; _ = events.notified() => {}, _ = std::future::ready(()) => {} }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn missing_or_lost_coverage_keeps_fast_cadence() {
        let now = Instant::now();
        let mut s = Schedule::new(now, None);
        s.sampled_with_coverage(now, false, false, Some(true), false);
        assert_eq!(s.interval(), Duration::from_secs(30));
        s.sampled_with_coverage(now, false, false, Some(true), true);
        assert_eq!(s.interval(), Duration::from_secs(300));
        s.sampled_with_coverage(now, false, false, None, true);
        assert_eq!(s.interval(), Duration::from_secs(120));
        s.sampled_with_coverage(now, false, false, Some(true), false);
        assert_eq!(s.interval(), Duration::from_secs(30));
    }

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

    #[test]
    fn fixed_cadence_uses_start_deadlines_and_skips_missed_ticks() {
        let now = Instant::now();
        let mut s = Schedule::new(now, Some(Duration::from_secs(30)));
        s.sampled(now + Duration::from_secs(8), false, false, None);
        assert_eq!(s.deadline(), now + Duration::from_secs(30));
        s.sampled(now + Duration::from_secs(70), false, false, None);
        assert_eq!(s.deadline(), now + Duration::from_secs(100));
    }

    #[tokio::test(start_paused = true)]
    async fn burst_during_stuck_read_requests_one_successor_then_periodic() {
        use std::sync::Arc;
        let now = Instant::now();
        let mut schedule = Schedule::new(now, None);
        schedule.sampled(now, false, false, None);
        let (_active_tx, mut active) = tokio::sync::watch::channel(0usize);
        let events = Arc::new(tokio::sync::Notify::new());
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let mut stuck = Some(tokio::spawn(async move {
            let _ = gate.await;
        }));
        for _ in 0..20 {
            events.notify_one();
        }
        let signal = events.clone();
        let task = tokio::spawn(async move {
            let mut was_active = false;
            assert!(
                wait_for_sample(
                    &mut schedule,
                    &mut active,
                    &mut was_active,
                    &signal,
                    true,
                    Some(now),
                    &mut stuck
                )
                .await
            );
            schedule.sampled(Instant::now(), false, false, None);
            (schedule, active, was_active, stuck)
        });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        for _ in 0..20 {
            events.notify_one();
        }
        assert!(!task.is_finished());
        release.send(()).unwrap();
        let (mut schedule, mut active, mut was_active, mut stuck) = task.await.unwrap();
        let next = schedule.deadline();
        assert!(next > Instant::now());
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                wait_for_sample(
                    &mut schedule,
                    &mut active,
                    &mut was_active,
                    &events,
                    true,
                    Some(Instant::now()),
                    &mut stuck
                )
            )
            .await
            .is_err()
        );
        tokio::time::advance(next.duration_since(Instant::now())).await;
        assert!(
            wait_for_sample(
                &mut schedule,
                &mut active,
                &mut was_active,
                &events,
                true,
                Some(now),
                &mut stuck
            )
            .await
        );
    }

    #[tokio::test(start_paused = true)]
    async fn closing_activity_source_stops_wait_without_spinning() {
        let mut schedule = Schedule::new(Instant::now(), None);
        schedule.sampled(Instant::now(), false, false, None);
        let (tx, mut active) = tokio::sync::watch::channel(0usize);
        drop(tx);
        let mut was_active = false;
        let mut stuck: Option<tokio::task::JoinHandle<()>> = None;
        assert!(
            !wait_for_sample(
                &mut schedule,
                &mut active,
                &mut was_active,
                &tokio::sync::Notify::new(),
                true,
                None,
                &mut stuck
            )
            .await
        );
    }
}
