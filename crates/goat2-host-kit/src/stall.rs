//! Stall recorder (PRD runtime.md): `<dataDir>/logs/stalls.ndjson`, on from the first start.
//!
//! Two sources: a ticker that measures how late the async runtime wakes it (event-loop stalls)
//! while the host has runs, and [StallRecorder::time] around actor message handlers (blocking
//! handlers). The total stalled time is also kept in memory so UI connections can leave host
//! stalls out of "silent" checks.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// System 1m/5m/15m load averages (rounded to 2 decimal places), or `None` when unavailable.
pub fn system_load_avg() -> Option<[f64; 3]> {
    #[cfg(unix)]
    {
        let mut avg = [0.0f64; 3];
        // SAFETY: getloadavg writes at most 3 doubles into the array it is given.
        if unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) } < 3 {
            return None;
        }
        if avg.iter().all(|v| v.is_finite() && *v >= 0.0) {
            return Some(avg.map(|v| (v * 100.0).round() / 100.0));
        }
        None
    }
    #[cfg(not(unix))]
    {
        None
    }
}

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
    /// Ticker wake-ups so far ([StallRecorder::ticks]).
    ticks: AtomicU64,
    /// Commands in flight ([StallRecorder::busy]); the ticker also runs while this is above 0.
    busy: tokio::sync::watch::Sender<usize>,
}

/// One command in flight, from [StallRecorder::busy]; dropping it ends that command.
#[must_use = "the command counts as busy only while the guard lives"]
pub struct BusyGuard(tokio::sync::watch::Sender<usize>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n = n.saturating_sub(1));
    }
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
                ticks: AtomicU64::new(0),
                busy: tokio::sync::watch::channel(0).0,
            }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Append one record `{at, kind, ms, ...fields}`.
    pub fn record(&self, kind: &str, ms: u64, fields: Value) {
        let mut line = json!({ "at": now_rfc3339(), "kind": kind, "ms": ms });
        if let Some(obj) = line.as_object_mut() {
            if let Value::Object(extra) = fields {
                obj.extend(extra);
            }
            if ms > 0
                && !obj.contains_key("loadAvg")
                && let Some(load) = system_load_avg()
            {
                obj.insert("loadAvg".to_owned(), json!(load));
            }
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

    /// How many times the event-loop ticker woke up so far.
    pub fn ticks(&self) -> u64 {
        self.inner.ticks.load(Ordering::Relaxed)
    }

    /// Count one command (a UI, phone, peer or MCP request) in flight until the guard drops, so
    /// a runtime it blocks is recorded on a host with no runs too (SB-06).
    pub fn busy(&self) -> BusyGuard {
        self.inner.busy.send_modify(|n| *n += 1);
        BusyGuard(self.inner.busy.clone())
    }

    /// Spawn the event-loop ticker on the current runtime. It ticks only while `active` (the
    /// host's admitted runs) or the commands in flight ([StallRecorder::busy]) are above 0: an
    /// idle host never wakes for it (P4-B, SB-06: 0 Hz idle). Host pressure reads these stalls to
    /// admit runs, and the first run's admission needs none.
    pub fn spawn_ticker_while(
        &self,
        mut active: tokio::sync::watch::Receiver<usize>,
    ) -> tokio::task::JoinHandle<()> {
        let rec = self.clone();
        let mut busy = self.inner.busy.subscribe();
        tokio::spawn(async move {
            // Ends with the host: its runs sender is gone (`busy`'s lives in `rec`).
            loop {
                if *active.borrow_and_update() == 0 && *busy.borrow_and_update() == 0 {
                    tokio::select! {
                        closed = active.changed() => if closed.is_err() { return },
                        _ = busy.changed() => {}
                    }
                    continue;
                }
                // The runtime's clock (the real one outside paused tests).
                let mut expected = tokio::time::Instant::now() + TICK;
                while *active.borrow_and_update() > 0 || *busy.borrow_and_update() > 0 {
                    if active.has_changed().is_err() {
                        return; // the host is gone, whatever its last counts were
                    }
                    tokio::time::sleep_until(expected).await;
                    rec.inner.ticks.fetch_add(1, Ordering::Relaxed);
                    let now = tokio::time::Instant::now();
                    let late = now.saturating_duration_since(expected);
                    if late >= STALL_THRESHOLD {
                        rec.record("event_loop", late.as_millis() as u64, json!({}));
                    }
                    expected = now + TICK;
                }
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
        let (_runs, active) = tokio::sync::watch::channel(1usize);
        let ticker = rec.spawn_ticker_while(active);
        tokio::time::sleep(Duration::from_millis(80)).await;
        // Block the only runtime thread.
        std::thread::sleep(Duration::from_millis(300));
        tokio::time::sleep(Duration::from_millis(120)).await;
        ticker.abort();
        let text = fs::read_to_string(rec.path()).unwrap();
        let line: Value = serde_json::from_str(text.lines().next().expect("a stall line")).unwrap();
        assert_eq!(line["kind"], "event_loop");
        assert!(line["ms"].as_u64().unwrap() >= 150, "{line}");
        #[cfg(unix)]
        {
            let load = line["loadAvg"]
                .as_array()
                .expect("event_loop stall carries loadAvg on unix");
            assert_eq!(load.len(), 3, "{line}");
            assert!(
                load.iter()
                    .all(|v| v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0)),
                "{line}"
            );
        }
        assert!(rec.stalled_ms_since(start) >= 150);
    }

    /// P4-B (d): an idle host (no admitted run) never wakes the ticker, so a runtime blocked
    /// while idle records nothing; the ticker starts with the first run and stops after the last.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn an_idle_host_never_wakes_the_ticker() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let (runs, active) = tokio::sync::watch::channel(0usize);
        let ticker = rec.spawn_ticker_while(active);
        // Paused time jumps straight to every timer the runtime has: a ticking ticker would wake
        // 1200 times in this minute.
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rec.ticks(), 0, "idle: no ticker wake-ups");

        runs.send_replace(1);
        tokio::time::sleep(Duration::from_secs(1)).await;
        let busy = rec.ticks();
        assert!(busy >= 19, "a run wakes the ticker every 50 ms: {busy}");

        runs.send_replace(0);
        tokio::time::sleep(Duration::from_millis(60)).await;
        let stopped = rec.ticks();
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rec.ticks(), stopped, "idle again: the ticker sleeps");
        assert!(
            stopped <= busy + 2,
            "at most one tick after the last run: {stopped}"
        );
        ticker.abort();
        assert!(!rec.path().exists() || fs::read_to_string(rec.path()).unwrap().is_empty());
    }

    /// SB-06: with no run, a command in flight wakes the ticker and a runtime it blocks is
    /// recorded; once the last command ends the ticker parks again (0 wake-ups while idle).
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_command_in_flight_wakes_the_ticker_without_runs() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let (_runs, active) = tokio::sync::watch::channel(0usize);
        let ticker = rec.spawn_ticker_while(active);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rec.ticks(), 0, "idle: no ticker wake-ups");

        let first = rec.busy();
        let second = rec.busy();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let busy = rec.ticks();
        assert!(busy >= 19, "a command wakes the ticker every 50 ms: {busy}");
        drop(first);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(rec.ticks() >= busy + 19, "one command still in flight");

        drop(second);
        tokio::time::sleep(Duration::from_millis(60)).await;
        let stopped = rec.ticks();
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rec.ticks(), stopped, "idle again: the ticker parks");
        ticker.abort();
    }

    /// SB-06: a command that blocks the runtime on a host with no run is recorded as an
    /// event-loop stall (real clock: the ticker measures how late it wakes).
    #[tokio::test(flavor = "current_thread")]
    async fn a_command_that_blocks_the_runtime_is_recorded_without_runs() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let start = Instant::now();
        let (_runs, active) = tokio::sync::watch::channel(0usize);
        let ticker = rec.spawn_ticker_while(active);
        let guard = rec.busy();
        // Let the ticker see the command and arm its timer, then block the only runtime thread.
        tokio::time::sleep(Duration::from_millis(80)).await;
        std::thread::sleep(Duration::from_millis(300));
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(guard);
        ticker.abort();
        assert!(
            rec.longest_event_loop_stall_ms_since(start) >= 150,
            "{}",
            fs::read_to_string(rec.path()).unwrap()
        );
    }

    /// The ticker ends with the host (its runs sender dropped) even while a run count or a
    /// command is still above 0, instead of looping without an await (C-Gate P2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_ticker_ends_when_the_host_is_gone_while_busy() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let (runs, active) = tokio::sync::watch::channel(1usize);
        let ticker = rec.spawn_ticker_while(active);
        let _command = rec.busy();
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(runs);
        let ended = tokio::time::timeout(Duration::from_secs(2), ticker).await;
        assert!(
            ended.is_ok(),
            "the ticker still runs after its host is gone"
        );
    }

    #[test]
    fn stall_records_carry_load_avg_and_zero_ms_notes_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        rec.note("startup", json!({ "threads": 3 }));
        rec.record("actor", 180, json!({ "msg": "input" }));
        let text = fs::read_to_string(rec.path()).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].get("loadAvg").is_none(), "{}", lines[0]);
        #[cfg(unix)]
        {
            let load = lines[1]["loadAvg"]
                .as_array()
                .expect("stall carries loadAvg");
            assert_eq!(load.len(), 3, "{}", lines[1]);
        }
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
