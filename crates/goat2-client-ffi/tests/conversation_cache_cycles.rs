//! 50 suspension cycles through the conversation cache facade (Part 12 P12-15), driven the way the native lifecycle
//! drives it: resign, background (20 ms drain), sometimes the expiration handler racing the drain, return, active.
//! Two writer threads (baselines and appended deltas, optional and essential) and two readers run throughout; on
//! some cycles another process holds the write lock, so the drain reaches its deadline with a write in flight.
//!
//! At every quiescent point: no connection and no transaction in the facade's counters, no descriptor of the
//! database files in this process, and a child process (F_GETLK, the only view that sees this process's POSIX
//! locks) sees no lock on the db, -wal or -shm file; positive control each cycle: the same probe sees the open
//! cache's -shm lock. After every return: the generation moved by exactly one, the file is consistent, and every
//! scope holds exactly its acknowledged writes (none lost, none refused-but-committed). Readers never see a torn
//! scope.
//!
//! Child processes are this test binary re-run with --exact and a role variable (scrubbed environment); each
//! proves it started (a ready line) before the test relies on it.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use goat2_client_ffi::{
    CacheLifecycleOutcome, CachePhase, CacheQuiesceOutcome, CacheQuiesceReport, CacheReadClass,
    CacheWriteClass, CacheWriteOp, CachedDelta, CachedScope, ConversationCache,
    ConversationCacheError, default_conversation_cache_config,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ROLE_ENV: &str = "GOAT2_CLIENT_FFI_CACHE_TEST_ROLE";
const DB_ENV: &str = "GOAT2_CLIENT_FFI_CACHE_TEST_DB";
const CYCLES: u64 = 50;
const WRITERS: usize = 2;
const READERS: usize = 2;
/// Bound for every wait on another thread or process to prove progress.
const PROOF: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------------------------------------------
// Child roles.

/// Lock probe: answers "probe <path>" with "PROBE free|absent|locked <type> <pid>" (F_GETLK, F_WRLCK, whole file).
#[test]
fn ffi_cache_lock_probe_child() {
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

/// Another process (an extension) holding the write lock of the same file.
#[test]
fn ffi_cache_lock_blocker_child() {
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
    // SAFETY: the descriptor is open for the call and fl is a valid, exclusively borrowed flock.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut fl) };
    if rc != 0 {
        return format!("error {}", std::io::Error::last_os_error());
    }
    if fl.l_type == libc::F_UNLCK as libc::c_short {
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

    /// The next line containing prefix, from the prefix on (libtest may print "test <name> ... " in front).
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
        let probe = ChildProc::spawn("probe", db, "ffi_cache_lock_probe_child");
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
        let blocker = ChildProc::spawn("blocker", db, "ffi_cache_lock_blocker_child");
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

/// Descriptors of this process that point into dir (macOS: /dev/fd + F_GETPATH; Linux: /proc/self/fd).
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
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes (NUL-terminated) into buf; a closed fd only fails.
    let rc = unsafe { libc::fcntl(fd, libc::F_GETPATH, buf.as_mut_ptr()) };
    if rc == -1 {
        return None;
    }
    let len = buf.iter().position(|b| *b == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len])))
}

// ---------------------------------------------------------------------------------------------------------------
// Workers.

/// What one scope must hold: exactly its acknowledged writes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Acked {
    baseline_seq: u64,
    baseline: Vec<u8>,
    deltas: Vec<(u64, Vec<u8>)>,
}

#[derive(Default)]
struct Park {
    requested: bool,
    parked: usize,
}

struct Harness {
    cache: Arc<ConversationCache>,
    stop: AtomicBool,
    park: Mutex<Park>,
    park_cv: Condvar,
    acked: Mutex<HashMap<String, Acked>>,
    acknowledged: AtomicU64,
    refusals: AtomicU64,
    reads: AtomicU64,
    torn: AtomicU64,
    unexpected: Mutex<Vec<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Harness {
    /// Blocks while the main thread has the workers parked.
    fn checkpoint(&self) {
        let mut park = lock(&self.park);
        if !park.requested {
            return;
        }
        park.parked += 1;
        self.park_cv.notify_all();
        while park.requested && !self.stop.load(Ordering::SeqCst) {
            park = self
                .park_cv
                .wait(park)
                .unwrap_or_else(PoisonError::into_inner);
        }
        park.parked -= 1;
    }

    fn park_workers(&self, workers: usize) {
        let mut park = lock(&self.park);
        park.requested = true;
        let deadline = Instant::now() + PROOF;
        while park.parked < workers {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "workers never parked");
            park = self
                .park_cv
                .wait_timeout(park, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn unpark_workers(&self) {
        lock(&self.park).requested = false;
        self.park_cv.notify_all();
    }

    fn refused(&self, what: &str, err: &ConversationCacheError) {
        if is_lifecycle_refusal(err) {
            self.refusals.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(1));
        } else {
            lock(&self.unexpected).push(format!("{what}: {err:?}"));
        }
    }
}

fn is_lifecycle_refusal(err: &ConversationCacheError) -> bool {
    matches!(
        err,
        ConversationCacheError::Paused
            | ConversationCacheError::Suspended
            | ConversationCacheError::StaleGeneration { .. }
            | ConversationCacheError::Interrupted
            | ConversationCacheError::Busy { .. }
    )
}

/// Applies an acknowledged log write to what the scope must hold.
type AckFn = Box<dyn Fn(&mut Acked)>;

fn writer_loop(h: &Harness, id: usize) {
    let base = format!("w{id}-base");
    let log = format!("w{id}-log");
    let mut next_base = 1u64;
    let mut log_cursor: Option<u64> = None;
    let mut round = 0u64;
    while !h.stop.load(Ordering::SeqCst) {
        h.checkpoint();
        round += 1;
        let class = if round.is_multiple_of(3) {
            CacheWriteClass::Essential
        } else {
            CacheWriteClass::Optional
        };
        let generation = h.cache.generation();
        let payload = format!("{base}:{next_base}:g{generation}").into_bytes();
        match h.cache.write(
            generation,
            class,
            CacheWriteOp::ReplaceBaseline {
                scope: base.clone(),
                seq: next_base,
                payload: payload.clone(),
            },
        ) {
            Ok(_) => {
                lock(&h.acked).insert(
                    base.clone(),
                    Acked {
                        baseline_seq: next_base,
                        baseline: payload,
                        deltas: Vec::new(),
                    },
                );
                next_base += 1;
                h.acknowledged.fetch_add(1, Ordering::SeqCst);
            }
            Err(err) => h.refused("baseline", &err),
        }

        let generation = h.cache.generation();
        let (op, ack): (CacheWriteOp, AckFn) = match log_cursor {
            Some(cursor) if !round.is_multiple_of(40) => {
                let count = 1 + round % 3;
                let deltas: Vec<CachedDelta> = (1..=count)
                    .map(|k| CachedDelta {
                        seq: cursor + k,
                        payload: format!("{log}:{}:g{generation}", cursor + k).into_bytes(),
                    })
                    .collect();
                let kept: Vec<(u64, Vec<u8>)> =
                    deltas.iter().map(|d| (d.seq, d.payload.clone())).collect();
                (
                    CacheWriteOp::AppendDeltas {
                        scope: log.clone(),
                        expected_cursor: cursor,
                        deltas,
                    },
                    Box::new(move |acked: &mut Acked| acked.deltas.extend(kept.iter().cloned())),
                )
            }
            // First write, and every 40th round: compact the log into a new baseline at its cursor.
            cursor => {
                let seq = cursor.unwrap_or(0);
                let payload = format!("{log}:base:{seq}:g{generation}").into_bytes();
                let kept = payload.clone();
                (
                    CacheWriteOp::ReplaceBaseline {
                        scope: log.clone(),
                        seq,
                        payload,
                    },
                    Box::new(move |acked: &mut Acked| {
                        *acked = Acked {
                            baseline_seq: seq,
                            baseline: kept.clone(),
                            deltas: Vec::new(),
                        }
                    }),
                )
            }
        };
        match h.cache.write(generation, class, op) {
            Ok(_) => {
                let mut acked = lock(&h.acked);
                let entry = acked.entry(log.clone()).or_insert(Acked {
                    baseline_seq: 0,
                    baseline: Vec::new(),
                    deltas: Vec::new(),
                });
                ack(entry);
                log_cursor = Some(entry.baseline_seq + entry.deltas.len() as u64);
                h.acknowledged.fetch_add(1, Ordering::SeqCst);
            }
            Err(err) => h.refused("log", &err),
        }
    }
}

fn snapshot_is_whole(snap: &CachedScope) -> bool {
    snap.cursor_seq == snap.baseline_seq + snap.deltas.len() as u64
        && snap
            .deltas
            .iter()
            .enumerate()
            .all(|(i, d)| d.seq == snap.baseline_seq + 1 + i as u64)
}

fn reader_loop(h: &Harness, id: usize) {
    let mut round = 0u64;
    while !h.stop.load(Ordering::SeqCst) {
        h.checkpoint();
        round += 1;
        let scope = match round % 4 {
            0 => "w0-base",
            1 => "w0-log",
            2 => "w1-base",
            _ => "w1-log",
        };
        let class = if (round + id as u64).is_multiple_of(2) {
            CacheReadClass::Required
        } else {
            CacheReadClass::Speculative
        };
        match h
            .cache
            .load_scope(h.cache.generation(), class, scope.to_owned())
        {
            Ok(Some(snap)) => {
                h.reads.fetch_add(1, Ordering::SeqCst);
                if !snapshot_is_whole(&snap) {
                    h.torn.fetch_add(1, Ordering::SeqCst);
                }
            }
            Ok(None) => {}
            Err(err) => h.refused("read", &err),
        }
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PROOF;
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Every acknowledged write is in the file, and nothing else is.
fn check_acknowledged(h: &Harness, cycle: u64) {
    let generation = h.cache.generation();
    assert_eq!(
        h.cache.verify_consistency(generation).expect("verify"),
        vec![],
        "cycle {cycle}: inconsistent file"
    );
    let acked = lock(&h.acked).clone();
    for (scope, want) in acked {
        let snap = h
            .cache
            .load_scope(generation, CacheReadClass::Required, scope.clone())
            .expect("load")
            .unwrap_or_else(|| panic!("cycle {cycle}: acknowledged scope {scope} is gone"));
        let got = Acked {
            baseline_seq: snap.baseline_seq,
            baseline: snap.baseline.clone(),
            deltas: snap
                .deltas
                .iter()
                .map(|d| (d.seq, d.payload.clone()))
                .collect(),
        };
        assert_eq!(got, want, "cycle {cycle}: scope {scope}");
        assert!(snapshot_is_whole(&snap));
    }
}

fn assert_quiescent(report: &CacheQuiesceReport, cycle: u64, what: &str) {
    assert_eq!(
        (
            report.open_connections_after,
            report.active_transactions_after,
            report.close_failures
        ),
        (0, 0, 0),
        "cycle {cycle}: {what}: {report:?}"
    );
}

#[test]
fn fifty_suspension_cycles_hold_no_lock_and_lose_no_acknowledged_write() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("conversations.sqlite");
    let cache = ConversationCache::new(
        db.to_string_lossy().into_owned(),
        default_conversation_cache_config(),
    )
    .expect("new");
    assert!(!db.exists());
    let h = Arc::new(Harness {
        cache: cache.clone(),
        stop: AtomicBool::new(false),
        park: Mutex::new(Park::default()),
        park_cv: Condvar::new(),
        acked: Mutex::new(HashMap::new()),
        acknowledged: AtomicU64::new(0),
        refusals: AtomicU64::new(0),
        reads: AtomicU64::new(0),
        torn: AtomicU64::new(0),
        unexpected: Mutex::new(Vec::new()),
    });
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    for id in 0..WRITERS {
        let h = h.clone();
        workers.push(thread::spawn(move || writer_loop(&h, id)));
    }
    for id in 0..READERS {
        let h = h.clone();
        workers.push(thread::spawn(move || reader_loop(&h, id)));
    }

    let mut probe: Option<Probe> = None;
    let mut cancelled_total = 0u32;
    let mut joined_expirations = 0u32;
    for cycle in 0..CYCLES {
        // Active: every writer gets work through before the app leaves.
        let before = h.acknowledged.load(Ordering::SeqCst);
        wait_for("writes while active", || {
            h.acknowledged.load(Ordering::SeqCst) >= before + 4 * WRITERS as u64
        });
        assert!(cache.open_connection_count() >= 1, "cycle {cycle}: open");
        let probe = probe.get_or_insert_with(|| Probe::start(&db));
        // Positive control: the probe sees the open cache's -shm lock.
        let shm = &db_files(&db)[2];
        let state = probe.state(shm);
        assert!(
            state.starts_with("locked"),
            "cycle {cycle}: the probe must see the open cache's lock, saw {state}"
        );

        // Some cycles: another process holds the write lock, so a write is in flight when the drain starts.
        let blocker = (cycle % 10 == 5).then(|| {
            let blocker = Blocker::lock(&db);
            wait_for("a write waiting on the other process", || {
                cache.stats().pending_writes >= 1
            });
            blocker
        });

        let generation = cache.generation();
        let resign = cache.will_resign_active();
        assert_eq!(resign.generation, generation);

        // Odd cycles: the background task's expiration handler races the drain.
        let expiration = (cycle % 2 == 1).then(|| {
            let cache = cache.clone();
            thread::spawn(move || {
                wait_for("the background call", || {
                    matches!(cache.phase(), CachePhase::Draining | CachePhase::Quiescent)
                });
                cache.background_time_expiring()
            })
        });
        let report = cache.did_enter_background();
        assert_quiescent(&report, cycle, "background");
        assert!(
            matches!(
                report.outcome,
                CacheQuiesceOutcome::Closed | CacheQuiesceOutcome::Joined
            ),
            "cycle {cycle}: {report:?}"
        );
        if let Some(expiration) = expiration {
            let late = expiration.join().expect("expiration thread");
            assert_quiescent(&late, cycle, "expiration");
            assert!(
                matches!(
                    late.outcome,
                    CacheQuiesceOutcome::Closed
                        | CacheQuiesceOutcome::Joined
                        | CacheQuiesceOutcome::AlreadyQuiescent
                ),
                "cycle {cycle}: {late:?}"
            );
            if late.outcome == CacheQuiesceOutcome::Joined
                || report.outcome == CacheQuiesceOutcome::Joined
            {
                joined_expirations += 1;
            }
        }
        if let Some(blocker) = blocker {
            // A joining call reports the drain it joined, so this report carries the drain's counts either way.
            cancelled_total += report.cancelled_writes;
            blocker.release();
        }
        assert_eq!(cache.phase(), CachePhase::Quiescent, "cycle {cycle}");
        assert_eq!(cache.open_connection_count(), 0, "cycle {cycle}");
        assert_eq!(cache.active_transaction_count(), 0, "cycle {cycle}");
        assert_eq!(
            open_descriptors_under(dir.path()),
            Vec::<PathBuf>::new(),
            "cycle {cycle}: descriptors left"
        );
        probe.assert_unlocked(&db, cycle);
        assert_eq!(
            cache.write(
                generation,
                CacheWriteClass::Essential,
                CacheWriteOp::RemoveScope {
                    scope: "w0-base".to_owned()
                }
            ),
            Err(ConversationCacheError::Suspended),
            "cycle {cycle}: nothing is admitted while quiescent"
        );

        // Return: one generation step, then a consistent file holding every acknowledged write.
        let back = cache.will_enter_foreground();
        assert_eq!(
            (back.generation, back.outcome),
            (generation + 1, CacheLifecycleOutcome::Applied),
            "cycle {cycle}"
        );
        let active = cache.did_become_active();
        assert_eq!(
            (active.generation, active.outcome),
            (generation + 1, CacheLifecycleOutcome::NoChange),
            "cycle {cycle}"
        );
        h.park_workers(WRITERS + READERS);
        check_acknowledged(&h, cycle);
        h.unpark_workers();
        assert_eq!(*lock(&h.unexpected), Vec::<String>::new(), "cycle {cycle}");
    }

    h.stop.store(true, Ordering::SeqCst);
    h.unpark_workers();
    for worker in workers {
        worker.join().expect("worker");
    }
    h.park_workers(0);
    check_acknowledged(&h, CYCLES);
    h.unpark_workers();
    let closed = cache.shutdown();
    assert_quiescent(&closed, CYCLES, "close");
    assert_eq!(cache.phase(), CachePhase::Closed);
    assert_eq!(open_descriptors_under(dir.path()), Vec::<PathBuf>::new());
    let mut probe = probe.expect("probe");
    probe.assert_unlocked(&db, CYCLES);
    probe.stop();

    assert_eq!(cache.generation(), 1 + CYCLES);
    assert_eq!(*lock(&h.unexpected), Vec::<String>::new());
    assert_eq!(
        h.torn.load(Ordering::SeqCst),
        0,
        "a reader saw a torn scope"
    );
    assert!(h.reads.load(Ordering::SeqCst) > 0);
    assert!(
        h.refusals.load(Ordering::SeqCst) > 0,
        "the lifecycle never refused work"
    );
    assert!(
        cancelled_total >= 1,
        "no drain reached its deadline with a write in flight"
    );
    assert!(joined_expirations >= 1, "no expiration joined a drain");
}
