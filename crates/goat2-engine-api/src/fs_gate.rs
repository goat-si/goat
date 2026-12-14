//! Bounded filesystem probes for request paths (P0 2026-12-05, macmini).
//!
//! A folder whose reads never return (a wedged USB volume, a stuck NFS or FUSE mount, or on macOS
//! an open that waits for a privacy (TCC) approval nobody answers) must never park an async
//! runtime worker: on macmini one parked worker per peer panel request stopped `/health` and
//! every peer request until SIGKILL. Every probe of a thread's folder on a request path runs here:
//! off the workers, bounded in time, a few at a time per folder, and a folder that timed out
//! answers "not responding" at once for a while instead of stacking more stuck threads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How long one probe of a folder may take before the request answers "not responding".
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// At most this many probes of one folder run at once, so a stuck folder holds at most this many
/// blocking threads however many requests name it.
pub const PROBES_PER_FOLDER: usize = 2;

/// At most this many probes run at once on the whole host (all folders): half of tokio's default
/// blocking pool, so stuck folders can never use it all up.
pub const PROBES_IN_FLIGHT: usize = 256;

/// Ordinary probes fail fast for this long while a timed-out probe remains parked.
pub const NOT_RESPONDING_BACKOFF: Duration = Duration::from_secs(30);

/// Why a bounded probe gave up.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FsGateError {
    /// A running probe missed its deadline, or an earlier stall prevented this check.
    #[error("The workspace folder is not responding ({path}): {reason}. Try again later.",
        reason = if *.cached { "an earlier folder check is still pending" } else { "the disk, network share or permission prompt did not answer within 5 seconds" })]
    NotResponding { path: String, cached: bool },
    /// Too many probes waited for this folder (or for the host) to finish in time.
    #[error(
        "The workspace folder is busy ({path}): too many folder checks are waiting. Try again shortly."
    )]
    Busy { path: String },
}

/// A folder that is answering "not responding" right now (diagnostics, host status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotRespondingFolder {
    pub path: PathBuf,
    /// When the oldest unresolved probe started.
    pub since: SystemTime,
    /// Probes running longer than [PROBE_TIMEOUT] (each holds one blocking thread).
    pub stuck_probes: usize,
}

/// A probe of a folder that has started and not returned.
struct Running {
    started: Instant,
    wall: SystemTime,
    /// Its caller's deadline passed: stuck from then on, whatever its own start time says.
    backoff_until: Option<Instant>,
    /// A newer workspace read succeeded. Keep this run and both permits until it exits.
    superseded: bool,
}

impl Running {
    fn stuck(&self, now: Instant) -> bool {
        !self.superseded
            && (self.backoff_until.is_some()
                || now.saturating_duration_since(self.started) >= PROBE_TIMEOUT)
    }
}

struct Folder {
    permits: Arc<Semaphore>,
    /// Probes of this folder running now, by op id.
    running: HashMap<u64, Running>,
    /// Admitted probes still waiting for a permit: the folder (and its semaphore) stays while any
    /// wait, so a pruned and re-created entry can never let more than [PROBES_PER_FOLDER] run.
    waiting: usize,
}

impl Folder {
    fn new() -> Self {
        Self {
            permits: Arc::new(Semaphore::new(PROBES_PER_FOLDER)),
            running: HashMap::new(),
            waiting: 0,
        }
    }

    /// Probes whose caller's deadline passed, and probes running longer than the bound (also the
    /// ones whose caller went away before its deadline, a cancelled request): none goes unnoticed.
    fn stuck(&self, now: Instant) -> impl Iterator<Item = (u64, &Running)> {
        self.running
            .iter()
            .filter_map(move |(&id, run)| run.stuck(now).then_some((id, run)))
    }

    fn not_responding(&self, now: Instant) -> bool {
        self.stuck(now).next().is_some()
    }

    fn idle(&self, now: Instant) -> bool {
        self.running.is_empty()
            && self.waiting == 0
            && !self.not_responding(now)
            && self.permits.available_permits() == PROBES_PER_FOLDER
    }
}

/// One probe's progress; changed only under the gate's lock.
struct Op {
    id: u64,
    started: AtomicBool,
    finished: AtomicBool,
}

impl Op {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            started: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        }
    }
}

struct Folders {
    map: HashMap<PathBuf, Folder>,
    /// Idle folders are dropped when the map grows past this (then it doubles from what is left).
    prune_at: usize,
}

impl Folders {
    /// Drop idle folders (none running, waiting, held or marked).
    fn prune(&mut self, now: Instant) {
        self.map.retain(|_, folder| !folder.idle(now));
        self.prune_at = (self.map.len() * 2).max(256);
    }
}

struct Gate {
    folders: Mutex<Folders>,
    in_flight: Arc<Semaphore>,
}

/// Called (outside the gate's lock) each time a probe of a folder times out; the host logs it.
static NOT_RESPONDING_HOOK: OnceLock<fn(&Path)> = OnceLock::new();

/// Bumped each time a folder starts or stops answering "not responding" (a probe timed out, or a
/// stuck probe returned), so the host can refresh what it shows people (host_status).
fn changes() -> &'static tokio::sync::watch::Sender<u64> {
    static CHANGES: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();
    CHANGES.get_or_init(|| tokio::sync::watch::channel(0).0)
}

fn changed() {
    changes().send_modify(|n| *n = n.wrapping_add(1));
}

/// Wakes on every change of [not_responding_folders] (a backoff that runs out wakes nobody: poll
/// while the list is not empty).
pub fn watch_changes() -> tokio::sync::watch::Receiver<u64> {
    changes().subscribe()
}

/// Install the host's "folder not responding" notice (the first install wins). The gate lives
/// in this layer-0 crate so every host crate (checkpoint included) can bound its folder probes;
/// logging stays with the host.
pub fn on_not_responding(hook: fn(&Path)) {
    let _ = NOT_RESPONDING_HOOK.set(hook);
}

fn gate() -> &'static Gate {
    static GATE: OnceLock<Gate> = OnceLock::new();
    GATE.get_or_init(|| Gate {
        folders: Mutex::new(Folders {
            map: HashMap::new(),
            prune_at: 256,
        }),
        in_flight: Arc::new(Semaphore::new(PROBES_IN_FLIGHT)),
    })
}

fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, Folders> {
        self.folders.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A recovery never queues for the folder. It can use only a spare permit.
    fn admit(&self, key: &Path, workspace: bool) -> Result<Admission, FsGateError> {
        let now = Instant::now();
        let mut folders = self.lock();
        if folders.map.len() >= folders.prune_at {
            folders.prune(now);
        }
        let folder = folders
            .map
            .entry(key.to_path_buf())
            .or_insert_with(Folder::new);
        let mut recovery = None;
        let mut reserved = None;
        if let Some((id, run)) = folder.stuck(now).next() {
            let until = run
                .backoff_until
                .unwrap_or(run.started + PROBE_TIMEOUT + NOT_RESPONDING_BACKOFF);
            if !workspace && now < until {
                return Err(cached(key));
            }
            reserved = Some(
                folder
                    .permits
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| cached(key))?,
            );
            recovery = Some(id);
        }
        folder.waiting += 1;
        Ok(Admission {
            key: key.to_path_buf(),
            permits: folder.permits.clone(),
            recovery,
            reserved,
        })
    }

    fn admitted(&self, key: &Path) {
        if let Some(folder) = self.lock().map.get_mut(key) {
            folder.waiting = folder.waiting.saturating_sub(1);
        }
    }

    /// The answer when the deadline passed before the probe could start.
    fn late(&self, key: &Path) -> FsGateError {
        let now = Instant::now();
        if self
            .lock()
            .map
            .get(key)
            .is_some_and(|folder| folder.not_responding(now))
        {
            cached(key)
        } else {
            FsGateError::Busy { path: display(key) }
        }
    }

    fn started(&self, key: &Path, op: &Op, recovery: Option<u64>) -> Result<(), FsGateError> {
        let mut folders = self.lock();
        let folder = folders
            .map
            .get_mut(key)
            .ok_or_else(|| FsGateError::Busy { path: display(key) })?;
        let now = Instant::now();
        // A different probe may have stalled while this one waited in either queue.
        if folder.stuck(now).any(|(id, _)| Some(id) != recovery) {
            return Err(cached(key));
        }
        op.started.store(true, Ordering::SeqCst);
        folder.running.insert(
            op.id,
            Running {
                started: now,
                wall: SystemTime::now(),
                backoff_until: None,
                superseded: false,
            },
        );
        Ok(())
    }

    fn finished(&self, key: &Path, op: &Op) {
        let mut folders = self.lock();
        op.finished.store(true, Ordering::SeqCst);
        let was_stuck = folders
            .map
            .get_mut(key)
            .and_then(|folder| folder.running.remove(&op.id))
            .is_some_and(|run| run.stuck(Instant::now()));
        drop(folders);
        if was_stuck {
            changed();
        }
    }

    fn recovered(&self, key: &Path, id: u64) {
        let mut folders = self.lock();
        if let Some(run) = folders
            .map
            .get_mut(key)
            .and_then(|folder| folder.running.get_mut(&id))
        {
            run.superseded = true;
            drop(folders);
            changed();
        }
    }

    /// The deadline passed: a started probe marks the folder not responding for the backoff.
    /// `None` when the probe finished in the meantime (its result is ready).
    fn timed_out(&self, key: &Path, op: &Op) -> Option<FsGateError> {
        let mut folders = self.lock();
        if op.finished.load(Ordering::SeqCst) {
            return None;
        }
        let Some(run) = folders
            .map
            .get_mut(key)
            .and_then(|folder| folder.running.get_mut(&op.id))
        else {
            return Some(FsGateError::Busy { path: display(key) });
        };
        run.backoff_until = Some(Instant::now() + NOT_RESPONDING_BACKOFF);
        drop(folders);
        changed();
        if let Some(hook) = NOT_RESPONDING_HOOK.get() {
            hook(key);
        }
        Some(FsGateError::NotResponding {
            path: display(key),
            cached: false,
        })
    }
}

fn cached(key: &Path) -> FsGateError {
    FsGateError::NotResponding {
        path: display(key),
        cached: true,
    }
}

/// An admitted probe waiting for its folder's permit; dropped once it holds one (or gave up).
struct Admission {
    recovery: Option<u64>,
    reserved: Option<OwnedSemaphorePermit>,
    key: PathBuf,
    permits: Arc<Semaphore>,
}

impl Drop for Admission {
    fn drop(&mut self) {
        gate().admitted(&self.key);
    }
}

/// Aborts the queued blocking task when the caller stops waiting before it started (a timeout
/// while the blocking pool is saturated, or a cancelled request), so it never runs later holding
/// permits for nobody.
struct AbortUnstarted {
    handle: tokio::task::AbortHandle,
    op: Arc<Op>,
}

impl Drop for AbortUnstarted {
    fn drop(&mut self) {
        if !self.op.started.load(Ordering::SeqCst) {
            self.handle.abort();
        }
    }
}

/// Runs the probe's bookkeeping when the blocking closure ends, also when it panics.
struct Finish {
    recovery: Option<u64>,
    key: PathBuf,
    op: Arc<Op>,
}

impl Drop for Finish {
    fn drop(&mut self) {
        gate().finished(&self.key, &self.op);
    }
}

/// Run a blocking filesystem probe of `path` off the async workers, bounded by [PROBE_TIMEOUT].
///
/// At most [PROBES_PER_FOLDER] probes of one folder (and [PROBES_IN_FLIGHT] on the host) run at
/// once. A probe that does not return in time marks the folder not responding: later probes of it
/// answer [FsGateError::NotResponding] at once until the stuck probe returns or its backoff ends.
pub async fn probe<T, F>(path: impl AsRef<Path>, f: F) -> Result<T, FsGateError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    probe_inner(path.as_ref(), f, None).await
}

/// A workspace preflight (including Retry) can check a reconnected folder during backoff.
/// Only a timely, successful read by a live caller proves an older stall is stale.
pub async fn probe_workspace<F>(path: &Path, f: F) -> Result<std::io::Result<()>, FsGateError>
where
    F: FnOnce() -> std::io::Result<()> + Send + 'static,
{
    probe_inner(path, f, Some(Result::is_ok)).await
}

async fn probe_inner<T, F>(
    path: &Path,
    f: F,
    success: Option<fn(&T) -> bool>,
) -> Result<T, FsGateError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let gate = gate();
    let key = path.to_path_buf();
    let deadline = tokio::time::Instant::now() + PROBE_TIMEOUT;
    let mut admission = gate.admit(&key, success.is_some())?;
    let recovery = admission.recovery;
    let folder_permit = match admission.reserved.take() {
        Some(permit) => permit,
        None => match tokio::time::timeout_at(deadline, admission.permits.clone().acquire_owned())
            .await
        {
            Ok(Ok(permit)) => permit,
            _ => return Err(gate.late(&key)),
        },
    };
    drop(admission);
    let slot = match tokio::time::timeout_at(deadline, gate.in_flight.clone().acquire_owned()).await
    {
        Ok(Ok(slot)) => slot,
        _ => return Err(gate.late(&key)),
    };
    let op = Arc::new(Op::new());
    let finish = Finish {
        recovery,
        key: key.clone(),
        op: op.clone(),
    };
    let mut task = tokio::task::spawn_blocking(move || run(finish, (folder_permit, slot), f));
    let _abort_unstarted = AbortUnstarted {
        handle: task.abort_handle(),
        op: op.clone(),
    };
    let joined = match tokio::time::timeout_at(deadline, &mut task).await {
        Ok(joined) => joined,
        Err(_) => match gate.timed_out(&key, &op) {
            Some(err) => return Err(err),
            None => task.await,
        },
    };
    match joined {
        Ok(result) => {
            let value = result?;
            if let Some(id) = recovery
                && success.is_some_and(|ok| ok(&value))
                && tokio::time::Instant::now() <= deadline
            {
                gate.recovered(&key, id);
            }
            Ok(value)
        }
        Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
        Err(_) => Err(FsGateError::Busy {
            path: display(&key),
        }),
    }
}

/// [probe] for a caller that cannot await: blocks the calling thread for at most [PROBE_TIMEOUT]
/// while the probe runs on its own thread. Async request paths use [probe].
pub fn probe_blocking<T, F>(path: impl AsRef<Path>, f: F) -> Result<T, FsGateError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let gate = gate();
    let key = path.as_ref().to_path_buf();
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut admission = gate.admit(&key, false)?;
    let recovery = admission.recovery;
    let acquire = |semaphore: &Arc<Semaphore>| -> Option<OwnedSemaphorePermit> {
        let mut pause = Duration::from_millis(1);
        loop {
            match semaphore.clone().try_acquire_owned() {
                Ok(permit) => return Some(permit),
                Err(tokio::sync::TryAcquireError::Closed) => return None,
                Err(tokio::sync::TryAcquireError::NoPermits) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return None;
                    }
                    std::thread::sleep(pause.min(deadline - now));
                    pause = (pause * 2).min(Duration::from_millis(50));
                }
            }
        }
    };
    let Some(folder_permit) = admission
        .reserved
        .take()
        .or_else(|| acquire(&admission.permits))
    else {
        return Err(gate.late(&key));
    };
    drop(admission);
    let Some(slot) = acquire(&gate.in_flight) else {
        return Err(gate.late(&key));
    };
    let op = Arc::new(Op::new());
    let finish = Finish {
        recovery,
        key: key.clone(),
        op: op.clone(),
    };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let job = move || {
        let _ = tx.send(run(finish, (folder_permit, slot), f));
    };
    // Inside a runtime the probe takes a pooled blocking thread (aborted when this call stops
    // waiting before it started); elsewhere a thread of its own.
    let _abort_unstarted = match tokio::runtime::Handle::try_current() {
        Ok(handle) => Some(AbortUnstarted {
            handle: handle.spawn_blocking(job).abort_handle(),
            op: op.clone(),
        }),
        Err(_) => {
            if std::thread::Builder::new()
                .name("goat2-fs-probe".into())
                .spawn(job)
                .is_err()
            {
                return Err(FsGateError::Busy {
                    path: display(&key),
                });
            }
            None
        }
    };
    let wait = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(wait) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => match gate.timed_out(&key, &op) {
            Some(err) => Err(err),
            None => rx.recv().map_err(|_| FsGateError::Busy {
                path: display(&key),
            })?,
        },
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(FsGateError::Busy {
            path: display(&key),
        }),
    }
}

fn run<T>(
    finish: Finish,
    permits: (OwnedSemaphorePermit, OwnedSemaphorePermit),
    f: impl FnOnce() -> T,
) -> Result<T, FsGateError> {
    gate().started(&finish.key, &finish.op, finish.recovery)?;
    maybe_block(&finish.key);
    let value = f();
    drop(finish);
    drop(permits);
    Ok(value)
}

/// Whether `path` has an unresolved stall, even if a recovery check can run.
pub fn is_not_responding(path: impl AsRef<Path>) -> bool {
    let now = Instant::now();
    gate()
        .lock()
        .map
        .get(path.as_ref())
        .is_some_and(|folder| folder.not_responding(now))
}

/// Every folder with an unresolved stall, oldest first.
pub fn not_responding_folders() -> Vec<NotRespondingFolder> {
    let now = Instant::now();
    let mut out: Vec<NotRespondingFolder> = gate()
        .lock()
        .map
        .iter()
        .filter_map(|(path, folder)| {
            let since = folder.stuck(now).map(|(_, run)| run.wall).min()?;
            Some(NotRespondingFolder {
                path: path.clone(),
                since,
                stuck_probes: folder.stuck(now).count(),
            })
        })
        .collect();
    out.sort_by_key(|f| f.since);
    out
}

/// Test hook: a folder whose probes block until released, standing in for a hung disk.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct State {
        released: bool,
        entered: usize,
        parked: usize,
    }

    type Shared = Arc<(Mutex<State>, Condvar)>;

    fn registry() -> &'static Mutex<Vec<(PathBuf, Shared)>> {
        static REGISTRY: OnceLock<Mutex<Vec<(PathBuf, Shared)>>> = OnceLock::new();
        REGISTRY.get_or_init(Default::default)
    }

    /// Every probe of the prefix or a path inside it blocks until this is released or dropped.
    pub struct StuckFolder {
        prefix: PathBuf,
        shared: Shared,
    }

    /// Make every probe of `prefix` (and below) hang until the returned guard is released.
    pub fn stick(prefix: &Path) -> StuckFolder {
        let shared: Shared = Arc::default();
        registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((prefix.to_path_buf(), shared.clone()));
        StuckFolder {
            prefix: prefix.to_path_buf(),
            shared,
        }
    }

    impl StuckFolder {
        /// How many probes reached the folder so far.
        pub fn entered(&self) -> usize {
            self.shared
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entered
        }

        /// How many probes are blocked in the folder right now.
        pub fn parked(&self) -> usize {
            self.shared
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .parked
        }

        /// Wait (bounded) until at least `n` probes have reached the folder.
        pub fn wait_entered(&self, n: usize, limit: Duration) -> bool {
            let deadline = Instant::now() + limit;
            let (lock, cvar) = &*self.shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            while state.entered < n {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                state = cvar
                    .wait_timeout(state, deadline - now)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            true
        }

        /// Let every blocked probe return; later probes no longer block.
        pub fn release(&self) {
            let (lock, cvar) = &*self.shared;
            lock.lock().unwrap_or_else(|e| e.into_inner()).released = true;
            cvar.notify_all();
        }
    }

    impl Drop for StuckFolder {
        fn drop(&mut self) {
            self.release();
            registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(p, s)| !(p == &self.prefix && Arc::ptr_eq(s, &self.shared)));
        }
    }

    /// Called right before a probe touches `path`: blocks while a stuck folder covers it.
    pub(crate) fn maybe_block(path: &Path) {
        let shared = registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(prefix, s)| {
                path.starts_with(prefix) && !s.0.lock().unwrap_or_else(|e| e.into_inner()).released
            })
            .map(|(_, s)| s.clone());
        let Some(shared) = shared else {
            return;
        };
        let (lock, cvar) = &*shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.entered += 1;
        state.parked += 1;
        cvar.notify_all();
        while !state.released {
            state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.parked -= 1;
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) use test_hooks::maybe_block;

#[cfg(not(any(test, feature = "test-support")))]
#[inline(always)]
pub(crate) fn maybe_block(_path: &std::path::Path) {}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::test_hooks::stick;
    use super::*;

    /// A fresh folder under the system temp folder, removed on drop (this crate has no tempfile).
    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "goat2-fs-gate-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    fn is_dir(path: &Path) -> impl FnOnce() -> bool + Send + 'static {
        let path = path.to_path_buf();
        move || path.is_dir()
    }

    /// Six requests for a folder that never answers: the one worker keeps serving, every request
    /// answers within the bound, at most PROBES_PER_FOLDER threads stay parked, and the next
    /// request answers at once.
    #[test]
    fn a_stuck_folder_answers_in_time_and_holds_few_threads() {
        let rt = runtime();
        let dir = TestDir::new();
        let stuck = dir.path().join("stuck");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&stuck).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let folder = stick(&stuck);
        let started = Instant::now();
        let (tx, rx) = mpsc::channel();
        for _ in 0..6 {
            let (tx, stuck) = (tx.clone(), stuck.clone());
            rt.spawn(async move {
                let _ = tx.send(probe(&stuck, is_dir(&stuck)).await);
            });
        }
        // Wait (bounded) until a probe is parked in the folder, then arm the deadlines below.
        assert!(folder.wait_entered(1, Duration::from_secs(10)));
        let (other_tx, other_rx) = mpsc::channel();
        let probe_other = other.clone();
        rt.spawn(async move {
            let _ = other_tx.send(probe(&probe_other, is_dir(&probe_other)).await);
        });
        assert_eq!(
            other_rx.recv_timeout(Duration::from_secs(3)),
            Ok(Ok(true)),
            "another folder must answer while one is stuck"
        );
        let mut not_responding = 0;
        for _ in 0..6 {
            let answer = rx
                .recv_timeout(
                    (PROBE_TIMEOUT + Duration::from_secs(10)).saturating_sub(started.elapsed()),
                )
                .expect("a probe of the stuck folder never answered");
            match answer {
                Err(FsGateError::NotResponding { .. }) => not_responding += 1,
                Err(FsGateError::Busy { .. }) => {}
                Ok(value) => panic!("a stuck probe answered {value}"),
            }
        }
        assert!(not_responding >= 1);
        assert!(
            folder.parked() <= PROBES_PER_FOLDER,
            "{} parked",
            folder.parked()
        );
        assert!(is_not_responding(&stuck));
        let listed = not_responding_folders();
        assert!(
            listed
                .iter()
                .any(|f| f.path == stuck && f.stuck_probes >= 1),
            "{listed:?}"
        );

        let again = Instant::now();
        let answer = rt.block_on(probe(&stuck, is_dir(&stuck)));
        assert!(
            matches!(answer, Err(FsGateError::NotResponding { .. })),
            "{answer:?}"
        );
        assert!(
            again.elapsed() < Duration::from_secs(1),
            "{:?}",
            again.elapsed()
        );

        // A late response clears its own backoff and lets an immediate retry run.
        drop(folder);
        let deadline = Instant::now() + Duration::from_secs(10);
        while not_responding_folders()
            .iter()
            .any(|f| f.path == stuck && f.stuck_probes > 0)
        {
            assert!(
                Instant::now() < deadline,
                "the released probes never returned"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!is_not_responding(&stuck));
        assert_eq!(rt.block_on(probe(&stuck, is_dir(&stuck))), Ok(true));
        rt.shutdown_timeout(Duration::from_secs(5));
    }

    /// The blocking form, called from plain threads and from inside a runtime, is bounded the same.
    #[test]
    fn probe_blocking_is_bounded_too() {
        let dir = TestDir::new();
        let stuck = dir.path().join("stuck");
        std::fs::create_dir_all(&stuck).unwrap();
        assert_eq!(probe_blocking(&stuck, is_dir(&stuck)), Ok(true));
        let folder = stick(&stuck);
        let started = Instant::now();
        let (tx, rx) = mpsc::channel();
        for _ in 0..4 {
            let (tx, stuck) = (tx.clone(), stuck.clone());
            std::thread::spawn(move || {
                let _ = tx.send(probe_blocking(&stuck, is_dir(&stuck)));
            });
        }
        assert!(folder.wait_entered(1, Duration::from_secs(10)));
        for _ in 0..4 {
            let answer = rx
                .recv_timeout(
                    (PROBE_TIMEOUT + Duration::from_secs(10)).saturating_sub(started.elapsed()),
                )
                .expect("a blocking probe of the stuck folder never answered");
            assert!(answer.is_err(), "{answer:?}");
        }
        assert!(
            folder.parked() <= PROBES_PER_FOLDER,
            "{} parked",
            folder.parked()
        );
        let rt = runtime();
        let again = Instant::now();
        let inside = rt.block_on(async {
            let stuck = stuck.clone();
            tokio::task::spawn_blocking(move || probe_blocking(&stuck, is_dir(&stuck)))
                .await
                .unwrap()
        });
        assert!(
            matches!(inside, Err(FsGateError::NotResponding { .. })),
            "{inside:?}"
        );
        assert!(again.elapsed() < Duration::from_secs(1));
        drop(folder);
        rt.shutdown_timeout(Duration::from_secs(5));
    }

    /// A request cancelled while its probe hangs still leaves the folder marked once the probe
    /// outlives the bound, so later requests answer at once instead of waiting for a permit.
    #[test]
    fn a_cancelled_request_still_marks_its_stuck_folder() {
        let rt = runtime();
        let dir = TestDir::new();
        let stuck = dir.path().join("stuck");
        std::fs::create_dir_all(&stuck).unwrap();
        let folder = stick(&stuck);
        let probe_path = stuck.clone();
        let task = rt.spawn(async move { probe(&probe_path, is_dir(&probe_path)).await });
        assert!(folder.wait_entered(1, Duration::from_secs(10)));
        task.abort();
        let entered = Instant::now();
        assert!(!is_not_responding(&stuck), "not marked before the bound");
        let deadline = entered + PROBE_TIMEOUT + Duration::from_secs(10);
        while !is_not_responding(&stuck) {
            assert!(
                Instant::now() < deadline,
                "the abandoned stuck probe was never noticed"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let again = Instant::now();
        let answer = rt.block_on(probe(&stuck, is_dir(&stuck)));
        assert!(
            matches!(answer, Err(FsGateError::NotResponding { .. })),
            "{answer:?}"
        );
        assert!(again.elapsed() < Duration::from_secs(1));
        drop(folder);
        rt.shutdown_timeout(Duration::from_secs(5));
    }

    #[test]
    fn recovery_rechecks_queued_work_and_uses_only_the_spare_slot() {
        let rt = runtime();
        let dir = TestDir::new();
        let key = dir.path();
        // Hold a real permit and advance the first probe to its deadline without sleeping.
        let old = Op::new();
        let first = gate().admit(key, false).unwrap();
        let _permit = first.permits.clone().try_acquire_owned().unwrap();
        let queued = gate().admit(key, false).unwrap();
        gate().started(key, &old, None).unwrap();
        gate().timed_out(key, &old).unwrap();
        assert_eq!(
            gate().started(key, &Op::new(), queued.recovery),
            Err(cached(key))
        );
        drop(queued);
        assert_eq!(probe_blocking(key, || true), Err(cached(key)));
        let retry = gate().admit(key, true).unwrap();
        assert_eq!(first.permits.available_permits(), 0);
        assert!(matches!(
            gate().admit(key, true),
            Err(FsGateError::NotResponding { cached: true, .. })
        ));
        drop(retry);
        // Neither an OS error nor a panic certifies that the workspace is readable.
        let failed = rt.block_on(probe_workspace(key, || {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }));
        assert_eq!(
            failed.unwrap().unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert!(is_not_responding(key));
        let path = key.to_owned();
        let panic = rt.block_on(async {
            tokio::spawn(async move { probe_workspace(&path, || panic!("failed recovery")).await })
                .await
        });
        assert!(panic.unwrap_err().is_panic());
        assert!(is_not_responding(key));

        gate()
            .lock()
            .map
            .get_mut(key)
            .unwrap()
            .running
            .get_mut(&old.id)
            .unwrap()
            .backoff_until = Some(Instant::now());
        assert_eq!(probe_blocking(key, || true), Ok(true));
        let changes = watch_changes();
        rt.block_on(probe_workspace(key, || Ok(())))
            .unwrap()
            .unwrap();
        assert!(changes.has_changed().unwrap());
        assert!(!is_not_responding(key));
        assert_eq!(first.permits.available_permits(), PROBES_PER_FOLDER - 1);
        assert_eq!(rt.block_on(probe(key, || true)), Ok(true));
        gate().finished(key, &old);
    }

    #[test]
    fn a_cancelled_or_late_recovery_cannot_retire_an_older_stall() {
        let rt = runtime();
        let dir = TestDir::new();
        let key = dir.path();
        let old = Op::new();
        let first = gate().admit(key, false).unwrap();
        let _permit = first.permits.clone().try_acquire_owned().unwrap();
        gate().started(key, &old, None).unwrap();
        gate().timed_out(key, &old).unwrap();

        for cancel in [true, false] {
            let folder = stick(key);
            let path = key.to_owned();
            let task = rt.spawn(async move { probe_workspace(&path, || Ok(())).await });
            assert!(folder.wait_entered(1, Duration::from_secs(10)));
            if cancel {
                task.abort();
                assert!(rt.block_on(task).unwrap_err().is_cancelled());
            } else {
                assert!(matches!(
                    rt.block_on(task).unwrap(),
                    Err(FsGateError::NotResponding { cached: false, .. })
                ));
            }
            folder.release();
            // The released closure has finished its bookkeeping once its permit is free.
            let _returned = rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(10), first.permits.acquire())
                    .await
                    .unwrap()
                    .unwrap()
            });
            assert!(is_not_responding(key));
        }
        gate().finished(key, &old);
    }

    /// An admitted probe keeps its folder through a prune: a re-admission shares the same permits,
    /// so no prune can let more than PROBES_PER_FOLDER probes of one folder run.
    #[test]
    fn a_prune_keeps_folders_with_admitted_probes() {
        let dir = TestDir::new();
        let path = dir.path().join("admitted");
        let admission = gate().admit(&path, false).unwrap();
        gate().lock().prune(Instant::now());
        let again = gate().admit(&path, false).unwrap();
        assert!(Arc::ptr_eq(&admission.permits, &again.permits));
        drop((admission, again));
        gate().lock().prune(Instant::now());
        assert!(
            !gate().lock().map.contains_key(&path),
            "idle once nobody waits"
        );
    }

    /// With the blocking pool full, a probe that never started answers Busy, is aborted (it never
    /// runs later), gives its permits back, and the folder is not marked.
    #[test]
    fn a_probe_that_never_started_is_aborted_and_releases_its_folder() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = TestDir::new();
        let path = dir.path().to_path_buf();
        // Occupy the only blocking thread until released, and wait until it holds it.
        let (hold_tx, hold_rx) = mpsc::channel::<()>();
        let (busy_tx, busy_rx) = mpsc::channel::<()>();
        rt.spawn_blocking(move || {
            let _ = busy_tx.send(());
            let _ = hold_rx.recv();
        });
        busy_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let ran_probe = ran.clone();
        let answer = rt.block_on(probe(&path, move || {
            ran_probe.store(true, Ordering::SeqCst)
        }));
        assert!(
            matches!(answer, Err(FsGateError::Busy { .. })),
            "{answer:?}"
        );
        assert!(
            !is_not_responding(&path),
            "a probe that never ran marks nothing"
        );
        let _ = hold_tx.send(());
        // The freed thread must not run the abandoned probe; a new probe of the folder runs.
        assert_eq!(rt.block_on(probe(&path, is_dir(&path))), Ok(true));
        assert!(!ran.load(Ordering::SeqCst), "the abandoned probe ran later");
        let permits = gate()
            .lock()
            .map
            .get(&path)
            .map(|f| f.permits.available_permits());
        assert!(
            permits.is_none_or(|p| p == PROBES_PER_FOLDER),
            "{permits:?}"
        );
        rt.shutdown_timeout(Duration::from_secs(5));
    }

    /// A probe's own panic reaches its caller and leaves no stuck mark or held permit behind.
    #[test]
    fn a_panicking_probe_releases_its_folder() {
        let rt = runtime();
        let dir = TestDir::new();
        let path = dir.path().to_path_buf();
        for _ in 0..PROBES_PER_FOLDER + 1 {
            let path = path.clone();
            let joined = rt.block_on(async move {
                tokio::spawn(
                    async move { probe(&path, || -> bool { panic!("probe panic") }).await },
                )
                .await
            });
            assert!(joined.unwrap_err().is_panic());
        }
        assert_eq!(rt.block_on(probe(&path, is_dir(&path))), Ok(true));
        assert!(!is_not_responding(&path));
        rt.shutdown_timeout(Duration::from_secs(5));
    }
}
