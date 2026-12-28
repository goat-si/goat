//! The log lines of launched threads, for the watchers that wake their launchers.
//!
//! A host keeps one watcher for every launch until its thread is deleted, thousands on a busy hub. The live channel of
//! a viewed thread allocates 1,024 slots at once (about 96 KiB) and carries streamed text too. A watcher needs only the
//! log lines, and reads the log itself after a lag, so its channel is small.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{LogLine, ThreadId};
use goat2_host_store::{StoreError, ThreadStore};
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

/// The lines after `after` that the watcher of `id` missed. A failed read is tried again after `backoff`: going on
/// without the lines would lose a run end. A damaged log stays damaged and that of a deleted thread is gone, so their
/// watchers get nothing here and go on with the lines still in `rx`.
pub async fn read_missed(
    store: &Arc<dyn ThreadStore>,
    id: &ThreadId,
    after: u64,
    rx: &broadcast::Receiver<Arc<LogLine>>,
    backoff: impl Fn(usize) -> Duration,
) -> Vec<LogLine> {
    let (store, thread) = (store.clone(), id.clone());
    let read = move || {
        store.read_after(&thread, after).map_err(|err| match err {
            // The store calls a thread it knows to be damaged missing too.
            StoreError::ThreadMissing(_) => store.card_checked(&thread).err().unwrap_or(err),
            err => err,
        })
    };
    retried(id, rx, backoff, read).await
}

/// [read_missed] over any `read`, which runs off the runtime. What comes meanwhile stays in `rx`.
async fn retried(
    id: &ThreadId,
    rx: &broadcast::Receiver<Arc<LogLine>>,
    backoff: impl Fn(usize) -> Duration,
    read: impl Fn() -> Result<Vec<LogLine>, StoreError> + Clone + Send + 'static,
) -> Vec<LogLine> {
    use StoreError as E;
    let mut attempt = 0;
    loop {
        match tokio::task::spawn_blocking(read.clone()).await {
            Ok(Ok(lines)) => return lines,
            Ok(Err(err @ (E::CorruptLog { .. } | E::UnsupportedEvent { .. } | E::Json(_)))) => {
                tracing::warn!(thread = %id, %err, "a launched thread's log is damaged: a wake may be missing");
                return Vec::new();
            }
            Ok(Err(E::Io(err))) if err.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!(thread = %id, %err, "a launched thread's log is gone: a wake may be missing");
                return Vec::new();
            }
            Ok(Err(err)) if attempt == 0 => {
                tracing::warn!(thread = %id, %err, "a launched thread's log could not be read, trying again");
            }
            Ok(Err(_)) => {}
            Err(err) => {
                tracing::warn!(thread = %id, %err, "the read of a launched thread's log stopped");
                return Vec::new();
            }
        }
        tokio::time::sleep(backoff(attempt)).await;
        if rx.is_closed() {
            return Vec::new();
        }
        attempt += 1;
    }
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
            0 | 1 => Err(StoreError::Locked),
            _ => Ok(lines(4..=5)),
        };
        let started = Instant::now();
        let got = retried(&id, &rx, backoff, read).await;
        assert_eq!((got.len(), started.elapsed().as_secs()), (2, 3));

        // The run end of a deletion is still there for the watcher.
        all.send(&id, &lines(9..=9));
        all.forget(&id);
        let gone = || Err(StoreError::ThreadMissing("a".into()));
        assert!(retried(&id, &rx, backoff, gone).await.is_empty());
        assert_eq!(rx.try_recv().unwrap().seq, 9);
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Closed);
    }

    /// The store finds the damage in a read of its own, or knew of it, or a read failed for another reason before.
    #[tokio::test]
    async fn a_damaged_log_does_not_silence_its_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = goat2_host_store::LaneAStore::open(dir.path()).unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(store);
        let created = serde_json::from_value(serde_json::json!({
            "kind": "user", "title": "Lane", "followUpMode": "steer",
            "engine": {
                "providerInstanceId": "codex", "modelSelection": { "instanceId": "codex", "model": "m" },
                "runtimeMode": "full-access", "cwd": "/tmp"
            }
        }));
        let id = ThreadId::new("a");
        store.create(&id, created.unwrap()).unwrap();
        let event = || LogEvent::GoalUpdated(GoalUpdated { goal: None });
        store.append(&id, vec![event()]).unwrap();
        let log = log_file(dir.path());
        let away = log.with_extension("away");

        let all = LaunchLines::default();
        let mut rx = all.watch(&id);
        all.send(&id, &lines(9..=9));
        let long = |_| Duration::from_secs(600);
        for state in ["gone", "found now", "known"] {
            match state {
                "gone" => std::fs::rename(&log, &away).unwrap(),
                "found now" => std::fs::write(&log, b"").unwrap(),
                _ => {
                    let read = store.read_after(&id, 0);
                    assert!(matches!(read, Err(StoreError::ThreadMissing(_))));
                }
            }
            let missed = read_missed(&store, &id, 0, &rx, long);
            let got = tokio::time::timeout(Duration::from_secs(10), missed).await;
            assert!(got.expect(state).is_empty());
        }

        let tries = std::sync::atomic::AtomicUsize::new(0);
        let (tries, known) = (Arc::new(tries), store.clone());
        let read = move || match tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => Err(StoreError::Locked),
            _ => Err(known.card_checked(&ThreadId::new("a")).unwrap_err()),
        };
        let got = retried(&id, &rx, |_| Duration::from_millis(1), read).await;
        assert!(got.is_empty());
        assert_eq!(rx.try_recv().unwrap().seq, 9);
    }

    fn log_file(dir: &std::path::Path) -> std::path::PathBuf {
        let mut dirs = vec![dir.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.ends_with("goat.jsonl") {
                    return path;
                }
            }
        }
        panic!("no log");
    }
}
