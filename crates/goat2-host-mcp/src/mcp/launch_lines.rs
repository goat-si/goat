//! The log lines of launched threads, for the watchers that wake their launchers.
//!
//! A host keeps one watcher for every launch until its thread is deleted, thousands on a busy hub. The live channel of
//! a viewed thread allocates 1,024 slots at once (about 96 KiB) and carries streamed text too. A watcher needs only the
//! log lines, and reads the log itself after a lag, so its channel is small.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{LogLine, ThreadId};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::time::{Duration, Instant, timeout_at};

/// Lines a watcher may fall behind by before it reads them from the log.
const SLOTS: usize = 32;
/// Watched threads before the first look for channels nobody reads.
const CLEAN_FROM: usize = 64;

#[derive(Default)]
struct Channels {
    by_thread: HashMap<ThreadId, broadcast::Sender<Arc<LogLine>>>,
    /// The number of channels at which [LaunchLines::watch] next drops those nobody reads.
    clean_at: usize,
}

#[derive(Default)]
pub struct LaunchLines(Mutex<Channels>);

impl LaunchLines {
    fn lock(&self) -> MutexGuard<'_, Channels> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Every line of `id` sent from now on. Subscribe before reading the log's end, so no line is missed.
    pub fn watch(&self, id: &ThreadId) -> broadcast::Receiver<Arc<LogLine>> {
        let mut channels = self.lock();
        if channels.by_thread.len() >= channels.clean_at.max(CLEAN_FROM) {
            channels.by_thread.retain(|_, tx| tx.receiver_count() > 0);
            channels.clean_at = channels.by_thread.len() * 2;
        }
        let tx = channels.by_thread.entry(id.clone());
        tx.or_insert_with(|| broadcast::channel(SLOTS).0)
            .subscribe()
    }

    /// Hands `lines`, just appended to `id`, to its watchers.
    pub fn send(&self, id: &ThreadId, lines: &[LogLine]) {
        let mut channels = self.lock();
        let Some(tx) = channels.by_thread.get(id) else {
            return;
        };
        let read = |line: &LogLine| tx.send(Arc::new(line.clone())).is_ok();
        if !lines.iter().all(read) {
            channels.by_thread.remove(id);
        }
    }

    /// The thread was deleted: its watchers end.
    pub fn forget(&self, id: &ThreadId) {
        self.lock().by_thread.remove(id);
    }
}

/// Waits until `at`. What comes meanwhile is in the log. False: the thread was deleted.
pub async fn pause_until(at: Instant, rx: &mut broadcast::Receiver<Arc<LogLine>>) -> bool {
    loop {
        match timeout_at(at, rx.recv()).await {
            Err(_) => return true,
            Ok(Err(RecvError::Closed)) => return false,
            Ok(_) => {}
        }
    }
}

/// The lines a watcher missed, from `read` off the runtime. A failed read is tried again after `backoff`: going on
/// without the lines would lose a run end. None: the thread was deleted.
pub async fn read_missed<E: Send + 'static>(
    rx: &mut broadcast::Receiver<Arc<LogLine>>,
    backoff: impl Fn(usize) -> Duration,
    read: impl Fn() -> Result<Vec<LogLine>, E> + Clone + Send + 'static,
) -> Option<Vec<LogLine>> {
    for attempt in 0.. {
        if let Ok(Ok(lines)) = tokio::task::spawn_blocking(read.clone()).await {
            return Some(lines);
        }
        if !pause_until(Instant::now() + backoff(attempt), rx).await {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{GoalUpdated, LogEvent};
    use tokio::sync::broadcast::error::TryRecvError;

    fn lines(seqs: std::ops::RangeInclusive<u64>) -> Vec<LogLine> {
        let event = || LogEvent::GoalUpdated(GoalUpdated { goal: None });
        seqs.map(|seq| LogLine::new(seq, "2026-12-28T00:00:00Z", event()))
            .collect()
    }

    #[test]
    fn a_watcher_gets_the_lines_of_its_thread_in_order() {
        let all = LaunchLines::default();
        let (a, b) = (ThreadId::new("a"), ThreadId::new("b"));
        let mut rx = all.watch(&a);
        all.send(&b, &lines(1..=1));
        all.send(&a, &lines(7..=9));
        let got: Vec<u64> = std::iter::from_fn(|| rx.try_recv().ok().map(|l| l.seq)).collect();
        assert_eq!(got, [7, 8, 9]);
        assert!(!all.lock().by_thread.contains_key(&b));
    }

    #[test]
    fn a_burst_over_the_slots_is_reported_as_a_lag() {
        let all = LaunchLines::default();
        let id = ThreadId::new("a");
        let mut rx = all.watch(&id);
        all.send(&id, &lines(1..=SLOTS as u64 + 3));
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Lagged(3));
    }

    #[test]
    fn channels_end_with_their_thread_and_go_with_their_last_watcher() {
        let all = LaunchLines::default();
        let id = ThreadId::new("a");
        let mut rx = all.watch(&id);
        all.forget(&id);
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Closed);

        drop(all.watch(&id));
        all.send(&id, &lines(1..=1));
        assert!(all.lock().by_thread.is_empty());

        let kept = all.watch(&id);
        for n in 0..1000 {
            drop(all.watch(&ThreadId::new(format!("t{n}"))));
        }
        assert!(all.lock().by_thread.len() <= CLEAN_FROM + 1);
        assert_eq!(kept.len(), 0);
        assert!(all.lock().by_thread.contains_key(&id));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_read_is_tried_again_until_the_thread_is_deleted() {
        let all = LaunchLines::default();
        let id = ThreadId::new("a");
        let mut rx = all.watch(&id);
        let backoff = |attempt| Duration::from_secs(1u64 << attempt);
        let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = tries.clone();
        let read = move || match count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 | 1 => Err("busy"),
            _ => Ok(lines(4..=5)),
        };
        let started = Instant::now();
        let got = read_missed(&mut rx, backoff, read).await.unwrap();
        assert_eq!((got.len(), started.elapsed().as_secs()), (2, 3));

        all.forget(&id);
        assert!(
            read_missed(&mut rx, backoff, || Err("gone"))
                .await
                .is_none()
        );
    }
}
