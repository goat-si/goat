//! Demand-armed background timers (Perf-R7, Perf-R8): a periodic task that runs only while it has
//! work and otherwise sleeps until an event wakes it, so an idle host never wakes for it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// One demand-armed timer: the wake its events send and the passes it ran (tests count them to
/// prove an idle host never runs it).
#[derive(Debug, Default)]
pub struct ArmedTimer {
    wake: Notify,
    passes: AtomicU64,
}

impl ArmedTimer {
    /// Something that may give the timer work happened. A wake sent while it is not waiting is
    /// kept for its next wait, so none is lost.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Waits for [Self::wake].
    pub async fn woken(&self) {
        self.wake.notified().await;
    }

    /// Counts one pass.
    pub fn pass(&self) {
        self.passes.fetch_add(1, Ordering::Relaxed);
    }

    /// Passes run so far.
    pub fn passes(&self) -> u64 {
        self.passes.load(Ordering::Relaxed)
    }

    /// Runs `sweep` one `every` after each moment `armed` says there is work; with none it waits
    /// for [Self::wake] and asks again.
    pub async fn run(
        &self,
        every: Duration,
        mut armed: impl FnMut() -> bool,
        mut sweep: impl FnMut(),
    ) {
        loop {
            if !armed() {
                self.woken().await;
                continue;
            }
            tokio::time::sleep(every).await;
            self.pass();
            sweep();
        }
    }
}

/// The next deadline of a timer that ticks every `every` while `armed`: the one already set, or
/// a new one; None while it has no work.
pub fn rearm(at: Option<Instant>, armed: bool, every: Duration) -> Option<Instant> {
    armed.then(|| at.unwrap_or_else(|| Instant::now() + every))
}

/// Sleeps until an armed deadline; an unarmed one never fires (its select arm is also disabled).
pub async fn sleep_until_armed(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Whether a budget sweep has work: `entries` are `(bytes, hot, viewed)`; idle (not hot) entries
/// are over `budget` already, or would be once the viewers of viewed hot ones leave (with no hook).
pub fn over_budget_once_viewers_leave(
    entries: impl IntoIterator<Item = (u64, bool, bool)>,
    budget: u64,
) -> bool {
    let (mut idle, mut viewed) = (0u64, 0u64);
    for (bytes, hot, has_viewer) in entries {
        if !hot {
            idle += bytes;
        } else if has_viewer {
            viewed += bytes;
        }
    }
    idle > budget || (viewed > 0 && idle + viewed > budget)
}

/// Whether `dir` holds a file with extension `ext` (a missing or unreadable folder holds none).
pub fn dir_has_extension(dir: &std::path::Path, ext: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == ext))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unarmed_timer_sleeps_until_woken_and_runs_while_armed() {
        let timer = Arc::new(ArmedTimer::default());
        let work = Arc::new(AtomicBool::new(false));
        let sweeps = Arc::new(AtomicU64::new(0));
        let task = {
            let (timer, work, sweeps) = (timer.clone(), work.clone(), sweeps.clone());
            tokio::spawn(async move {
                timer
                    .run(
                        Duration::from_secs(30),
                        || work.load(Ordering::Relaxed),
                        || {
                            sweeps.fetch_add(1, Ordering::Relaxed);
                        },
                    )
                    .await;
            })
        };
        settle().await;
        for _ in 0..5 {
            tokio::time::advance(Duration::from_secs(30)).await;
            settle().await;
        }
        assert_eq!(timer.passes(), 0, "asleep without work");
        work.store(true, Ordering::Relaxed);
        timer.wake();
        settle().await;
        tokio::time::advance(Duration::from_secs(30)).await;
        settle().await;
        assert_eq!((timer.passes(), sweeps.load(Ordering::Relaxed)), (1, 1));
        work.store(false, Ordering::Relaxed);
        tokio::time::advance(Duration::from_secs(30)).await;
        settle().await;
        let settled = timer.passes();
        for _ in 0..5 {
            tokio::time::advance(Duration::from_secs(30)).await;
            settle().await;
        }
        assert_eq!(timer.passes(), settled, "asleep again");
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn rearm_keeps_a_set_deadline_and_drops_it_without_work() {
        let every = Duration::from_secs(5);
        let first = rearm(None, true, every).unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(rearm(Some(first), true, every), Some(first));
        assert_eq!(rearm(Some(first), false, every), None);
    }

    #[test]
    fn a_budget_sweep_has_work_while_viewers_could_leave_rings_over_it() {
        // (bytes, hot, viewed)
        assert!(!over_budget_once_viewers_leave(
            [(10, false, false), (10, true, false)],
            10
        ));
        assert!(over_budget_once_viewers_leave([(11, false, false)], 10));
        assert!(over_budget_once_viewers_leave(
            [(5, false, false), (6, true, true)],
            10
        ));
        assert!(!over_budget_once_viewers_leave(
            [(5, false, false), (5, true, true)],
            10
        ));
        assert!(
            !over_budget_once_viewers_leave([(20, true, false)], 10),
            "a run's end enforces it"
        );
    }

    #[test]
    fn dir_has_extension_reads_one_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!dir_has_extension(&dir.path().join("missing"), "json"));
        std::fs::write(dir.path().join("a.tmp"), "").unwrap();
        assert!(!dir_has_extension(dir.path(), "json"));
        std::fs::write(dir.path().join("b.json"), "{}").unwrap();
        assert!(dir_has_extension(dir.path(), "json"));
    }
}
