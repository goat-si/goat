//! Stall recorder (PRD runtime.md): `<dataDir>/logs/stalls.ndjson`, on from the first start.
//!
//! Two sources: a ticker that measures how late the async runtime wakes it (event-loop stalls)
//! while the host has runs, and a [PollMeter] around each actor task (blocking handlers). The
//! meter counts the time a message spends inside `poll` apart from its wall time, so a handler
//! that awaits a 30 s admission or an engine start is no stall, and [StallRecorder::record_polled]
//! records the message only when its time inside `poll` reaches [STALL_THRESHOLD]. The total
//! stalled time is also kept in memory so UI connections can leave host stalls out of "silent"
//! checks.
//!
//! [StallRecorder::record] runs on async runtime threads (the ticker, actor handlers): it only
//! queues the line. The file writes and rotations happen on the recorder's own writer thread
//! (`goat2-stall-log`, started by the first record), so a slow disk never stalls the runtime the
//! recorder measures. [StallRecorder::flush] waits for the queued lines.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::util::now_rfc3339;

/// A tick later than this is recorded.
pub const STALL_THRESHOLD: Duration = Duration::from_millis(100);
/// High-resolution probe cadence used when work starts or right after a late wake.
const TICK_PROBE: Duration = Duration::from_millis(100);
/// Intermediate cadence after a short clean streak with no event-loop delay.
const TICK_STEADY: Duration = Duration::from_millis(250);
/// Steady-state cadence during sustained healthy runs (2 Hz vs the old 20 Hz, 10x less Tokio
/// worker park/unpark + EWMA churn).
const TICK_QUIET: Duration = Duration::from_millis(500);
/// Any wake at least this late resets immediately to [TICK_PROBE].
const LATE_RESET_THRESHOLD: Duration = Duration::from_millis(50);
/// Consecutive clean ticks before stepping from [TICK_PROBE] -> [TICK_STEADY] -> [TICK_QUIET].
const CLEAN_TICKS_TO_STEADY: u32 = 5;
const CLEAN_TICKS_TO_QUIET: u32 = 4;
const KEEP: usize = 1024;

/// Advances the adaptive event-loop ticker cadence: sharp (`100 ms`) on startup or after any
/// wake delay >= 50 ms, stepping down to `250 ms` and `500 ms` while the runtime stays healthy.
fn next_tick_cadence(current: Duration, clean_ticks: u32, late: Duration) -> (Duration, u32) {
    if late >= LATE_RESET_THRESHOLD {
        return (TICK_PROBE, 0);
    }
    let clean = clean_ticks.saturating_add(1);
    if current == TICK_PROBE && clean >= CLEAN_TICKS_TO_STEADY {
        (TICK_STEADY, 0)
    } else if current == TICK_STEADY && clean >= CLEAN_TICKS_TO_QUIET {
        (TICK_QUIET, 0)
    } else {
        (current, clean)
    }
}
/// `stalls.ndjson` is rotated before it would pass this size, keeping one older file
/// (`stalls.ndjson.1`): 16 MiB, plus 2 MiB of Codex diagnostics, is all the host writes to
/// `<dataDir>/logs` itself. With the desktop app's caps (`desktop.log` 20 MiB, the captured
/// `host.log` 50 MiB, lane G) the folder stays under 88 MiB, inside the owner's 100 MB.
pub const LOG_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Lines waiting for the writer thread at most; a record past this is left out of the file (and
/// counted, [StallRecorder::dropped_records]) rather than wait.
const WRITE_QUEUE: usize = 1024;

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

#[path = "stall_poll.rs"]
mod poll;
pub use poll::{PollMeter, PollTimes, PollWindow, Polled};

#[derive(Clone)]
pub struct StallRecorder {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    /// (when, ms, from the event-loop ticker).
    recent: Mutex<VecDeque<(Instant, u64, bool)>>,
    /// Where records go: the open log until the first record starts the writer thread.
    sink: Mutex<LogSink>,
    /// Records left out of the file because the writer's queue was full.
    dropped: AtomicU64,
    /// Ticker wake-ups so far ([StallRecorder::ticks]).
    ticks: AtomicU64,
    /// Commands in flight ([StallRecorder::busy]); the ticker also runs while this is above 0.
    busy: tokio::sync::watch::Sender<usize>,
    /// Test hook: every log write waits on this barrier first (shared with the writer thread).
    #[cfg(test)]
    hold_writes: WriteGate,
}

#[cfg(test)]
type WriteGate = Arc<(Mutex<bool>, std::sync::Condvar)>;

enum LogSink {
    /// No record yet: the writer thread is not started.
    Unstarted(LogFile),
    Started(SyncSender<WriterMsg>),
    /// The writer thread could not be started or has ended: records stay in memory only.
    Stopped,
}

enum WriterMsg {
    Line(String),
    /// Answered once every line queued before it is written: with the kind of the first write
    /// error, if the log stopped or a line could not be written.
    Flush(std::sync::mpsc::Sender<Result<(), std::io::ErrorKind>>),
}

/// The log file as the writer thread holds it.
struct LogFile {
    path: PathBuf,
    max_bytes: u64,
    /// The open log and how many bytes it holds; None once the log stopped.
    file: Option<(fs::File, u64)>,
    /// The first write, rotation or reopen error, reported to every later flush.
    failed: Option<std::io::ErrorKind>,
    #[cfg(test)]
    hold_writes: WriteGate,
}

impl LogFile {
    fn write(&mut self, text: &str) {
        #[cfg(test)]
        {
            // Held by a test (bounded, so a test that never lets go cannot hang the writer).
            let (held, changed) = &*self.hold_writes;
            let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
            let deadline = Instant::now() + Duration::from_secs(10);
            while *held {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                held = changed
                    .wait_timeout(held, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        let Some((_, len)) = self.file.as_ref() else {
            return;
        };
        let add = text.len() as u64;
        if add > self.max_bytes {
            return; // never happens for a stall record; skip it rather than stop the log
        }
        // Room is made before the write, so neither file goes over the cap. A rotation that
        // fails stops the log; a reopen that fails stops it too (the open handle would point at
        // the older file).
        match crate::util::make_log_room(&self.path, *len, add, self.max_bytes) {
            Err(err) => {
                self.file = None;
                self.failed.get_or_insert(err.kind());
                return;
            }
            Ok(true) => {
                let reopened = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path);
                if let Err(err) = &reopened {
                    self.failed.get_or_insert(err.kind());
                }
                self.file = reopened.ok().map(|fresh| (fresh, 0));
            }
            Ok(false) => {}
        }
        if let Some((file, len)) = self.file.as_mut() {
            match file.write_all(text.as_bytes()) {
                Ok(()) => *len += add,
                Err(err) => {
                    self.failed.get_or_insert(err.kind());
                }
            }
        }
    }
}

/// The writer thread: ends when the recorder (every sender) is gone.
fn write_lines(mut log: LogFile, queue: Receiver<WriterMsg>) {
    for msg in queue {
        match msg {
            WriterMsg::Line(text) => log.write(&text),
            WriterMsg::Flush(done) => {
                let _ = done.send(log.failed.map_or(Ok(()), Err));
            }
        }
    }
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
        #[cfg(test)]
        let hold_writes = WriteGate::default();
        Ok(Self {
            inner: Arc::new(Inner {
                path: path.clone(),
                recent: Mutex::new(VecDeque::new()),
                sink: Mutex::new(LogSink::Unstarted(LogFile {
                    path,
                    max_bytes,
                    file: Some((file, len)),
                    failed: None,
                    #[cfg(test)]
                    hold_writes: hold_writes.clone(),
                })),
                dropped: AtomicU64::new(0),
                ticks: AtomicU64::new(0),
                busy: tokio::sync::watch::channel(0).0,
                #[cfg(test)]
                hold_writes,
            }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Append one record `{at, kind, ms, ...fields}`: kept in memory at once, queued for the
    /// writer thread (never written on the caller's thread).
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
            let mut recent = self
                .inner
                .recent
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            recent.push_back((Instant::now(), ms, kind == "event_loop"));
            while recent.len() > KEEP {
                recent.pop_front();
            }
        }
        let mut sink = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(*sink, LogSink::Unstarted(_))
            && let LogSink::Unstarted(log) = std::mem::replace(&mut *sink, LogSink::Stopped)
        {
            let (tx, rx) = sync_channel(WRITE_QUEUE);
            match std::thread::Builder::new()
                .name("goat2-stall-log".into())
                .spawn(move || write_lines(log, rx))
            {
                Ok(_) => *sink = LogSink::Started(tx),
                Err(err) => tracing::warn!(
                    %err,
                    "the stall log writer did not start: stalls stay in memory only"
                ),
            }
        }
        let LogSink::Started(tx) = &*sink else {
            return;
        };
        match tx.try_send(WriterMsg::Line(format!("{line}\n"))) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.inner.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => *sink = LogSink::Stopped,
        }
    }

    /// Wait until every record made so far is in the log file, up to 5 s in all. Blocking: for
    /// tests, diagnostics and shutdown, never an async runtime thread.
    pub fn flush(&self) -> std::io::Result<()> {
        self.flush_within(Duration::from_secs(5))
    }

    /// [Self::flush] with its own deadline, which covers both queueing the request behind a full
    /// queue and the writer's answer. `TimedOut` when the writer did not get there in time;
    /// `BrokenPipe` when it has ended; the kind of the first write error when the log stopped or a
    /// line was lost. A recorder that never wrote has nothing to wait for.
    pub fn flush_within(&self, wait: Duration) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        let deadline = Instant::now() + wait;
        let tx = match &*self
            .inner
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            LogSink::Started(tx) => tx.clone(),
            LogSink::Unstarted(_) => return Ok(()),
            LogSink::Stopped => return Err(Error::from(ErrorKind::BrokenPipe)),
        };
        let (done_tx, done) = std::sync::mpsc::channel();
        let mut msg = WriterMsg::Flush(done_tx);
        loop {
            match tx.try_send(msg) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => {
                    return Err(Error::from(ErrorKind::BrokenPipe));
                }
                Err(TrySendError::Full(back)) => {
                    if Instant::now() >= deadline {
                        return Err(Error::from(ErrorKind::TimedOut));
                    }
                    msg = back;
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        match done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(written) => written.map_err(Error::from),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                Err(Error::from(ErrorKind::TimedOut))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(Error::from(ErrorKind::BrokenPipe))
            }
        }
    }

    /// Records left out of the file because the writer thread fell [WRITE_QUEUE] lines behind
    /// (they still count in memory).
    pub fn dropped_records(&self) -> u64 {
        self.inner.dropped.load(Ordering::Relaxed)
    }

    /// Test hook: while held, every log write waits (up to 10 s) first.
    #[cfg(test)]
    fn hold_writes(&self, hold: bool) {
        let (held, changed) = &*self.inner.hold_writes;
        *held.lock().unwrap_or_else(PoisonError::into_inner) = hold;
        changed.notify_all();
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
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(at, _, _)| *at >= since)
            .map(|(_, ms, _)| ms)
            .sum()
    }

    /// The longest event-loop stall (the ticker woke late: the runtime itself was blocked) that
    /// ended after `since`, in ms, 0 without one: host pressure's event-loop signal. Slow actor
    /// handlers are left out. Host pressure reads the runtime as a whole, and an actor stall is
    /// the time one actor held a runtime thread (admission review P1).
    pub fn longest_event_loop_stall_ms_since(&self, since: Instant) -> u64 {
        self.inner
            .recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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

    /// Record a window of a [PollMeter] (an actor message) when its time inside `poll` reached
    /// [STALL_THRESHOLD], however long it waited. The record keeps `ms` (the time inside `poll`,
    /// the stalled time) and adds `pollMs`, `wallMs` and `maxPollMs` to `fields`. True when
    /// recorded.
    pub fn record_polled(
        &self,
        kind: &str,
        times: PollTimes,
        fields: impl FnOnce() -> Value,
    ) -> bool {
        if times.poll < STALL_THRESHOLD {
            return false;
        }
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        let mut fields = fields();
        if !fields.is_object() {
            fields = json!({});
        }
        if let Value::Object(obj) = &mut fields {
            obj.insert("pollMs".to_owned(), json!(ms(times.poll)));
            obj.insert("wallMs".to_owned(), json!(ms(times.wall)));
            obj.insert("maxPollMs".to_owned(), json!(ms(times.max_poll)));
        }
        self.record(kind, ms(times.poll), fields);
        true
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
                // Keep the timer pinned across active/busy count changes so command churn does not
                // push back stall detection, while returning to 0 Hz immediately once both drop to 0.
                let mut tick = TICK_PROBE;
                let mut clean_ticks = 0u32;
                let mut expected = tokio::time::Instant::now() + tick;
                let sleep = tokio::time::sleep_until(expected);
                tokio::pin!(sleep);
                while *active.borrow_and_update() > 0 || *busy.borrow_and_update() > 0 {
                    if active.has_changed().is_err() {
                        return; // the host is gone, whatever its last counts were
                    }
                    tokio::select! {
                        biased;
                        changed = active.changed() => {
                            if changed.is_err() {
                                return;
                            }
                        }
                        _ = busy.changed() => {}
                        () = &mut sleep => {
                            rec.inner.ticks.fetch_add(1, Ordering::Relaxed);
                            let now = tokio::time::Instant::now();
                            let late = now.saturating_duration_since(expected);
                            if late >= STALL_THRESHOLD {
                                rec.record("event_loop", late.as_millis() as u64, json!({}));
                            }
                            (tick, clean_ticks) = next_tick_cadence(tick, clean_ticks, late);
                            expected = now + tick;
                            sleep.as_mut().reset(expected);
                        }
                    }
                }
                // If a blocking command stalled past `expected` and dropped its `BusyGuard`
                // before yielding, `busy.changed()` can win the select above: still record the
                // overdue stall once without keeping any trailing timer armed.
                let late = tokio::time::Instant::now().saturating_duration_since(expected);
                if late >= STALL_THRESHOLD {
                    rec.record("event_loop", late.as_millis() as u64, json!({}));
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
        rec.flush().unwrap();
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
        rec.flush().unwrap();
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
        // The flush reports that the log stopped.
        assert!(rec.flush().is_err());
        let len = fs::metadata(logs.join("stalls.ndjson")).unwrap().len();
        assert!(len <= 1000, "{len}");
        let stopped = len;
        rec.record("actor", 150, json!({ "n": "after" }));
        assert!(rec.flush().is_err());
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
        rec.flush().unwrap();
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
        // Adaptive cadence: 5 probe ticks (100 ms) + 2 steady ticks (250 ms) in the first second.
        assert!(
            (6..=8).contains(&busy),
            "adaptive startup ticks in first second: {busy}"
        );

        // Over 10 more healthy seconds the ticker relaxes to 500 ms (2 Hz, ~20 ticks instead of 200).
        tokio::time::sleep(Duration::from_secs(10)).await;
        let sustained = rec.ticks() - busy;
        assert!(
            (18..=24).contains(&sustained),
            "sustained healthy run relaxes to ~2 Hz (500 ms): {sustained}"
        );

        let before_stop = rec.ticks();
        runs.send_replace(0);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            rec.ticks(),
            before_stop,
            "idle again: pending timer is cancelled immediately with 0 trailing wakeups"
        );
        ticker.abort();
        rec.flush().unwrap();
        assert!(!rec.path().exists() || fs::read_to_string(rec.path()).unwrap().is_empty());
    }

    /// Adaptive cadence backs off smoothly while healthy and immediately snaps back to 100 ms
    /// when a wake arrives late.
    #[test]
    fn adaptive_cadence_relaxes_when_healthy_and_snaps_back_on_delay() {
        let mut tick = TICK_PROBE;
        let mut clean = 0;
        for _ in 0..CLEAN_TICKS_TO_STEADY {
            (tick, clean) = next_tick_cadence(tick, clean, Duration::ZERO);
        }
        assert_eq!(tick, TICK_STEADY);
        for _ in 0..CLEAN_TICKS_TO_QUIET {
            (tick, clean) = next_tick_cadence(tick, clean, Duration::ZERO);
        }
        assert_eq!(tick, TICK_QUIET);
        // Any delay >= 50 ms snaps back immediately to 100 ms probe resolution.
        (tick, clean) = next_tick_cadence(tick, clean, LATE_RESET_THRESHOLD);
        assert_eq!(tick, TICK_PROBE);
        assert_eq!(clean, 0);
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
        assert!(
            (6..=8).contains(&busy),
            "a command wakes the adaptive ticker: {busy}"
        );
        drop(first);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            rec.ticks() >= busy + 2,
            "one command still in flight keeps ticking: {}",
            rec.ticks()
        );

        let before_stop = rec.ticks();
        drop(second);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            rec.ticks(),
            before_stop,
            "idle again: the ticker cancels and parks immediately"
        );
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
        rec.flush().unwrap();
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

    /// The ticker and actor handlers call `record` on async runtime threads: it only queues the
    /// line, and the file write (and any rotation) happens on the recorder's own writer thread.
    #[test]
    fn record_never_waits_for_the_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let start = Instant::now();
        rec.hold_writes(true);
        let (tx, rx) = std::sync::mpsc::channel();
        let caller = rec.clone();
        std::thread::spawn(move || {
            caller.record("event_loop", 420, json!({}));
            let _ = tx.send(());
        });
        let returned = rx.recv_timeout(Duration::from_secs(5));
        // Let the held write go either way, so a failure never hangs the test.
        rec.hold_writes(false);
        returned.expect("record returned while its log write was held");
        assert_eq!(rec.longest_event_loop_stall_ms_since(start), 420);
        rec.flush().unwrap();
        let text = fs::read_to_string(rec.path()).unwrap();
        assert!(text.contains("\"ms\":420"), "{text}");
    }

    /// A writer that cannot keep up never blocks a record (the line is counted as dropped) and a
    /// flush gives up at its deadline instead of waiting on the full queue.
    #[test]
    fn a_stuck_writer_drops_records_and_a_flush_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        rec.hold_writes(true);
        for n in 0..WRITE_QUEUE + 16 {
            rec.record("actor", 150, json!({ "n": n }));
        }
        assert!(rec.dropped_records() >= 15, "{}", rec.dropped_records());
        let err = rec.flush_within(Duration::from_millis(100)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        rec.hold_writes(false);
        rec.flush().unwrap();
        let lines = fs::read_to_string(rec.path()).unwrap().lines().count() as u64;
        assert_eq!(lines + rec.dropped_records(), WRITE_QUEUE as u64 + 16);
    }

    #[test]
    fn stall_records_carry_load_avg_and_zero_ms_notes_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        rec.note("startup", json!({ "threads": 3 }));
        rec.record("actor", 180, json!({ "msg": "input" }));
        rec.flush().unwrap();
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
        rec.flush().unwrap();
        let text = fs::read_to_string(rec.path()).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("\"slow\""));
    }

    // The poll meter's clock in these tests is the paused runtime clock plus the time a test future
    // "spends" synchronously inside its poll (spend). No wall-clock sleeps.
    thread_local! {
        static SPENT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
    }

    fn test_now() -> Instant {
        tokio::time::Instant::now().into_std() + SPENT.with(std::cell::Cell::get)
    }

    /// Synchronous work inside a poll, as the meter's clock sees it.
    fn spend(d: Duration) {
        SPENT.with(|s| s.set(s.get() + d));
    }

    fn lines(rec: &StallRecorder) -> Vec<Value> {
        rec.flush().unwrap();
        fs::read_to_string(rec.path())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// A handler that awaits a 10 s timer (an admission wait, an engine start) with short polls
    /// blocks nothing, so it is no actor stall however long it takes.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn awaiting_a_timer_with_short_polls_records_no_stall() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let start = Instant::now();
        let recorder = rec.clone();
        let times = PollMeter::with_clock(test_now)
            .run(move |meter| async move {
                let window = meter.window();
                spend(Duration::from_micros(300));
                tokio::time::sleep(Duration::from_secs(10)).await;
                spend(Duration::from_micros(300));
                let times = window.finish();
                assert!(!recorder.record_polled("actor", times, || json!({ "msg": "timer" })));
                times
            })
            .await;
        assert!(times.wall >= Duration::from_secs(10), "{times:?}");
        assert!(times.poll < Duration::from_millis(1), "{times:?}");
        assert!(times.max_poll < Duration::from_millis(1), "{times:?}");
        assert!(lines(&rec).is_empty());
        assert_eq!(rec.stalled_ms_since(start), 0);
    }

    /// A 150 ms synchronous section inside one poll is a stall: `ms` and `pollMs` hold the time
    /// inside poll, `wallMs` the whole window and `maxPollMs` the longest single poll.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_blocking_section_inside_poll_records_poll_and_wall_time() {
        let dir = tempfile::tempdir().unwrap();
        let rec = StallRecorder::open(dir.path()).unwrap();
        let start = Instant::now();
        let recorder = rec.clone();
        let times = PollMeter::with_clock(test_now)
            .run(move |meter| async move {
                let window = meter.window();
                spend(Duration::from_millis(150));
                tokio::time::sleep(Duration::from_secs(2)).await;
                spend(Duration::from_millis(40));
                let times = window.finish();
                assert!(recorder.record_polled("actor", times, || {
                    json!({ "thread": "thr_1", "msg": "Input" })
                }));
                times
            })
            .await;
        assert_eq!(times.poll, Duration::from_millis(190), "{times:?}");
        assert_eq!(times.max_poll, Duration::from_millis(150), "{times:?}");
        assert_eq!(times.wall, Duration::from_millis(2190), "{times:?}");
        let lines = lines(&rec);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = &lines[0];
        assert_eq!(line["kind"], "actor", "{line}");
        assert_eq!(line["thread"], "thr_1", "{line}");
        assert_eq!(line["msg"], "Input", "{line}");
        assert!(line["at"].is_string(), "{line}");
        assert_eq!(line["ms"], 190, "{line}");
        assert_eq!(line["pollMs"], 190, "{line}");
        assert!(line["pollMs"].as_u64().unwrap() >= 150, "{line}");
        assert!(line["wallMs"].as_u64().unwrap() >= 150, "{line}");
        assert_eq!(line["wallMs"], 2190, "{line}");
        assert_eq!(line["maxPollMs"], 150, "{line}");
        // In memory too, as poll time.
        assert_eq!(rec.stalled_ms_since(start), 190);
        assert_eq!(rec.longest_event_loop_stall_ms_since(start), 0);
    }

    /// The actor loop opens a window in the middle of the poll that received its message, and runs
    /// one window after another. A window counts only its own time, from its start to its finish.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn each_window_counts_only_its_own_poll_time() {
        let (first, second) = PollMeter::with_clock(test_now)
            .run(|meter| async move {
                // Before the window, in the same poll, and in an earlier poll.
                spend(Duration::from_millis(500));
                tokio::task::yield_now().await;
                spend(Duration::from_millis(300));
                let window = meter.window();
                spend(Duration::from_millis(20));
                tokio::time::sleep(Duration::from_millis(5)).await;
                spend(Duration::from_millis(30));
                let first = window.finish();
                // Between the windows: not counted by either.
                spend(Duration::from_millis(400));
                let window = meter.window();
                spend(Duration::from_millis(7));
                (first, window.finish())
            })
            .await;
        assert_eq!(
            first,
            PollTimes {
                wall: Duration::from_millis(55),
                poll: Duration::from_millis(50),
                max_poll: Duration::from_millis(30),
            }
        );
        assert_eq!(
            second,
            PollTimes {
                wall: Duration::from_millis(7),
                poll: Duration::from_millis(7),
                max_poll: Duration::from_millis(7),
            }
        );
    }
}
