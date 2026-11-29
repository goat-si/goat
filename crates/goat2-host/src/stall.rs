//! Stall recorder (PRD runtime.md): `<dataDir>/logs/stalls.ndjson`, on from the first start.
//!
//! Two sources: a ticker that measures how late the async runtime wakes it (event-loop stalls),
//! and [StallRecorder::time] around actor message handlers (blocking handlers). The total stalled
//! time is also kept in memory so UI connections can leave host stalls out of "silent" checks.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::util::now_rfc3339;

/// A tick later than this is recorded.
pub const STALL_THRESHOLD: Duration = Duration::from_millis(100);
const TICK: Duration = Duration::from_millis(50);
const KEEP: usize = 1024;
/// `stalls.ndjson` is rotated before it would pass this size, keeping one older file
/// (`stalls.ndjson.1`): 16 MiB, plus 2 MiB of Codex diagnostics, is all the host writes to
/// `<dataDir>/logs` itself. With the desktop app's caps (`desktop.log` 20 MiB, the captured
/// `host.log` 50 MiB, lane G) the folder stays under 88 MiB, inside the owner's 100 MB.
pub const LOG_MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct StallRecorder {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    /// (when, ms, from the event-loop ticker).
    recent: Mutex<VecDeque<(Instant, u64, bool)>>,
    max_bytes: u64,
    /// The open log and how many bytes it holds.
    file: Mutex<Option<(fs::File, u64)>>,
}

impl StallRecorder {
    pub fn open(data_dir: &Path) -> std::io::Result<Self> {
        Self::open_capped(data_dir, LOG_MAX_BYTES)
    }

    /// [StallRecorder::open] with another rotation size (tests).
    pub fn open_capped(data_dir: &Path, max_bytes: u64) -> std::io::Result<Self> {
        let dir = data_dir.join("logs");
        fs::create_dir_all(&dir)?;
        let path = dir.join("stalls.ndjson");
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                recent: Mutex::new(VecDeque::new()),
                max_bytes,
                file: Mutex::new(Some((file, len))),
            }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Append one record `{at, kind, ms, ...fields}`.
    pub fn record(&self, kind: &str, ms: u64, fields: Value) {
        let mut line = json!({ "at": now_rfc3339(), "kind": kind, "ms": ms });
        if let (Some(obj), Value::Object(extra)) = (line.as_object_mut(), fields) {
            obj.extend(extra);
        }
        if ms > 0 {
            let mut recent = self.inner.recent.lock().expect("stall");
            recent.push_back((Instant::now(), ms, kind == "event_loop"));
            while recent.len() > KEEP {
                recent.pop_front();
            }
        }
        let mut slot = self.inner.file.lock().expect("stall");
        let Some((_, len)) = slot.as_ref() else {
            return;
        };
        let text = format!("{line}\n");
        let add = text.len() as u64;
        if add > self.inner.max_bytes {
            return; // never happens for a stall record; skip it rather than stop the log
        }
        // Room is made before the write, so neither file goes over the cap. A rotation that
        // fails stops the log; a reopen that fails stops it too (the open handle would point at
        // the older file).
        match crate::util::make_log_room(&self.inner.path, *len, add, self.inner.max_bytes) {
            Err(_) => {
                *slot = None;
                return;
            }
            Ok(true) => {
                *slot = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.inner.path)
                    .ok()
                    .map(|fresh| (fresh, 0));
            }
            Ok(false) => {}
        }
        if let Some((file, len)) = slot.as_mut()
            && file.write_all(text.as_bytes()).is_ok()
        {
            *len += add;
        }
    }

    /// A note without stall time (memory warnings, startup timings).
    pub fn note(&self, kind: &str, fields: Value) {
        self.record(kind, 0, fields);
    }

    /// Milliseconds of recorded stalls that ended after `since`.
    pub fn stalled_ms_since(&self, since: Instant) -> u64 {
        self.inner
            .recent
            .lock()
            .expect("stall")
            .iter()
            .filter(|(at, _, _)| *at >= since)
            .map(|(_, ms, _)| ms)
            .sum()
    }

    /// The longest event-loop stall (the ticker woke late: the runtime itself was blocked) that
    /// ended after `since`, in ms, 0 without one: host pressure's event-loop signal. Slow actor
    /// handlers are left out: they include time spent awaiting the engine (a slow start_turn),
    /// which blocks nothing (admission review P1).
    pub fn longest_event_loop_stall_ms_since(&self, since: Instant) -> u64 {
        self.inner
            .recent
            .lock()
            .expect("stall")
            .iter()
            .filter(|(at, _, event_loop)| *event_loop && *at >= since)
            .map(|(_, ms, _)| *ms)
            .max()
            .unwrap_or(0)
    }

    /// Time a synchronous section; record it when it takes longer than the threshold.
    pub fn time<T>(&self, kind: &str, fields: impl FnOnce() -> Value, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let out = f();
        let took = start.elapsed();
        if took >= STALL_THRESHOLD {
            self.record(kind, took.as_millis() as u64, fields());
        }
        out
    }

    /// Spawn the event-loop ticker on the current runtime.
    pub fn spawn_ticker(&self) -> tokio::task::JoinHandle<()> {
        let rec = self.clone();
        tokio::spawn(async move {
            let mut expected = Instant::now() + TICK;
            loop {
                tokio::time::sleep_until(expected.into()).await;
                let now = Instant::now();
                let late = now.saturating_duration_since(expected);
                if late >= STALL_THRESHOLD {
                    rec.record("event_loop", late.as_millis() as u64, json!({}));
                }
                expected = now + TICK;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_rotates_and_keeps_one_older_file() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open_capped(dir.path(), 1000).unwrap();
        for i in 0..200 {
            rec.record("actor", 150, json!({ "n": i }));
        }
        let logs = dir.path().join("logs");
        let current = fs::metadata(logs.join("stalls.ndjson")).unwrap().len();
        let older = fs::metadata(logs.join("stalls.ndjson.1")).unwrap().len();
        // Room is made before each write: neither file ever passes the cap.
        assert!(current <= 1000, "{current}");
        assert!(older <= 1000, "{older}");
        assert_eq!(fs::read_dir(&logs).unwrap().count(), 2);
    }

    #[test]
    fn an_oversized_log_from_before_is_dropped_and_a_failed_rotation_stops_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("stalls.ndjson"), "x".repeat(5000)).unwrap();
        fs::write(logs.join("stalls.ndjson.1"), "y".repeat(5000)).unwrap();
        let rec = StallRecorder::open_capped(dir.path(), 1000).unwrap();
        rec.record("actor", 150, json!({ "n": 1 }));
        let current = fs::read_to_string(logs.join("stalls.ndjson")).unwrap();
        assert!(
            current.starts_with('{') && current.len() < 1000,
            "{current}"
        );
        assert!(
            !logs.join("stalls.ndjson.1").exists(),
            "oversized older file removed"
        );

        // The older path is a non-empty folder: the rotation fails, so the log stops instead
        // of growing past the cap.
        fs::create_dir_all(logs.join("stalls.ndjson.1").join("keep")).unwrap();
        for i in 0..200 {
            rec.record("actor", 150, json!({ "n": i }));
        }
        let len = fs::metadata(logs.join("stalls.ndjson")).unwrap().len();
        assert!(len <= 1000, "{len}");
        let stopped = len;
        rec.record("actor", 150, json!({ "n": "after" }));
        assert_eq!(
            fs::metadata(logs.join("stalls.ndjson")).unwrap().len(),
            stopped
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ticker_records_a_blocked_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let start = Instant::now();
        let ticker = rec.spawn_ticker();
        tokio::time::sleep(Duration::from_millis(80)).await;
        // Block the only runtime thread.
        std::thread::sleep(Duration::from_millis(300));
        tokio::time::sleep(Duration::from_millis(120)).await;
        ticker.abort();
        let text = fs::read_to_string(rec.path()).unwrap();
        let line: Value = serde_json::from_str(text.lines().next().expect("a stall line")).unwrap();
        assert_eq!(line["kind"], "event_loop");
        assert!(line["ms"].as_u64().unwrap() >= 150, "{line}");
        assert!(rec.stalled_ms_since(start) >= 150);
    }

    #[test]
    fn only_event_loop_stalls_count_for_host_pressure() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let start = Instant::now();
        // An actor handler that awaited a 16 s engine start blocked nothing.
        rec.record("actor", 16_000, json!({"msg": "started"}));
        assert_eq!(rec.longest_event_loop_stall_ms_since(start), 0);
        rec.record("event_loop", 250, json!({}));
        assert_eq!(rec.longest_event_loop_stall_ms_since(start), 250);
    }

    #[test]
    fn time_records_slow_sections_only() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        rec.time("handler", || json!({"msg": "fast"}), || ());
        rec.time(
            "handler",
            || json!({"msg": "slow"}),
            || std::thread::sleep(Duration::from_millis(120)),
        );
        let text = fs::read_to_string(rec.path()).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("\"slow\""));
    }
}
