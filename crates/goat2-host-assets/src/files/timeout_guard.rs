//! Bounded blocking I/O timeouts and session-scoped timed-out-path suppression for workspace
//! file reads and searches on slow or wedged NFS/FUSE mounts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use super::paths;

/// Default bounded timeout for a single workspace file read.
pub const DEFAULT_FILE_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Default outer wall-clock bound for a workspace search pass (strictly above `SCAN_TIMEOUT` = 15s
/// so healthy large walks settle cleanly on their inner deadline without tripping outer timeout).
pub const DEFAULT_SEARCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Default TTL for suppressed timed-out paths so retries recover after a transient mount stall.
pub const DEFAULT_SUPPRESSION_TTL: Duration = Duration::from_secs(60);
/// Maximum timed-out paths retained per session suppressor (FIFO eviction).
pub const MAX_SUPPRESSED_PATHS: usize = 2048;
/// Maximum concurrent bounded filesystem operations host-wide so wedged NFS/FUSE threads stay capped.
pub const MAX_IN_FLIGHT_BOUNDED_OPS: usize = 64;
/// Maximum stuck (already-timed-out) workers allowed per workspace root before further calls on
/// that root fail fast with [`BoundedOpError::Busy`]. Healthy in-flight operations are bounded
/// only by [`MAX_IN_FLIGHT_BOUNDED_OPS`] so concurrent work under `$HOME` is never throttled.
pub const MAX_STUCK_PER_SCOPE: usize = 4;

/// Why a bounded workspace file or search operation did not complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedOpError {
    /// The path (or an ancestor directory) already timed out recently in this session; failed fast.
    Suppressed,
    /// The operation exceeded its bounded deadline and the active path was recorded as suppressed.
    TimedOut,
    /// Too many bounded filesystem operations are parked (globally or stuck on this workspace root),
    /// or the blocking pool could not start the work in time.
    Busy,
    /// The worker exited without producing a value.
    Disconnected,
}

#[derive(Default)]
struct SuppressorState {
    entries: HashMap<PathBuf, Instant>,
    order: VecDeque<PathBuf>,
    /// Number of currently stuck (timed-out, not-yet-exited) workers keyed by workspace root.
    scope_stuck: HashMap<PathBuf, usize>,
}

impl SuppressorState {
    fn prune_expired(&mut self, now: Instant) {
        self.entries.retain(|_, expires_at| *expires_at > now);
        self.order.retain(|p| self.entries.contains_key(p));
    }
}

/// Session-scoped registry of paths that timed out on disk/network I/O so subsequent reads or
/// searches on those paths fail fast for a bounded TTL without spawning additional hung threads.
pub struct TimedOutPathSuppressor {
    state: Arc<Mutex<SuppressorState>>,
    max_entries: usize,
    ttl: Duration,
    in_flight: Arc<AtomicUsize>,
    max_in_flight: usize,
    max_stuck_per_scope: usize,
}

impl Default for TimedOutPathSuppressor {
    fn default() -> Self {
        Self::new()
    }
}

impl TimedOutPathSuppressor {
    pub fn new() -> Self {
        Self::with_config(
            MAX_SUPPRESSED_PATHS,
            MAX_IN_FLIGHT_BOUNDED_OPS,
            MAX_STUCK_PER_SCOPE,
            DEFAULT_SUPPRESSION_TTL,
        )
    }

    pub fn with_limits(max_entries: usize, max_in_flight: usize) -> Self {
        Self::with_config(
            max_entries,
            max_in_flight,
            max_in_flight.clamp(1, MAX_STUCK_PER_SCOPE),
            DEFAULT_SUPPRESSION_TTL,
        )
    }

    pub fn with_config(
        max_entries: usize,
        max_in_flight: usize,
        max_stuck_per_scope: usize,
        ttl: Duration,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(SuppressorState::default())),
            max_entries: max_entries.max(1),
            ttl: ttl.max(Duration::from_millis(1)),
            in_flight: Arc::new(AtomicUsize::new(0)),
            max_in_flight: max_in_flight.max(1),
            max_stuck_per_scope: max_stuck_per_scope.max(1),
        }
    }

    /// Process-session default suppressor shared by free-function workspace read/search helpers
    /// and `FilesService::shared()`.
    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<TimedOutPathSuppressor>> = OnceLock::new();
        SHARED.get_or_init(|| Arc::new(Self::new())).clone()
    }

    fn normalize_key(path: &Path) -> PathBuf {
        paths::lexical(path)
    }

    /// Records `path` as timed out for [`Self::ttl`] (bounded FIFO).
    pub fn record_timed_out(&self, path: impl AsRef<Path>) {
        let key = Self::normalize_key(path.as_ref());
        if key.as_os_str().is_empty() {
            return;
        }
        let now = Instant::now();
        let expires_at = now + self.ttl;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.prune_expired(now);
        if let Some(slot) = state.entries.get_mut(&key) {
            *slot = expires_at;
            return;
        }
        while state.entries.len() >= self.max_entries {
            if let Some(oldest) = state.order.pop_front() {
                state.entries.remove(&oldest);
            } else {
                break;
            }
        }
        state.entries.insert(key.clone(), expires_at);
        state.order.push_back(key);
    }

    /// True when `path` itself or any ancestor directory is currently suppressed in this session.
    pub fn is_suppressed(&self, path: impl AsRef<Path>) -> bool {
        let key = Self::normalize_key(path.as_ref());
        if key.as_os_str().is_empty() {
            return false;
        }
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.prune_expired(now);
        if state.entries.is_empty() {
            return false;
        }
        key.ancestors()
            .any(|ancestor| state.entries.contains_key(ancestor))
    }

    /// Removes one previously suppressed path.
    pub fn unsuppress(&self, path: impl AsRef<Path>) -> bool {
        Self::unsuppress_in(&self.state, path.as_ref())
    }

    fn unsuppress_in(state_arc: &Mutex<SuppressorState>, path: &Path) -> bool {
        let key = Self::normalize_key(path);
        let mut state = state_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.entries.remove(&key).is_some() {
            state.order.retain(|p| p != &key);
            true
        } else {
            false
        }
    }

    /// Clears all suppressed paths in this session.
    pub fn clear(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.entries.clear();
        state.order.clear();
    }

    pub fn suppressed_count(&self) -> usize {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.prune_expired(now);
        state.entries.len()
    }

    pub(crate) fn snapshot(&self) -> HashSet<PathBuf> {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.prune_expired(now);
        state.entries.keys().cloned().collect()
    }

    fn try_acquire_slot(
        &self,
        scope: &Path,
    ) -> Option<(InFlightGuard, Arc<AtomicBool>, Arc<AtomicBool>)> {
        let scope_key = Self::normalize_key(scope);
        {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state
                .scope_stuck
                .get(&scope_key)
                .is_some_and(|&stuck| stuck >= self.max_stuck_per_scope)
            {
                return None;
            }
        }
        let max_global = self.max_in_flight;
        self.in_flight
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < max_global).then_some(n + 1)
            })
            .ok()?;
        let marked_stuck = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let guard = InFlightGuard {
            global: self.in_flight.clone(),
            state: self.state.clone(),
            scope: scope_key,
            marked_stuck: marked_stuck.clone(),
            finished: finished.clone(),
        };
        Some((guard, marked_stuck, finished))
    }

    /// Runs a blocking operation targeting `target_path` with a bounded wall-clock timeout,
    /// isolating stuck workers by `target_path`'s parent directory.
    pub fn run_bounded<T, F>(
        &self,
        target_path: &Path,
        timeout: Duration,
        op: F,
    ) -> Result<T, BoundedOpError>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let scope = target_path.parent().unwrap_or(target_path);
        self.run_bounded_inner(scope, target_path, None, true, timeout, op)
    }

    /// Like [`Self::run_bounded`] with an explicit workspace root `scope_root` for stuck-worker
    /// isolation (so sibling workspaces under `$HOME` never interfere with one another).
    pub fn run_bounded_in_scope<T, F>(
        &self,
        scope_root: &Path,
        target_path: &Path,
        timeout: Duration,
        op: F,
    ) -> Result<T, BoundedOpError>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.run_bounded_inner(scope_root, target_path, None, true, timeout, op)
    }

    /// Like [`Self::run_bounded`] for multi-file searches: only records `*active_path` when a
    /// specific file was actively being read at timeout (never suppressing the whole workspace root
    /// just because a large healthy walk took long).
    pub fn run_bounded_tracking<T, F>(
        &self,
        scope_root: &Path,
        active_path: Option<Arc<Mutex<Option<PathBuf>>>>,
        timeout: Duration,
        op: F,
    ) -> Result<T, BoundedOpError>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.run_bounded_inner(scope_root, scope_root, active_path, false, timeout, op)
    }

    fn run_bounded_inner<T, F>(
        &self,
        scope_root: &Path,
        fallback_path: &Path,
        active_path: Option<Arc<Mutex<Option<PathBuf>>>>,
        record_fallback_on_timeout: bool,
        timeout: Duration,
        op: F,
    ) -> Result<T, BoundedOpError>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        if self.is_suppressed(fallback_path) {
            return Err(BoundedOpError::Suppressed);
        }
        let Some((slot, marked_stuck, finished)) = self.try_acquire_slot(scope_root) else {
            return Err(BoundedOpError::Busy);
        };
        let deadline = Instant::now() + timeout;
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let (tx, rx) = mpsc::sync_channel(1);
        let recorded_on_timeout: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
        let recorded_for_worker = recorded_on_timeout.clone();
        let state_for_worker = self.state.clone();
        let finished_for_worker = finished.clone();
        let job = move || {
            let _slot = slot;
            let _ = started_tx.send(());
            let value = op();
            {
                // Linearize with the timeout path under `state`: either the waiter already
                // recorded a key (we unsuppress it here), or we mark `finished` first so the
                // waiter sees `finished == true` and does not insert a stale suppression.
                let mut state = state_for_worker
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                finished_for_worker.store(true, Ordering::Release);
                if let Some(key) = recorded_for_worker
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    let norm = Self::normalize_key(&key);
                    if state.entries.remove(&norm).is_some() {
                        state.order.retain(|p| p != &norm);
                    }
                }
            }
            let _ = tx.send(value);
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn_blocking(job);
            }
            Err(_) => {
                if std::thread::Builder::new()
                    .name("goat2-file-timeout".into())
                    .spawn(job)
                    .is_err()
                {
                    return Err(BoundedOpError::Busy);
                }
            }
        }
        // Share one total deadline across queue start and execution so an attempt never waits 2x,
        // and never suppress a healthy path if the blocking pool could not start the job in time.
        let start_wait = deadline.saturating_duration_since(Instant::now());
        match started_rx.recv_timeout(start_wait) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(BoundedOpError::Busy);
            }
        }
        let exec_wait = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(exec_wait) {
            Ok(value) => Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let record = active_path
                    .as_ref()
                    .and_then(|cur| {
                        cur.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .clone()
                    })
                    .or_else(|| record_fallback_on_timeout.then(|| fallback_path.to_path_buf()));
                self.record_timeout_if_unfinished(
                    scope_root,
                    record.as_deref(),
                    &recorded_on_timeout,
                    &marked_stuck,
                    &finished,
                );
                Err(BoundedOpError::TimedOut)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(BoundedOpError::Disconnected),
        }
    }

    fn record_timeout_if_unfinished(
        &self,
        scope: &Path,
        record_path: Option<&Path>,
        recorded_on_timeout: &Mutex<Option<PathBuf>>,
        marked_stuck: &AtomicBool,
        finished: &AtomicBool,
    ) {
        let scope_key = Self::normalize_key(scope);
        let now = Instant::now();
        let expires_at = now + self.ttl;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if finished.load(Ordering::Acquire) {
            return;
        }
        if !marked_stuck.swap(true, Ordering::AcqRel) {
            *state.scope_stuck.entry(scope_key).or_insert(0) += 1;
        }
        if let Some(path) = record_path {
            let key = Self::normalize_key(path);
            if !key.as_os_str().is_empty() {
                *recorded_on_timeout
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(key.clone());
                state.prune_expired(now);
                if let Some(slot) = state.entries.get_mut(&key) {
                    *slot = expires_at;
                } else {
                    while state.entries.len() >= self.max_entries {
                        if let Some(oldest) = state.order.pop_front() {
                            state.entries.remove(&oldest);
                        } else {
                            break;
                        }
                    }
                    state.entries.insert(key.clone(), expires_at);
                    state.order.push_back(key);
                }
            }
        }
    }
}

struct InFlightGuard {
    global: Arc<AtomicUsize>,
    state: Arc<Mutex<SuppressorState>>,
    scope: PathBuf,
    marked_stuck: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.global.fetch_sub(1, Ordering::AcqRel);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.finished.store(true, Ordering::Release);
        if self.marked_stuck.load(Ordering::Acquire)
            && let Some(count) = state.scope_stuck.get_mut(&self.scope)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.scope_stuck.remove(&self.scope);
            }
        }
    }
}

/// True when `path` or any ancestor directory is present in a previously captured suppressor set.
pub(crate) fn path_matches_suppressed_set(path: &Path, suppressed: &HashSet<PathBuf>) -> bool {
    if suppressed.is_empty() {
        return false;
    }
    let key = paths::lexical(path);
    key.ancestors()
        .any(|ancestor| suppressed.contains(ancestor))
}

/// Computes a non-I/O lexical target key for `(cwd, requested)` so suppressed paths can be
/// rejected before any `stat`/`canonicalize` syscall touches a hung NFS/FUSE mount.
pub(crate) fn lexical_target_key(cwd: &str, requested: &str) -> PathBuf {
    let trimmed = requested.trim();
    if trimmed.is_empty() {
        return paths::lexical(Path::new(cwd));
    }
    let req_path = if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        paths::expand_home(trimmed)
    } else {
        PathBuf::from(trimmed)
    };
    if req_path.is_absolute() {
        paths::lexical(&req_path)
    } else {
        paths::lexical(&Path::new(cwd).join(req_path))
    }
}

/// Bounded entry search with an explicit session-scoped timed-out-path suppressor and timeout.
pub fn search_entries_bounded(
    cache: &super::ignore_rules::IgnoreCache,
    input: &goat2_contracts::project_search::ProjectSearchEntriesInput,
    internal: Option<&Path>,
    suppressor: &TimedOutPathSuppressor,
    timeout: Duration,
) -> Result<goat2_contracts::project_search::ProjectSearchEntriesResult, super::search::SearchFailure>
{
    let target = PathBuf::from(input.cwd.as_str());
    let cache = cache.clone();
    let input = input.clone();
    let internal = internal.map(Path::to_path_buf);
    let inner_budget = timeout.min(super::search::SCAN_TIMEOUT);
    // Tracking with `active_path: None` never permanently suppresses a healthy workspace root on
    // a slow walk; explicit root suppression still fails fast via `is_suppressed`.
    suppressor
        .run_bounded_tracking(&target, None, timeout, move || {
            super::search::search_entries_direct(&cache, &input, internal.as_deref(), inner_budget)
        })
        .unwrap_or_else(|err| match err {
            BoundedOpError::Suppressed | BoundedOpError::TimedOut | BoundedOpError::Busy => {
                Err(super::search::SearchFailure::ScanTimedOut)
            }
            BoundedOpError::Disconnected => Err(super::search::SearchFailure::SearchFailed),
        })
}

/// Bounded content search with an explicit session-scoped timed-out-path suppressor and timeout.
pub fn search_contents_bounded(
    cache: &super::ignore_rules::IgnoreCache,
    input: &goat2_contracts::project_search::ProjectSearchContentsInput,
    internal: Option<&Path>,
    cancel: Option<&AtomicBool>,
    suppressor: &TimedOutPathSuppressor,
    timeout: Duration,
) -> Result<
    goat2_contracts::project_search::ProjectSearchContentsResult,
    super::search::SearchFailure,
> {
    if suppressor.is_suppressed(input.cwd.as_str()) {
        return Err(super::search::SearchFailure::ScanTimedOut);
    }
    let suppressed_snapshot = suppressor.snapshot();
    #[cfg(test)]
    if super::search_stream::toctou_hook::has_active_hook() {
        return super::search::search_contents_in_with_snapshot(
            cache,
            input,
            internal,
            cancel,
            None,
            Some(&suppressed_snapshot),
            None,
        );
    }
    if cancel.is_some() {
        return super::search::search_contents_in_with_snapshot(
            cache,
            input,
            internal,
            cancel,
            None,
            Some(&suppressed_snapshot),
            None,
        );
    }
    let target = PathBuf::from(input.cwd.as_str());
    let active_path = Arc::new(Mutex::new(None));
    let active_for_worker = active_path.clone();
    let cache = cache.clone();
    let input = input.clone();
    let internal = internal.map(Path::to_path_buf);
    let worker_cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_worker = worker_cancel.clone();
    let outcome = suppressor.run_bounded_tracking(&target, Some(active_path), timeout, move || {
        super::search::search_contents_in_with_snapshot(
            &cache,
            &input,
            internal.as_deref(),
            Some(&cancel_for_worker),
            None,
            Some(&suppressed_snapshot),
            Some(&active_for_worker),
        )
    });
    match outcome {
        Ok(res) => res,
        Err(BoundedOpError::Suppressed | BoundedOpError::TimedOut | BoundedOpError::Busy) => {
            worker_cancel.store(true, Ordering::Relaxed);
            Err(super::search::SearchFailure::ScanTimedOut)
        }
        Err(BoundedOpError::Disconnected) => {
            worker_cancel.store(true, Ordering::Relaxed);
            Err(super::search::SearchFailure::SearchFailed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Condvar;

    #[test]
    fn hung_operation_times_out_suppresses_and_unsuppresses_when_worker_finishes() {
        let suppressor = TimedOutPathSuppressor::new();
        let target = PathBuf::from("/mnt/hung-nfs/report.txt");
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_worker = gate.clone();

        let first = suppressor.run_bounded(&target, Duration::from_millis(250), move || {
            let (lock, cv) = &*gate_worker;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cv.wait(released).unwrap();
            }
            42
        });
        assert_eq!(first, Err(BoundedOpError::TimedOut));
        assert!(suppressor.is_suppressed(&target));

        // Second call must fail fast without executing the closure at all.
        let ran = Arc::new(AtomicBool::new(false));
        let ran_clone = ran.clone();
        let second = suppressor.run_bounded(&target, Duration::from_secs(5), move || {
            ran_clone.store(true, Ordering::SeqCst);
            7
        });
        assert_eq!(second, Err(BoundedOpError::Suppressed));
        assert!(!ran.load(Ordering::SeqCst));

        // Release parked worker; once its InFlightGuard drops, suppression is cleared.
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while suppressor.in_flight.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(suppressor.in_flight.load(Ordering::Acquire), 0);
        assert!(
            !suppressor.is_suppressed(&target),
            "late worker completion should unsuppress target"
        );
    }

    #[test]
    fn ancestor_suppression_blocks_nested_paths_and_fifo_bounds_capacity() {
        let suppressor = TimedOutPathSuppressor::with_limits(2, 4);
        suppressor.record_timed_out("/mnt/nfs-a");
        assert!(suppressor.is_suppressed("/mnt/nfs-a/sub/file.rs"));
        assert!(!suppressor.is_suppressed("/mnt/nfs-b/file.rs"));

        suppressor.record_timed_out("/mnt/nfs-b");
        suppressor.record_timed_out("/mnt/nfs-c");
        assert_eq!(suppressor.suppressed_count(), 2);
        assert!(!suppressor.is_suppressed("/mnt/nfs-a/sub/file.rs"));
        assert!(suppressor.is_suppressed("/mnt/nfs-b/file.rs"));
        assert!(suppressor.is_suppressed("/mnt/nfs-c/file.rs"));
    }

    #[test]
    fn tracking_timeout_records_active_file_only_and_never_suppresses_workspace_root() {
        let suppressor = TimedOutPathSuppressor::new();
        let root = PathBuf::from("/mnt/repo");
        let bad_file = root.join("hung.log");
        let active = Arc::new(Mutex::new(Some(bad_file.clone())));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_worker = gate.clone();

        let outcome = suppressor.run_bounded_tracking(
            &root,
            Some(active),
            Duration::from_millis(250),
            move || {
                let (lock, cv) = &*gate_worker;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
            },
        );
        assert_eq!(outcome, Err(BoundedOpError::TimedOut));
        assert!(suppressor.is_suppressed(&bad_file));
        assert!(!suppressor.is_suppressed(&root));

        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();

        let gate2 = Arc::new((Mutex::new(false), Condvar::new()));
        let gate2_worker = gate2.clone();
        let walk_timeout =
            suppressor.run_bounded_tracking(&root, None, Duration::from_millis(250), move || {
                let (lock, cv) = &*gate2_worker;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
            });
        assert_eq!(walk_timeout, Err(BoundedOpError::TimedOut));
        assert!(!suppressor.is_suppressed(&root));
        let (lock, cv) = &*gate2;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    #[test]
    fn stuck_per_scope_cap_isolates_wedged_workspace_without_throttling_healthy_siblings() {
        let suppressor = TimedOutPathSuppressor::with_config(16, 8, 1, Duration::from_secs(60));
        let wedged_root = Path::new("/Users/dev/mnt/nfs");
        let healthy_sibling = Path::new("/Users/dev/projects/app");
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_worker = gate.clone();

        let first = suppressor.run_bounded_in_scope(
            wedged_root,
            &wedged_root.join("a"),
            Duration::from_millis(250),
            move || {
                let (lock, cv) = &*gate_worker;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
            },
        );
        assert_eq!(first, Err(BoundedOpError::TimedOut));

        // Same wedged workspace root now has 1 stuck worker (cap = 1) -> Busy.
        let same_ws = suppressor.run_bounded_in_scope(
            wedged_root,
            &wedged_root.join("b"),
            Duration::from_secs(1),
            || 1,
        );
        assert_eq!(same_ws, Err(BoundedOpError::Busy));

        // Sibling workspace under the same `$HOME` is completely unaffected!
        let sibling = suppressor.run_bounded_in_scope(
            healthy_sibling,
            &healthy_sibling.join("lib.rs"),
            Duration::from_secs(1),
            || 99,
        );
        assert_eq!(sibling, Ok(99));

        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    #[test]
    fn bounded_file_read_and_search_fail_fast_or_skip_suppressed_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let healthy = root.join("ok.txt");
        let stalled = root.join("hung.txt");
        std::fs::write(&healthy, "needle in healthy file\n").unwrap();
        std::fs::write(&stalled, "needle in hung file\n").unwrap();

        let suppressor = TimedOutPathSuppressor::new();
        suppressor.record_timed_out(&stalled);

        let read_err = crate::files::file_io::read_with_scope_bounded(
            root.to_str().unwrap(),
            "hung.txt",
            false,
            None,
            None,
            None,
            1024 * 1024,
            &suppressor,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(read_err, crate::files::file_io::FileFailure::TimedOut);
        assert_eq!(read_err.tag(), "operation_timed_out");
        assert!(read_err.to_command_error().retryable);

        let ok_file = crate::files::file_io::read_with_scope_bounded(
            root.to_str().unwrap(),
            "ok.txt",
            false,
            None,
            None,
            None,
            1024 * 1024,
            &suppressor,
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(ok_file.contents.contains("needle in healthy file"));

        let search_input: goat2_contracts::project_search::ProjectSearchContentsInput =
            serde_json::from_value(serde_json::json!({
                "cwd": root.to_str().unwrap(),
                "query": "needle",
                "limit": 10,
                "caseSensitive": false,
                "wholeWord": false,
                "useRegex": false
            }))
            .unwrap();
        let result = search_contents_bounded(
            &crate::files::ignore_rules::IgnoreCache::default(),
            &search_input,
            None,
            None,
            &suppressor,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(result.matches.len(), 1);
        assert_eq!(result.matches[0].path.as_str(), "ok.txt");
        assert!(result.truncated);

        suppressor.record_timed_out(&root);
        let entry_input: goat2_contracts::project_search::ProjectSearchEntriesInput =
            serde_json::from_value(serde_json::json!({
                "cwd": root.to_str().unwrap(),
                "query": "ok",
                "limit": 10
            }))
            .unwrap();
        let entry_err = search_entries_bounded(
            &crate::files::ignore_rules::IgnoreCache::default(),
            &entry_input,
            None,
            &suppressor,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(entry_err, crate::files::search::SearchFailure::ScanTimedOut);
    }
}
