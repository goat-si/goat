//! 50 back-to-back suspension cycles (active -> resign -> background -> resume) under concurrent readers,
//! contended writers, another process holding the write lock, expired background tasks, resumes that land during a
//! drain, and late completions from the previous generation.
//!
//! At every point where the cache says it is closed: no connection, no transaction, no descriptor of the database
//! files in this process, and an external process (`F_GETLK`, the only lock view that sees this process's POSIX
//! locks) sees no lock on the db, -wal or -shm file. After every resume: the file is consistent (cursor ==
//! baseline + contiguous deltas), every acknowledged write is there, the coordinator scope is exactly its last
//! acknowledged state, and no write stamped with an old generation committed.
//!
//! The child processes are this test binary re-run with `--exact` and a role variable (scrubbed environment).
// macOS and Linux only: the fd scan needs F_GETPATH or /proc/self/fd (it must never pass by seeing nothing).
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod support;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use goat2_client_cache::{
    CacheConfig, CacheError, CacheWrite, ClientCache, LifecycleOutcome, Phase, QuiesceOutcome,
    QuiesceReport, ReadClass, ScopeSnapshot, WriteClass,
};
use support::{append, baseline};

const ROLE_ENV: &str = "GOAT2_CLIENT_CACHE_TEST_ROLE";
const DB_ENV: &str = "GOAT2_CLIENT_CACHE_TEST_DB";
const CYCLES: u64 = 50;
const WORKER_SCOPES: [&str; 4] = ["w0", "w1", "w2", "w3"];
const WRITERS: usize = 2;
const READERS: usize = 3;
/// Bound for every wait on another thread or process to prove progress (AGENTS.md: wait for the child to prove it
/// started before arming the deadline under test).
const PROOF: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------------------------------------------
// Child roles.

/// Lock probe: answers "probe <path>" with "PROBE free|absent|locked <type> <pid>" (F_GETLK, F_WRLCK, whole file).
#[test]
fn wal_lock_probe_child() {
    if std::env::var(ROLE_ENV).as_deref() != Ok("probe") {
        return;
    }
    let mut out = std::io::stdout();
    writeln!(out, "PROBE READY").expect("stdout");
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("stdin");
        let Some(path) = line.strip_prefix("probe ") else {
            break;
        };
        writeln!(out, "PROBE {}", probe_lock(Path::new(path))).expect("stdout");
    }
}

/// Write-lock holder standing in for another process (an extension) writing the same file.
#[test]
fn wal_lock_blocker_child() {
    if std::env::var(ROLE_ENV).as_deref() != Ok("blocker") {
        return;
    }
    let db = std::env::var(DB_ENV).expect("db path");
    let conn = rusqlite::Connection::open(db).expect("open");
    conn.busy_timeout(Duration::from_secs(10))
        .expect("busy_timeout");
    conn.execute_batch("BEGIN IMMEDIATE")
        .expect("begin immediate");
    let mut out = std::io::stdout();
    writeln!(out, "BLOCKER LOCKED").expect("stdout");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).expect("stdin");
    conn.execute_batch("ROLLBACK").expect("rollback");
    conn.close().map_err(|(_, e)| e).expect("close");
    writeln!(out, "BLOCKER RELEASED").expect("stdout");
}

fn probe_lock(path: &Path) -> String {
    use std::os::fd::AsRawFd;
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return "absent".into(),
        Err(err) => return format!("error {err}"),
    };
    // SAFETY: flock is plain old data; zero is a valid bit pattern for every field.
    let mut fl: libc::flock = unsafe { std::mem::zeroed() };
    fl.l_type = libc::F_WRLCK as _;
    fl.l_whence = libc::SEEK_SET as _;
    fl.l_start = 0;
    fl.l_len = 0;
    // SAFETY: the descriptor is open for the call and `fl` is a valid, exclusively borrowed flock.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut fl) };
    if rc != 0 {
        return format!("error {}", std::io::Error::last_os_error());
    }
    if i64::from(fl.l_type) == i64::from(libc::F_UNLCK) {
        "free".into()
    } else {
        format!("locked {} {}", fl.l_type, fl.l_pid)
    }
}

struct ChildProc {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl ChildProc {
    fn spawn(role: &str, db: &Path, test: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("current exe"))
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env_clear()
            .env(ROLE_ENV, role)
            .env(DB_ENV, db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn child");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        ChildProc {
            child,
            stdin,
            lines,
        }
    }

    /// The next protocol line containing `prefix`, from the prefix on. libtest prints its own lines and puts
    /// "test <name> ... " in front of the child's first line.
    fn expect_line(&self, prefix: &str) -> String {
        let deadline = Instant::now() + PROOF;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    if let Some(at) = line.find(prefix) {
                        return line[at..].to_string();
                    }
                }
                Err(err) => panic!("child never printed {prefix:?}: {err}"),
            }
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("child stdin");
        self.stdin.flush().expect("flush");
    }

    fn reap(mut self) {
        let status = self.child.wait().expect("wait child");
        assert!(status.success(), "child exited {status}");
    }
}

struct Probe(ChildProc);

impl Probe {
    fn start(db: &Path) -> Self {
        let probe = ChildProc::spawn("probe", db, "wal_lock_probe_child");
        probe.expect_line("PROBE READY");
        Probe(probe)
    }

    fn state(&mut self, path: &Path) -> String {
        self.0.send(&format!("probe {}", path.display()));
        let line = self.0.expect_line("PROBE ");
        line.trim_start_matches("PROBE ").to_string()
    }

    fn assert_unlocked(&mut self, db: &Path, cycle: u64) {
        for path in db_files(db) {
            let state = self.state(&path);
            assert!(
                state == "free" || state == "absent",
                "cycle {cycle}: {} is {state}",
                path.display()
            );
        }
    }

    fn stop(mut self) {
        self.0.send("quit");
        self.0.reap();
    }
}

struct Blocker(ChildProc);

impl Blocker {
    /// Returns once the child holds the write lock.
    fn lock(db: &Path) -> Self {
        let blocker = ChildProc::spawn("blocker", db, "wal_lock_blocker_child");
        blocker.expect_line("BLOCKER LOCKED");
        Blocker(blocker)
    }

    /// Returns once the child released the lock, closed its connection and exited.
    fn release(mut self) {
        self.0.send("release");
        self.0.expect_line("BLOCKER RELEASED");
        self.0.reap();
    }
}

fn db_files(db: &Path) -> [PathBuf; 3] {
    let name = db
        .file_name()
        .expect("file name")
        .to_string_lossy()
        .into_owned();
    [
        db.to_path_buf(),
        db.with_file_name(format!("{name}-wal")),
        db.with_file_name(format!("{name}-shm")),
    ]
}

/// Descriptors of this process that point into `dir` (macOS: /dev/fd + F_GETPATH; Linux: /proc/self/fd).
fn open_descriptors_under(dir: &Path) -> Vec<PathBuf> {
    let dir = dir.canonicalize().expect("canonical dir");
    let listing = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    let fds: Vec<i32> = std::fs::read_dir(listing)
        .expect("fd listing")
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    fds.into_iter()
        .filter_map(fd_path)
        .filter(|path| path.starts_with(&dir))
        .collect()
}

#[cfg(target_os = "linux")]
fn fd_path(fd: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{fd}")).ok()
}

#[cfg(target_os = "macos")]
fn fd_path(fd: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes (NUL-terminated) into `buf`; a closed fd only fails.
    let rc = unsafe { libc::fcntl(fd, libc::F_GETPATH, buf.as_mut_ptr()) };
    if rc == -1 {
        return None;
    }
    let len = buf.iter().position(|b| *b == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len])))
}

// ---------------------------------------------------------------------------------------------------------------
// Workers.

#[derive(Default)]
struct Gate {
    /// The coordinator holds workers off between a quiescent point and its checks.
    hold: bool,
    stop: bool,
    /// Bumped after each resume; a refused worker waits for it to move.
    published: u64,
    in_op: u32,
    acked_writes: u64,
    reads: u64,
}

struct Harness {
    cache: ClientCache,
    gate: Mutex<Gate>,
    cv: Condvar,
    /// Acknowledged worker deltas: scope -> seq -> payload. Workers only append, so all must stay.
    acked: Mutex<HashMap<String, HashMap<u64, Vec<u8>>>>,
    torn_reads: AtomicU32,
    contended: AtomicU32,
}

impl Harness {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().expect("gate")
    }

    /// Waits until the coordinator lets work in, then takes the generation inside the same critical section, so
    /// work entered before a hold always carries the generation from before the next resume.
    fn enter(&self) -> Option<u64> {
        let mut gate = self.gate();
        while gate.hold && !gate.stop {
            gate = self.cv.wait(gate).expect("gate");
        }
        if gate.stop {
            return None;
        }
        gate.in_op += 1;
        Some(self.cache.generation())
    }

    fn leave(&self, acked: u64, reads: u64) {
        let mut gate = self.gate();
        gate.in_op -= 1;
        gate.acked_writes += acked;
        gate.reads += reads;
        self.cv.notify_all();
    }

    /// After a lifecycle refusal: wait for the next published resume (no spinning, no sleeping).
    fn wait_for_next_resume(&self, seen: u64) {
        let mut gate = self.gate();
        while gate.published == seen && !gate.stop {
            gate = self.cv.wait(gate).expect("gate");
        }
    }

    fn wait_until(&self, what: &str, mut done: impl FnMut(&Gate) -> bool) {
        let deadline = Instant::now() + PROOF;
        let mut gate = self.gate();
        while !done(&gate) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no progress: {what}");
            gate = self.cv.wait_timeout(gate, left).expect("gate").0;
        }
    }
}

fn is_lifecycle_refusal(err: &CacheError) -> bool {
    matches!(
        err,
        CacheError::Paused
            | CacheError::Suspended
            | CacheError::StaleGeneration { .. }
            | CacheError::Interrupted
    )
}

fn writer_loop(h: &Harness, id: usize) {
    let mut turn = id;
    loop {
        let Some(generation) = h.enter() else { return };
        let published = h.gate().published;
        let scope = WORKER_SCOPES[turn % WORKER_SCOPES.len()];
        turn += 1;
        let class = if turn.is_multiple_of(2) {
            WriteClass::Essential
        } else {
            WriteClass::Optional
        };
        let result = h
            .cache
            .load_scope(generation, ReadClass::Required, scope)
            .and_then(|snap| {
                let cursor = snap.value.map(|s| s.cursor_seq).unwrap_or(0);
                let payloads: Vec<String> = (1..=1 + (turn % 3) as u64)
                    .map(|i| format!("{scope}:{}:w{id}:g{generation}", cursor + i))
                    .collect();
                let refs: Vec<&str> = payloads.iter().map(String::as_str).collect();
                h.cache
                    .write(generation, class, append(scope, cursor, &refs))
                    .map(|_| (cursor, payloads))
            });
        match result {
            Ok((cursor, payloads)) => {
                let mut acked = h.acked.lock().expect("acked");
                let entry = acked.entry(scope.to_string()).or_default();
                for (i, payload) in payloads.into_iter().enumerate() {
                    entry.insert(cursor + 1 + i as u64, payload.into_bytes());
                }
                drop(acked);
                h.leave(1, 0);
            }
            Err(CacheError::CursorMismatch { .. }) => {
                h.contended.fetch_add(1, Ordering::Relaxed);
                h.leave(0, 0);
            }
            Err(err) if is_lifecycle_refusal(&err) => {
                h.leave(0, 0);
                h.wait_for_next_resume(published);
            }
            Err(err) => panic!("writer {id}: {err}"),
        }
    }
}

fn reader_loop(h: &Harness, id: usize) {
    let mut turn = id;
    loop {
        let Some(generation) = h.enter() else { return };
        let published = h.gate().published;
        turn += 1;
        let class = if turn.is_multiple_of(2) {
            ReadClass::Speculative
        } else {
            ReadClass::Required
        };
        let scope = if turn.is_multiple_of(5) {
            "coord"
        } else {
            WORKER_SCOPES[turn % WORKER_SCOPES.len()]
        };
        match h.cache.load_scope(generation, class, scope) {
            Ok(stamped) => {
                if let Some(snap) = stamped.value
                    && !snapshot_is_whole(&snap)
                {
                    h.torn_reads.fetch_add(1, Ordering::SeqCst);
                }
                h.leave(0, 1);
            }
            Err(err) if is_lifecycle_refusal(&err) => {
                h.leave(0, 0);
                h.wait_for_next_resume(published);
            }
            Err(err) => panic!("reader {id}: {err}"),
        }
    }
}

/// A snapshot is whole when its cursor is its baseline plus a contiguous run of the deltas it returned.
fn snapshot_is_whole(snap: &ScopeSnapshot) -> bool {
    snap.cursor_seq == snap.baseline_seq + snap.deltas.len() as u64
        && snap
            .deltas
            .iter()
            .enumerate()
            .all(|(i, d)| d.seq == snap.baseline_seq + 1 + i as u64)
}

// ---------------------------------------------------------------------------------------------------------------
// The suite.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Background {
    /// Admitted work finishes in time; PASSIVE checkpoint; close.
    Clean,
    /// Another process holds the write lock: admitted writes cannot finish, the 20 ms deadline expires.
    Expired,
    /// As Expired with a 60 s budget, cut short by the expiration handler (`quiesce_and_close(g, 0)`).
    ExpirationHandler,
    /// As Expired with a 60 s budget; the app comes back (`resume_writes`) while the drain runs.
    ResumeDuringDrain,
}

fn background_for(cycle: u64) -> Background {
    match cycle % 15 {
        4 => Background::Expired,
        9 => Background::ExpirationHandler,
        14 => Background::ResumeDuringDrain,
        _ => Background::Clean,
    }
}

#[test]
fn fifty_suspension_cycles_hold_no_lock_and_lose_no_acknowledged_write() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    // A long retry budget: a write stuck behind the blocker must still be pending when the drain starts.
    let config = CacheConfig {
        write_retry_budget: Duration::from_secs(60),
        ..CacheConfig::default()
    };
    let mut generation = 1u64;
    let cache = ClientCache::open(&db, generation, config).expect("open");
    for scope in WORKER_SCOPES {
        cache
            .write(generation, WriteClass::Essential, baseline(scope, 0, scope))
            .expect("seed");
    }
    cache
        .write(
            generation,
            WriteClass::Essential,
            baseline("coord", 0, "coord-0"),
        )
        .expect("seed coord");
    let h = Arc::new(Harness {
        cache,
        gate: Mutex::new(Gate::default()),
        cv: Condvar::new(),
        acked: Mutex::new(HashMap::new()),
        torn_reads: AtomicU32::new(0),
        contended: AtomicU32::new(0),
    });
    let mut probe = Probe::start(&db);
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    for id in 0..WRITERS {
        let h = Arc::clone(&h);
        workers.push(thread::spawn(move || writer_loop(&h, id)));
    }
    for id in 0..READERS {
        let h = Arc::clone(&h);
        workers.push(thread::spawn(move || reader_loop(&h, id)));
    }

    let mut coord_expected: ScopeSnapshot;
    let mut stale_payloads: Vec<Vec<u8>> = Vec::new();
    let mut expired_cycles = 0u32;
    let mut checkpointed_cycles = 0u32;

    for cycle in 0..CYCLES {
        let g = generation;
        let mode = background_for(cycle);

        // ACTIVE: concurrent progress from every worker kind, and the coordinator's own baseline + deltas.
        let (acked0, reads0) = {
            let gate = h.gate();
            (gate.acked_writes, gate.reads)
        };
        h.wait_until("active work", |gate| {
            gate.acked_writes >= acked0 + 3 && gate.reads >= reads0 + 3
        });
        let base = 1_000 * (cycle + 1);
        h.cache
            .write(
                g,
                WriteClass::Essential,
                baseline("coord", base, &format!("coord-{base}")),
            )
            .expect("coord baseline");
        h.cache
            .write(
                g,
                WriteClass::Optional,
                append("coord", base, &["c1", "c2", "c3"]),
            )
            .expect("coord deltas");
        coord_expected = h
            .cache
            .load_scope(g, ReadClass::Required, "coord")
            .expect("coord")
            .value
            .expect("coord");
        assert_eq!(
            (coord_expected.baseline_seq, coord_expected.cursor_seq),
            (base, base + 3)
        );

        // Positive control: an open (idle) WAL connection's -shm lock is visible to the external probe.
        assert!(h.cache.open_connection_count() > 0);
        let shm = db_files(&db)[2].clone();
        let shm_state = probe.state(&shm);
        assert!(
            shm_state.starts_with("locked"),
            "cycle {cycle}: probe cannot see the open connection's -shm lock ({shm_state})"
        );

        // Another process takes the write lock; the coordinator queues an atomic batch behind it.
        let mut blocker = None;
        let mut stuck_batch: Option<JoinHandle<Result<_, CacheError>>> = None;
        if mode != Background::Clean {
            // COMMIT releases SQLite's lock before write_finished retires the admission.
            // Drain that window so every pending write below started behind the blocker.
            h.gate().hold = true;
            h.wait_until("workers idle before blocker", |gate| gate.in_op == 0);
            blocker = Some(Blocker::lock(&db));
            h.gate().hold = false;
            h.cv.notify_all();
            let cache_h = Arc::clone(&h);
            let batch = CacheWrite::Batch(vec![
                baseline("coord", base + 500, "coord-torn"),
                append("coord", base + 500, &["torn-1", "torn-2"]),
            ]);
            stuck_batch = Some(thread::spawn(move || {
                cache_h.cache.write(g, WriteClass::Essential, batch)
            }));
            // Both writers and the batch are admitted and stuck behind the other process's lock.
            let deadline = Instant::now() + PROOF;
            while h.cache.stats().pending_writes < WRITERS as u32 + 1 {
                if Instant::now() >= deadline {
                    panic!("cycle {cycle}: writes never queued behind the blocker");
                }
                thread::yield_now();
            }
        }

        // RESIGN ACTIVE: optional work refused, essential work admitted.
        assert_eq!(
            h.cache.pause_writes(g),
            LifecycleOutcome::Applied,
            "cycle {cycle}"
        );
        assert!(matches!(
            h.cache
                .write(g, WriteClass::Optional, append("coord", base + 3, &["opt"])),
            Err(CacheError::Paused)
        ));
        assert!(matches!(
            h.cache.load_scope(g, ReadClass::Speculative, "coord"),
            Err(CacheError::Paused)
        ));
        if mode == Background::Clean {
            h.cache
                .write(
                    g,
                    WriteClass::Essential,
                    append("coord", base + 3, &["essential"]),
                )
                .expect("essential while quiescing");
            coord_expected = h
                .cache
                .load_scope(g, ReadClass::Required, "coord")
                .expect("coord")
                .value
                .expect("coord");
        }

        // BACKGROUND.
        let report: QuiesceReport = match mode {
            Background::Clean => h.cache.quiesce_and_close(g, 2_000),
            Background::Expired => h.cache.quiesce_and_close(g, 20),
            Background::ExpirationHandler | Background::ResumeDuringDrain => {
                let drain_h = Arc::clone(&h);
                let drain = thread::spawn(move || drain_h.cache.quiesce_and_close(g, 60_000));
                let deadline = Instant::now() + PROOF;
                while h.cache.phase() != Phase::Draining {
                    if Instant::now() >= deadline {
                        panic!("cycle {cycle}: drain never started");
                    }
                    thread::yield_now();
                }
                if mode == Background::ExpirationHandler {
                    let joined = h.cache.quiesce_and_close(g, 0);
                    assert_eq!(joined.outcome, QuiesceOutcome::Joined, "cycle {cycle}");
                } else {
                    // Hold workers first: work entered from now on carries generation g and can never reopen.
                    h.gate().hold = true;
                    assert_eq!(
                        h.cache.resume_writes(g + 1),
                        LifecycleOutcome::Deferred,
                        "cycle {cycle}"
                    );
                }
                drain.join().expect("drain thread")
            }
        };
        assert!(
            matches!(report.outcome, QuiesceOutcome::Closed),
            "cycle {cycle}: {report:?}"
        );
        assert_eq!(
            (
                report.open_connections_after,
                report.active_transactions_after,
                report.close_failures
            ),
            (0, 0, 0),
            "cycle {cycle}"
        );
        match mode {
            Background::Clean => {
                assert!(!report.deadline_expired, "cycle {cycle}: {report:?}");
                if report.checkpoint.is_some() {
                    checkpointed_cycles += 1;
                }
            }
            Background::Expired | Background::ExpirationHandler => {
                assert!(report.deadline_expired, "cycle {cycle}: {report:?}");
                assert_eq!(
                    report.cancelled_writes,
                    WRITERS as u32 + 1,
                    "cycle {cycle}: {report:?}"
                );
                assert_eq!(report.checkpoint, None);
                // The 60 s budget was cut short by the expiration handler.
                assert!(
                    report.elapsed_micros < 30_000_000,
                    "cycle {cycle}: {report:?}"
                );
                expired_cycles += 1;
            }
            Background::ResumeDuringDrain => {
                // The resume made the stuck writes stale: they left without the deadline expiring.
                assert!(!report.deadline_expired, "cycle {cycle}: {report:?}");
                assert!(report.resumed_during_drain);
                assert_eq!(report.phase, Phase::Resuming);
            }
        }
        if let Some(batch) = stuck_batch {
            let result = batch.join().expect("batch thread");
            match mode {
                Background::ResumeDuringDrain => assert!(
                    matches!(result, Err(CacheError::StaleGeneration { .. })),
                    "cycle {cycle}: {result:?}"
                ),
                _ => assert!(
                    matches!(result, Err(CacheError::Interrupted)),
                    "cycle {cycle}: {result:?}"
                ),
            }
        }

        // QUIESCENT point: hold workers, let the other process go, then nothing of this cache may hold the file.
        h.gate().hold = true;
        h.wait_until("workers out of the cache", |gate| gate.in_op == 0);
        if let Some(blocker) = blocker {
            blocker.release();
        }
        assert_eq!(h.cache.open_connection_count(), 0, "cycle {cycle}");
        assert_eq!(h.cache.active_transaction_count(), 0, "cycle {cycle}");
        assert_eq!(
            open_descriptors_under(dir.path()),
            Vec::<PathBuf>::new(),
            "cycle {cycle}: descriptors still open"
        );
        probe.assert_unlocked(&db, cycle);
        if mode != Background::ResumeDuringDrain {
            assert_eq!(h.cache.phase(), Phase::Quiescent);
            // Late work during suspension is refused without reopening the file.
            let late = h.cache.write(
                g,
                WriteClass::Essential,
                append("coord", coord_expected.cursor_seq, &["suspended"]),
            );
            assert!(
                matches!(late, Err(CacheError::Suspended)),
                "cycle {cycle}: {late:?}"
            );
            assert_eq!(h.cache.open_connection_count(), 0);
        }

        // RESUME.
        generation = g + 1;
        if mode != Background::ResumeDuringDrain {
            assert_eq!(
                h.cache.resume_writes(generation),
                LifecycleOutcome::Applied,
                "cycle {cycle}"
            );
        }
        assert_eq!(h.cache.phase(), Phase::Resuming);
        // Late completions and lifecycle events from the previous generation.
        let stale = format!("stale-{cycle}");
        let late = h.cache.write(
            g,
            WriteClass::Essential,
            append("coord", coord_expected.cursor_seq, &[&stale]),
        );
        assert!(
            matches!(late, Err(CacheError::StaleGeneration { .. })),
            "cycle {cycle}: {late:?}"
        );
        stale_payloads.push(stale.into_bytes());
        assert!(matches!(
            h.cache.load_scope(g, ReadClass::Required, "coord"),
            Err(CacheError::StaleGeneration { .. })
        ));
        assert_eq!(h.cache.pause_writes(g), LifecycleOutcome::Stale);
        assert_eq!(
            h.cache.quiesce_and_close(g, 0).outcome,
            QuiesceOutcome::Stale
        );
        assert_eq!(
            h.cache.open_connection_count(),
            0,
            "cycle {cycle}: stale calls reopened nothing"
        );

        // Recovery: consistent file, coordinator scope exactly as last acknowledged, every acknowledged delta there.
        let violations = h.cache.verify_consistency(generation).expect("verify");
        assert!(violations.is_empty(), "cycle {cycle}: {violations:?}");
        assert_eq!(h.cache.phase(), Phase::Active);
        let coord = h
            .cache
            .load_scope(generation, ReadClass::Required, "coord")
            .expect("coord")
            .value
            .expect("coord");
        assert_eq!(
            coord, coord_expected,
            "cycle {cycle}: coordinator scope after recovery"
        );
        check_acknowledged(&h, generation, cycle);
        assert_eq!(
            h.torn_reads.load(Ordering::SeqCst),
            0,
            "cycle {cycle}: a reader saw a cursor ahead of its baseline"
        );

        let mut gate = h.gate();
        gate.hold = false;
        gate.published += 1;
        h.cv.notify_all();
    }

    {
        let mut gate = h.gate();
        gate.stop = true;
        h.cv.notify_all();
    }
    for worker in workers {
        worker.join().expect("worker");
    }
    assert_eq!(
        expired_cycles, 7,
        "expired drains: cycles 4, 9, 19, 24, 34, 39, 49"
    );
    assert!(
        checkpointed_cycles > 0,
        "no clean drain had time for a PASSIVE checkpoint"
    );
    let no_stale = no_stale_payload_committed(&h, generation, &stale_payloads);
    assert!(no_stale, "a write stamped with an old generation committed");
    let final_report = h.cache.quiesce_and_close(generation, 1_000);
    assert_eq!(final_report.open_connections_after, 0);
    probe.assert_unlocked(&db, CYCLES);
    probe.stop();
}

fn check_acknowledged(h: &Harness, generation: u64, cycle: u64) {
    let acked = h.acked.lock().expect("acked");
    for scope in WORKER_SCOPES {
        let snap = h
            .cache
            .load_scope(generation, ReadClass::Required, scope)
            .expect("load")
            .value
            .expect("scope");
        assert!(snapshot_is_whole(&snap), "cycle {cycle}: {scope} torn");
        let stored: HashMap<u64, &[u8]> = snap
            .deltas
            .iter()
            .map(|d| (d.seq, d.payload.as_slice()))
            .collect();
        let expected: HashMap<u64, &[u8]> = acked
            .get(scope)
            .into_iter()
            .flatten()
            .map(|(seq, payload)| (*seq, payload.as_slice()))
            .collect();
        // Exactly the acknowledged deltas: none lost, and none committed behind an error reply (Interrupted,
        // StaleGeneration, Busy). Workers are held here, so every acknowledgement is already recorded.
        assert_eq!(
            stored, expected,
            "cycle {cycle}: {scope} differs from its acknowledged deltas"
        );
        assert!(snap.generation <= generation);
    }
}

fn no_stale_payload_committed(h: &Harness, generation: u64, stale: &[Vec<u8>]) -> bool {
    let scopes = h
        .cache
        .list_scopes(generation, ReadClass::Required)
        .expect("list")
        .value;
    scopes.iter().all(|scope| {
        let snap = h
            .cache
            .load_scope(generation, ReadClass::Required, scope)
            .expect("load")
            .value
            .expect("scope");
        !stale.contains(&snap.baseline)
            && snap.deltas.iter().all(|d| !stale.contains(&d.payload))
            && snap
                .deltas
                .iter()
                .all(|d| !d.payload.starts_with(b"torn") && !d.payload.starts_with(b"suspended"))
            && snap.baseline != b"coord-torn"
    })
}
