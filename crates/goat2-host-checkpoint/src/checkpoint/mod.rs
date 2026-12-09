//! Turn checkpoints and the Changes tab's diffs (lane P3-D, host module `checkpoint`).
//!
//! Before a thread's run starts, the working folder is captured as `turn/<n-1>` if that checkpoint
//! is missing (turn 0 before the first run); when the run ends, as `turn/<n>` (GOAT v1
//! `RunExecutionBaseline.ts`, `CheckpointService.ts:340-377` `captureBaseline`,
//! `CheckpointCaptureService.ts:97-133`). Checkpoints are git refs
//! `refs/goat/checkpoints/<base64url(threadId)>/turn/<n>` (v1 `checkpointing/Utils.ts:7-9`) in the
//! thread's own repository; the thread folder keeps a rebuildable index (`checkpoints/index.json`:
//! turn, run, commit, file list) so the Changes tab's first list needs no git call (PRD
//! part3/diff.md section 2 and 5).
//!
//! Lists come first (`vcs_diff`: paths, change types and counts), patches per opened file
//! (`vcs_patch`), cut at v1's 10,000,000 bytes.

pub mod authored;
mod branch_base;
pub mod capture;
mod commit_cache;
mod commit_diff;
pub mod diff;
pub mod git;
mod local_commits;
mod pr_scope;
pub mod restore;
mod reverts;
pub mod turn_start;

pub use pr_scope::{LinkedPullRequestBranches, LinkedPullRequests};
pub use restore::{RestoreCheckpointError, RestoredCheckpoint};

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    CheckpointFileTotals, CheckpointRestoreSafety, DIFF_FILE_CONTENTS_MAX_BYTES,
    DiffFileChangeType, DiffFileContents, DiffFileStat, DiffList, DiffListState, DiffPatch,
    DiffScope, RunId, ThreadId, TurnCheckpoint, limits::HOST_FRAME_MAX_BYTES,
};
use serde::{Deserialize, Serialize};

use capture::{CaptureError, CaptureInput, RUN_TRAILER, START_TRAILER};
use diff::{
    CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, DiffFormat, TurnDiffFile, batch_file_paths, checkpoint_ref,
    diff_checkpoints, is_git_import, parse_raw_numstat, restored_ref, thread_refs_prefix, undo_ref,
};
use git::{Git, GitError};

/// v1 `CheckpointService.ts:36` (`BASELINE_CAPTURE_BUDGET`).
pub const BASELINE_CAPTURE_BUDGET: Duration = Duration::from_secs(5);
/// The baseline budget a new service starts with. Test builds start with a long one, so a start
/// that must succeed never times out on a loaded machine (a Mac gate at load 80-117 timed out
/// git past 5 s, 2026-11-30); a test that wants a timeout sets a short budget and holds a lock,
/// so its start times out every time.
#[cfg(not(any(test, feature = "test-support")))]
const INITIAL_BASELINE_BUDGET: Duration = BASELINE_CAPTURE_BUDGET;
#[cfg(any(test, feature = "test-support"))]
const INITIAL_BASELINE_BUDGET: Duration = Duration::from_secs(60);
/// v1 `CheckpointService.ts:351-356`: baselines are skipped after this many timeouts in a row.
const BASELINE_TIMEOUTS_BEFORE_SKIP: u32 = 2;
/// The index keeps a turn's whole file list up to this many files, else totals only (v1 sends a
/// prefix with `OrchestrationV2CheckpointFileTotals`).
const INDEX_FILES_MAX: usize = 2_000;
/// Most paths one `vcs_patch` may ask for (schema bound too).
pub const PATCH_PATHS_MAX: usize = 2_000;

const INDEX_VERSION: u32 = 1;

/// `threads/<id>/checkpoints/index.json`: a cache of the thread's refs (rebuilt from them).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadIndex {
    v: u32,
    turns: Vec<IndexTurn>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexTurn {
    turn: u32,
    run_id: Option<RunId>,
    /// `ready`, `missing`, `error` (v1 checkpoint status).
    status: String,
    commit: Option<String>,
    captured_at: String,
    /// When the run's turn was reserved (its run order; refs alone carry only commit times).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reserved_at: Option<String>,
    /// The turn whose checkpoint is the folder this run started from (the previous run's own
    /// checkpoint, or a baseline taken at its start); `None`: unknown, so the turn has no list
    /// (final review r5). Also a `GOAT-Start-Turn` trailer on the run's checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<Vec<DiffFileStat>>,
    /// The same list with whitespace ignored (the WebSocket default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files_ws: Option<Vec<DiffFileStat>>,
    #[serde(default)]
    binary_stats: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_commits: Option<commit_cache::TurnCommits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totals: Option<CheckpointFileTotals>,
}

impl ThreadIndex {
    fn last_turn(&self) -> Option<u32> {
        self.turns.iter().map(|t| t.turn).max()
    }

    fn upsert(&mut self, entry: IndexTurn) {
        self.turns.retain(|t| t.turn != entry.turn);
        self.turns.push(entry);
        self.turns.sort_by_key(|t| t.turn);
    }
}

/// An entry's place in run order: when its run's turn was reserved, else when its checkpoint was
/// committed (milliseconds since the epoch; 0 when unknown).
fn run_order(entry: &IndexTurn) -> i64 {
    let at = entry.reserved_at.as_deref().unwrap_or(&entry.captured_at);
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|t| t.timestamp_millis())
        .unwrap_or(0)
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn totals(files: &[DiffFileStat]) -> CheckpointFileTotals {
    CheckpointFileTotals {
        count: files.len() as u32,
        additions: files
            .iter()
            .map(|f| f.additions)
            .fold(0, u32::saturating_add),
        deletions: files
            .iter()
            .map(|f| f.deletions)
            .fold(0, u32::saturating_add),
    }
}

fn is_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_relative_git_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= PATCH_PATH_MAX_BYTES
        && !path.contains('\0')
        && !path.starts_with('/')
        && !path.ends_with('/')
        && path
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Why a file in a thread's `checkpoints` folder (index, revert markers) was not written.
#[derive(Debug, thiserror::Error)]
pub enum CheckpointWriteError {
    /// The thread folder is gone (the store deleted the thread): nothing was written and the
    /// folder was not made again.
    #[error("the thread folder is gone")]
    ThreadGone,
    /// The thread store refused the write (goat2_win_store_write_gate): a read-only data folder,
    /// or the thread's hot log could not be checked. Nothing was written.
    #[error("the thread store refused the write")]
    Refused,
    #[error("checkpoint write i/o: {0}")]
    Io(#[from] std::io::Error),
}

/// Errors `vcs_patch` answers with (the WebSocket sends them as `error` frames).
#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the thread's folder is not a git repository")]
    NotRepository,
    #[error(transparent)]
    Git(#[from] GitError),
}

/// Errors `vcs_diff_file_contents` answers with (the WebSocket sends them as `error` frames).
#[derive(Debug, thiserror::Error)]
pub enum DiffFileContentsError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the thread's folder is not a git repository")]
    NotRepository,
    #[error("Diff file '{0}' exceeds the 1 MB expansion limit.")]
    TooLarge(String),
    #[error("Cannot expand binary file '{0}'.")]
    Binary(String),
    #[error(transparent)]
    Git(#[from] GitError),
}

type LiveInflightOutcome = Option<Result<String, ()>>;
type LiveInflightRx = tokio::sync::watch::Receiver<LiveInflightOutcome>;
type LiveInflightTx = tokio::sync::watch::Sender<LiveInflightOutcome>;

/// The workspace claim a file restore holds while it rewrites a folder (GOAT 1 #3703): the host
/// wires the worktree lease's restore hold here (`worktree::lease::try_restore`), so runs in the
/// folder or inside it, removals and other restores are kept out, and a restore does not start
/// while one of them is there. `Err` is a sentence for the person; dropping the box releases it.
pub type FolderClaim =
    Arc<dyn Fn(&Path) -> Result<Box<dyn std::any::Any + Send>, String> + Send + Sync>;

/// The thread store's write gate (`Store::with_thread_write_gate`, goat2_win_store_write_gate
/// decision 2): runs the write while the thread store holds the thread's lock and its hot log
/// passed the append's identity check, and answers false (without running it) when the store
/// refused. The host wires it at start; unset (unit tests) writes run ungated.
pub type ThreadWriteGate = Arc<dyn Fn(&ThreadId, &mut dyn FnMut()) -> bool + Send + Sync>;

/// Whether the host that owns this service still has its thread store (the host wires a weak
/// store probe at start). A seal checks it before each side effect, so a seal that outlives its
/// host never touches a work tree, ref or index a later host owns.
pub type HostAlive = Arc<dyn Fn() -> bool + Send + Sync>;

/// How long [CheckpointService::shutdown] waits for end-of-run seals before it stops them.
pub const SEAL_SHUTDOWN_WAIT: Duration = Duration::from_secs(10);
/// How long a stopped seal task gets to end after the stop (it ends at its next await).
const SEAL_STOP_WAIT: Duration = Duration::from_secs(2);

/// The checkpoint service: one per host.
pub struct CheckpointService {
    data_dir: PathBuf,
    locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// One index writer per thread (lock order: thread, then folder).
    thread_locks: Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<()>>>>,
    baseline_timeouts: Mutex<HashMap<PathBuf, u32>>,
    /// The run whose end capture is queued or running, per thread, and its done flag.
    pending: Mutex<HashMap<ThreadId, Pending>>,
    /// One writer at a time per thread index file (read, change, save).
    index_locks: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
    /// Folders seen not to be git work trees: their runs reserve no turn (no index file appears in
    /// the threads of a bot folder).
    not_repositories: Mutex<std::collections::HashSet<PathBuf>>,
    /// Bumped whenever a seal ends: a list read that saw it move reads again (review r2).
    seal_seq: std::sync::atomic::AtomicU64,
    /// Commit pairs a list answered with, per thread, and the paths it listed (newest last).
    issued: Mutex<HashMap<ThreadId, std::collections::VecDeque<IssuedRange>>>,
    /// v1 review.ts:48 (`patchReads`, 4 at once).
    patch_permits: tokio::sync::Semaphore,
    /// v1's 5 s; tests shorten it only around a start they hold up on purpose.
    baseline_budget: std::sync::Mutex<Duration>,
    /// Last live mid-turn snapshot per thread: (tree_oid, commit_oid) so unchanged polls keep `to`
    /// stable and avoid needless patch refetches.
    live_snapshots: Mutex<HashMap<ThreadId, (String, String)>>,
    /// In-flight live mid-turn snapshot captures per thread so concurrent `vcs_diff` requests
    /// coalesce onto one locked capture instead of racing git index writes.
    live_inflight: Mutex<HashMap<ThreadId, LiveInflightRx>>,
    /// Baseline commit last restored onto disk per thread (cleared when a new turn starts or seals)
    /// so post-restore `restore_safety` checks compare against the restored commit rather than a
    /// newer turn checkpoint.
    last_restored: Mutex<HashMap<ThreadId, String>>,
    /// Canonical folders currently executing a `revert_checkpoint` restore; run starts wait on
    /// these with no timeout budget so an engine never edits files concurrently with git restore
    /// or `git clean -fd`.
    restoring: Mutex<HashMap<PathBuf, tokio::sync::watch::Receiver<bool>>>,
    /// Folders whose run start (`before_run_with`: undo refs, baseline) is under way, each with a
    /// flag set when it ends. A restore waits for every one that overlaps its folder (GOAT 1 #3703,
    /// v1 `reserveTurnStart`). Locked only while `restoring` is held, never across an await.
    /// Run starts under way by folder key; `None`: a folder that did not answer, which overlaps
    /// every folder (fail closed).
    starting: Mutex<Vec<StartMark>>,
    next_start: std::sync::atomic::AtomicU64,
    /// Threads whose unreadable revert markers were already reported (one warning each).
    reverts_warned: Mutex<std::collections::HashSet<ThreadId>>,
    /// Taken by a file restore for its whole rewrite (see [FolderClaim]); unset in unit tests.
    folder_claim: std::sync::OnceLock<FolderClaim>,
    /// The forge's pull requests linked to a thread, for the `pr` scope (unset: none linked).
    linked_pull_requests: std::sync::OnceLock<LinkedPullRequests>,
    /// Every write into a thread's folder (`checkpoints/`) runs under it (see [ThreadWriteGate]).
    thread_gate: std::sync::OnceLock<ThreadWriteGate>,
    /// See [HostAlive]; unset in unit tests (always alive).
    host_alive: std::sync::OnceLock<HostAlive>,
    /// End-of-run seal tasks (each the follow-up task that owns its seal and the file lists),
    /// paired with the shutdown latch so [Self::after_run] and [Self::shutdown] cannot race:
    /// every seal released by `after_run` is seen and awaited by `shutdown`.
    seal_tasks: Mutex<SealTasks>,
    /// Fast-path mirror of `seal_tasks.closing`: lets [Self::after_run] skip index writes once
    /// shutdown started.
    closing: std::sync::atomic::AtomicBool,
    /// Set when shutdown's wait ran out (and when it ends): seals stop before their next side
    /// effect and are cancelled; thread-folder writes are refused.
    stopped: tokio::sync::watch::Sender<bool>,
    seal_shutdown_wait: Mutex<Duration>,
    /// Test-only barrier a seal awaits after taking its locks, before any side effect.
    #[cfg(any(test, feature = "test-support"))]
    test_seal_pause: Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
    /// Test-only barrier a run start awaits before it marks the start under way in its folder.
    #[cfg(any(test, feature = "test-support"))]
    test_mark_pause: Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
    /// Test-only barrier a run start awaits right after it marked the start under way, before it
    /// invalidates the thread's revert Undo.
    #[cfg(any(test, feature = "test-support"))]
    test_start_pause: Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
    /// Test-only barrier invoked inside `restore_ref` after `RestoringGuard` + `check_idle` and
    /// before `restore_worktree_to_commit`, to prove run starts block until restore completes.
    #[cfg(any(test, feature = "test-support"))]
    test_restore_pause: Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
    /// Test-only counters proving concurrent live `vcs_diff` calls coalesce onto one capture.
    #[cfg(test)]
    live_capture_count: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    live_waiter_count: std::sync::atomic::AtomicUsize,
    /// Test-only step run once by the next write into the thread's `checkpoints` folder (index
    /// or revert markers), where the thread folder may disappear under it (a store delete).
    #[cfg(test)]
    write_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

struct LiveInflightGuard<'a> {
    svc: &'a CheckpointService,
    thread: ThreadId,
    tx: LiveInflightTx,
    published: bool,
}

impl Drop for LiveInflightGuard<'_> {
    fn drop(&mut self) {
        self.svc
            .live_inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.thread);
        if !self.published {
            self.tx.send_replace(Some(Err(())));
        }
    }
}

/// The folder's canonical path as a lock and overlap key (else its path as written), probed off
/// the runtime workers and bounded (fs_gate, P0 2026-12-05: a folder that never answers must not
/// park a worker at run start). `None` when the folder does not answer in time.
async fn folder_key(cwd: &Path) -> Option<PathBuf> {
    let probe = cwd.to_path_buf();
    goat2_engine_api::fs_gate::probe(cwd, move || {
        std::fs::canonicalize(&probe).unwrap_or_else(|_| probe.clone())
    })
    .await
    .ok()
}

/// A run start under way: its id, its folder key (`None`: did not answer) and its end.
type StartMark = (u64, Option<PathBuf>, tokio::sync::watch::Receiver<bool>);

/// A key overlaps another unless both are known and neither holds the other (an unknown folder
/// may be any folder).
fn overlaps_key(a: Option<&Path>, b: Option<&Path>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => overlaps(a, b),
        _ => true,
    }
}

/// `a` and `b` are the same folder or one holds the other, by whole components.
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// A run start under way in a folder; ends (and wakes waiting restores) on drop.
struct StartingGuard<'a> {
    svc: &'a CheckpointService,
    id: u64,
    done: tokio::sync::watch::Sender<bool>,
}

impl Drop for StartingGuard<'_> {
    fn drop(&mut self) {
        self.svc
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(id, _, _)| *id != self.id);
        self.done.send_replace(true);
    }
}

struct RestoringGuard<'a> {
    svc: &'a CheckpointService,
    key: PathBuf,
    done: tokio::sync::watch::Sender<bool>,
}

impl Drop for RestoringGuard<'_> {
    fn drop(&mut self) {
        self.svc
            .restoring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
        self.done.send_replace(true);
    }
}

/// A run's end capture whose seal has not finished.
struct Pending {
    run_id: RunId,
    sealed: tokio::sync::watch::Sender<bool>,
    abort: tokio::task::AbortHandle,
}

struct Sealed {
    commit: String,
    start: Option<u32>,
}

/// The run before this one in the thread's durable log (`run.started` lines).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviousRun {
    /// This is the thread's first run.
    None,
    Run(RunId),
    /// The log could not be read: no checkpoint is trusted as this run's start.
    Unreadable,
}

impl IndexTurn {
    fn unavailable(turn: u32, run_id: &RunId, status: &str) -> Self {
        Self {
            turn,
            run_id: Some(run_id.clone()),
            status: status.into(),
            commit: None,
            captured_at: now(),
            reserved_at: None,
            start: None,
            files: None,
            files_ws: None,
            binary_stats: false,
            local_commits: None,
            totals: None,
        }
    }
}

struct IssuedRange {
    from: String,
    to: String,
    paths: std::collections::HashSet<String>,
    commit_range: bool,
    root: bool,
}

/// Ranges remembered per thread for `vcs_patch`.
const ISSUED_RANGES_KEPT: usize = 32;
/// Longest path one `vcs_patch` accepts, in bytes.
const PATCH_PATH_MAX_BYTES: usize = 4_096;

impl CheckpointService {
    pub fn new(data_dir: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            data_dir: data_dir.into(),
            locks: Mutex::new(HashMap::new()),
            thread_locks: Mutex::new(HashMap::new()),
            baseline_timeouts: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            seal_seq: std::sync::atomic::AtomicU64::new(0),
            index_locks: Mutex::new(HashMap::new()),
            not_repositories: Mutex::new(std::collections::HashSet::new()),
            issued: Mutex::new(HashMap::new()),
            patch_permits: tokio::sync::Semaphore::new(4),
            baseline_budget: std::sync::Mutex::new(INITIAL_BASELINE_BUDGET),
            live_snapshots: Mutex::new(HashMap::new()),
            live_inflight: Mutex::new(HashMap::new()),
            last_restored: Mutex::new(HashMap::new()),
            restoring: Mutex::new(HashMap::new()),
            starting: Mutex::new(Vec::new()),
            next_start: std::sync::atomic::AtomicU64::new(1),
            reverts_warned: Mutex::new(std::collections::HashSet::new()),
            folder_claim: std::sync::OnceLock::new(),
            linked_pull_requests: std::sync::OnceLock::new(),
            thread_gate: std::sync::OnceLock::new(),
            host_alive: std::sync::OnceLock::new(),
            seal_tasks: Mutex::new(SealTasks::default()),
            closing: std::sync::atomic::AtomicBool::new(false),
            stopped: tokio::sync::watch::Sender::new(false),
            seal_shutdown_wait: Mutex::new(SEAL_SHUTDOWN_WAIT),
            #[cfg(any(test, feature = "test-support"))]
            test_seal_pause: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_mark_pause: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_start_pause: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_restore_pause: Mutex::new(None),
            #[cfg(test)]
            live_capture_count: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            live_waiter_count: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            write_hook: Mutex::new(None),
        })
    }

    /// Sets the claim file restores take (once, at host start).
    pub fn set_folder_claim(&self, claim: FolderClaim) {
        let _ = self.folder_claim.set(claim);
    }

    /// Sets where the `pr` scope reads a thread's linked pull requests (once, at host start).
    pub fn set_linked_pull_requests(&self, linked: LinkedPullRequests) {
        let _ = self.linked_pull_requests.set(linked);
    }

    /// Sets the thread store's write gate (once, at host start).
    pub fn set_thread_write_gate(&self, gate: ThreadWriteGate) {
        let _ = self.thread_gate.set(gate);
    }

    /// Sets the host's store probe (once, at host start); see [HostAlive].
    pub fn set_host_alive(&self, alive: HostAlive) {
        let _ = self.host_alive.set(alive);
    }

    /// Whether this service must not touch a work tree, ref or thread folder any more: its
    /// shutdown stopped it, or its host's store is gone.
    fn fenced(&self) -> bool {
        *self.stopped.borrow() || self.host_alive.get().is_some_and(|alive| !alive())
    }

    /// Host shutdown (GOAT 1 EffectWorkerDaemon interrupts its scoped effects on shutdown): no new
    /// end-of-run seal or spawned pre-run checkpoint ([Self::spawn_before_run]) starts; the ones in
    /// flight get [SEAL_SHUTDOWN_WAIT] to finish, then are
    /// stopped (fenced before their next side effect and cancelled) and awaited. When this
    /// returns no seal of this service runs any more, so the host may let its store go and the
    /// next host owns the folders, refs and index files alone.
    pub async fn shutdown(&self) {
        let wait = *self
            .seal_shutdown_wait
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let mut batch = {
                let mut state = self.seal_tasks.lock().unwrap_or_else(|e| e.into_inner());
                state.closing = true;
                self.closing
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                std::mem::take(&mut state.tasks)
            };
            if batch.is_empty() {
                break;
            }
            while let Some(mut task) = batch.pop() {
                if !*self.stopped.borrow() {
                    if tokio::time::timeout_at(deadline, &mut task).await.is_ok() {
                        continue;
                    }
                    tracing::warn!(
                        "end-of-run checkpoint seals still running at shutdown; stopping them"
                    );
                    self.stopped.send_replace(true);
                }
                // Stopped: the task ends at its next await (its seal is cancelled and awaited).
                if tokio::time::timeout(SEAL_STOP_WAIT, &mut task)
                    .await
                    .is_err()
                {
                    task.abort();
                    tracing::warn!("a stopped checkpoint seal did not end in time; aborted");
                }
            }
        }
        self.stopped.send_replace(true);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_seal_shutdown_wait_for_test(&self, wait: Duration) {
        *self
            .seal_shutdown_wait
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = wait;
    }

    /// Holds the next seal after it took its locks, before any side effect: answers (entered,
    /// release).
    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_seal_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_seal_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    async fn seal_pause_point(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_seal_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered, release)) = pause {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
    }

    /// Holds the next run start right after it marked the start under way, before the revert Undo
    /// is invalidated and the undo refs are archived: answers (entered, release).
    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_start_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_start_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Holds the next run start before it marks the start under way in its folder: answers
    /// (entered, release).
    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_mark_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_mark_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    async fn mark_pause_point(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_mark_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered, release)) = pause {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
    }

    async fn start_pause_point(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_start_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered, release)) = pause {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
    }

    /// Run `write` under the thread store's write gate; false when it refused (nothing ran).
    /// Lock rule: `write` must not call the thread store for this thread.
    fn gated(&self, thread: &ThreadId, write: impl FnOnce()) -> bool {
        if self.fenced() {
            return false;
        }
        let mut write = Some(write);
        match self.thread_gate.get() {
            Some(gate) => gate(thread, &mut || {
                if let Some(write) = write.take() {
                    write();
                }
            }),
            None => {
                if let Some(write) = write.take() {
                    write();
                }
                true
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_baseline_budget_for_test(&self, budget: Duration) {
        self.set_baseline_budget(budget);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_restore_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_restore_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Waits with no timeout budget while a `revert_checkpoint` restore is mutating `cwd`, so
    /// neither the same thread nor another thread in the same folder starts an engine concurrently
    /// with `git restore` / `git clean -fd`.
    pub async fn wait_while_restoring(&self, cwd: &str) {
        if cwd.trim().is_empty() {
            return;
        }
        let key = folder_key(Path::new(cwd)).await;
        loop {
            let rx = self.overlapping_restore(key.as_deref());
            let Some(mut rx) = rx else {
                return;
            };
            let _ = rx.wait_for(|done| *done).await;
        }
    }

    /// A restore in progress over `key`, a folder inside it or one around it (GOAT 1 #3703: a run
    /// starting in any of them waits, as v1 `reserveTurnStart`).
    fn overlapping_restore(
        &self,
        key: Option<&Path>,
    ) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.restoring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(held, _)| overlaps_key(Some(held), key))
            .map(|(_, rx)| rx.clone())
    }

    /// Waits out every overlapping restore, then marks a run start under way in `cwd` until the
    /// guard drops; checked and marked under the `restoring` lock, so a restore either sees the mark
    /// and waits for it, or was there first and this start waited for it.
    async fn enter_start(&self, cwd: &str) -> Option<StartingGuard<'_>> {
        self.mark_pause_point().await;
        if cwd.trim().is_empty() {
            return None;
        }
        let key = folder_key(Path::new(cwd)).await;
        loop {
            let waiting = {
                let restoring = self.restoring.lock().unwrap_or_else(|e| e.into_inner());
                match restoring
                    .iter()
                    .find(|(held, _)| overlaps_key(Some(held), key.as_deref()))
                {
                    Some((_, rx)) => rx.clone(),
                    None => {
                        let id = self
                            .next_start
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let (done, rx) = tokio::sync::watch::channel(false);
                        self.starting
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((id, key.clone(), rx));
                        return Some(StartingGuard {
                            svc: self,
                            id,
                            done,
                        });
                    }
                }
            };
            let mut waiting = waiting;
            let _ = waiting.wait_for(|done| *done).await;
        }
    }

    #[cfg(test)]
    fn with_baseline_budget(data_dir: impl Into<PathBuf>, budget: Duration) -> Arc<Self> {
        let svc = Self::new(data_dir);
        svc.set_baseline_budget(budget);
        svc
    }

    /// Tests: a start the test holds up (a held lock) times out after 'budget'; a start that must
    /// succeed keeps the long test budget (INITIAL_BASELINE_BUDGET), so load never times it out.
    #[cfg(any(test, feature = "test-support"))]
    fn set_baseline_budget(&self, budget: Duration) {
        *self.baseline_budget.lock().unwrap() = budget;
    }

    /// Waits until this thread's queued end capture is done (does not acquire `thread_lock`).
    async fn wait_for_pending_seal(&self, thread: &ThreadId) {
        let done = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .map(|p| p.sealed.subscribe());
        if let Some(mut done) = done {
            let _ = done.wait_for(|d| *d).await;
        }
    }

    /// Waits until this thread's queued end capture is done (tests).
    #[cfg(test)]
    async fn settled(&self, thread: &ThreadId) {
        self.wait_for_pending_seal(thread).await;
        // The file lists follow the seal under the thread lock.
        let lock = self.thread_lock(thread);
        drop(lock.lock().await);
    }

    /// One capture at a time per working folder (v1 `withWorkspaceLock`).
    /// The key is worked out (bounded, off the workers) before the map's lock is taken; a folder
    /// that does not answer is keyed by its path as written (its git work then times out).
    async fn lock_for(&self, cwd: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let key = folder_key(cwd).await.unwrap_or_else(|| cwd.to_path_buf());
        let mut locks = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        locks.entry(key).or_default().clone()
    }

    fn thread_lock(&self, thread: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.thread_locks.lock().unwrap_or_else(|e| e.into_inner());
        locks.entry(thread.clone()).or_default().clone()
    }

    fn thread_dir(&self, thread: &ThreadId) -> PathBuf {
        self.data_dir.join("threads").join(thread.as_str())
    }

    /// The thread's `checkpoints` folder, made when missing by a non-recursive create under the
    /// thread folder. The store deletes a thread by renaming `threads/<id>` to `.trash-*`; a
    /// recursive create after that would make a folder without `goat.jsonl` or an index row (an
    /// orphan that a same-id create then refuses), so a missing thread folder is `ThreadGone`.
    fn checkpoints_dir(&self, thread: &ThreadId) -> Result<PathBuf, CheckpointWriteError> {
        let dir = self.thread_dir(thread).join("checkpoints");
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CheckpointWriteError::ThreadGone);
            }
            Err(e) => return Err(e.into()),
        }
        if dir.is_dir() {
            Ok(dir)
        } else if self.thread_dir(thread).is_dir() {
            Err(std::io::Error::other("checkpoints is not a folder").into())
        } else {
            Err(CheckpointWriteError::ThreadGone)
        }
    }

    /// Writes `checkpoints/<name>` atomically under the thread store's write gate
    /// (goat2_win_store_write_gate decision 2): the store holds the thread's lock and its hot log
    /// passed the append's identity check for the whole write. A refusal is `Refused`, or
    /// `ThreadGone` when the thread folder is gone.
    fn write_checkpoint_file(
        &self,
        thread: &ThreadId,
        name: &str,
        tmp_stem: &str,
        bytes: &[u8],
    ) -> Result<(), CheckpointWriteError> {
        let mut written = None;
        if !self.gated(thread, || {
            written = Some(self.write_checkpoint_file_gated(thread, name, tmp_stem, bytes));
        }) {
            return Err(if self.thread_dir(thread).is_dir() {
                CheckpointWriteError::Refused
            } else {
                CheckpointWriteError::ThreadGone
            });
        }
        written.unwrap_or(Err(CheckpointWriteError::Refused))
    }

    /// [Self::write_checkpoint_file] inside the gate (temp file `.<tmp_stem>-<uuid>.json`, then
    /// rename). No step creates a parent folder, so a thread deleted at any point is never brought
    /// back: a write that fails because the thread folder went away is `ThreadGone`.
    fn write_checkpoint_file_gated(
        &self,
        thread: &ThreadId,
        name: &str,
        tmp_stem: &str,
        bytes: &[u8],
    ) -> Result<(), CheckpointWriteError> {
        #[cfg(test)]
        self.run_write_hook();
        let dir = self.checkpoints_dir(thread)?;
        let tmp = dir.join(format!(".{tmp_stem}-{}.json", uuid::Uuid::new_v4()));
        let written =
            std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, dir.join(name)));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(if self.thread_dir(thread).is_dir() {
                e.into()
            } else {
                CheckpointWriteError::ThreadGone
            });
        }
        Ok(())
    }

    /// Logs a write that was not made: a deleted thread is a fact worth a line, an i/o error a
    /// warning. The run (or restore) that wrote it goes on either way.
    fn note_write(thread: &ThreadId, what: &str, written: Result<(), CheckpointWriteError>) {
        match written {
            Ok(()) => {}
            Err(CheckpointWriteError::ThreadGone) => {
                tracing::info!(thread = %thread.as_str(), file = what, "checkpoint file not written: the thread was deleted");
            }
            Err(e) => {
                tracing::warn!(thread = %thread.as_str(), file = what, error = %e, "checkpoint file write failed");
            }
        }
    }

    #[cfg(test)]
    fn run_write_hook(&self) {
        let hook = self
            .write_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn index_path(&self, thread: &ThreadId) -> PathBuf {
        self.thread_dir(thread)
            .join("checkpoints")
            .join("index.json")
    }

    fn reverts_path(&self, thread: &ThreadId) -> PathBuf {
        self.thread_dir(thread)
            .join("checkpoints")
            .join(reverts::FILE)
    }

    /// The thread's revert markers; a missing file is none, an unreadable one too (one warning).
    fn read_reverts(&self, thread: &ThreadId) -> reverts::Reverts {
        let path = self.reverts_path(thread);
        let read = || -> std::io::Result<Option<Vec<u8>>> {
            use std::io::Read;
            let file = std::fs::File::open(&path)?;
            let mut text = Vec::new();
            file.take(reverts::MAX_FILE_BYTES + 1)
                .read_to_end(&mut text)?;
            Ok((text.len() as u64 <= reverts::MAX_FILE_BYTES).then_some(text))
        };
        let bad = match read() {
            Ok(Some(text)) => match reverts::Reverts::parse(&text) {
                Some(markers) => return markers,
                None => "it is not a version 1 markers file".to_owned(),
            },
            Ok(None) => format!("it is larger than {} bytes", reverts::MAX_FILE_BYTES),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return reverts::Reverts::empty(),
            Err(e) => e.to_string(),
        };
        if self
            .reverts_warned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread.clone())
        {
            tracing::warn!(thread = %thread.as_str(), error = %bad, "checkpoint revert markers unreadable; none are shown");
        }
        reverts::Reverts::empty()
    }

    /// Changes the thread's revert markers under its index lock and writes them atomically when
    /// `change` says it changed something (as the index file; never once the thread folder is gone).
    fn update_reverts(
        &self,
        thread: &ThreadId,
        change: impl FnOnce(&mut reverts::Reverts) -> bool,
    ) {
        let lock = {
            let mut locks = self.index_locks.lock().unwrap_or_else(|e| e.into_inner());
            locks.entry(thread.clone()).or_default().clone()
        };
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut markers = self.read_reverts(thread);
        if !change(&mut markers) {
            return;
        }
        let written = serde_json::to_vec(&markers)
            .map_err(|e| std::io::Error::other(e).into())
            .and_then(|bytes| self.write_checkpoint_file(thread, reverts::FILE, "reverts", &bytes));
        Self::note_write(thread, reverts::FILE, written);
    }

    fn read_index_file(&self, thread: &ThreadId) -> Option<ThreadIndex> {
        let text = std::fs::read(self.index_path(thread)).ok()?;
        let index: ThreadIndex = serde_json::from_slice(&text).ok()?;
        (index.v == INDEX_VERSION).then_some(index)
    }

    /// Read, change and save the thread's index file under its file lock (synchronous, no git), so
    /// writers never lose each other's entries. The file is written atomically (temp file and
    /// rename); nothing is written once the thread folder is gone. Returns what `change` returned.
    fn update_index<R>(&self, thread: &ThreadId, change: impl FnOnce(&mut ThreadIndex) -> R) -> R {
        let lock = {
            let mut locks = self.index_locks.lock().unwrap_or_else(|e| e.into_inner());
            locks.entry(thread.clone()).or_default().clone()
        };
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut index = self.read_index_file(thread).unwrap_or(ThreadIndex {
            v: INDEX_VERSION,
            turns: Vec::new(),
        });
        let result = change(&mut index);
        let written = serde_json::to_vec(&index)
            .map_err(|e| std::io::Error::other(e).into())
            .and_then(|bytes| self.write_checkpoint_file(thread, "index.json", "index", &bytes));
        Self::note_write(thread, "index.json", written);
        result
    }

    /// The thread's index reconciled with its refs (refs are the truth for commits). A ref updates
    /// its own run's entry wherever that entry stands, else takes its turn number from an entry
    /// that is not another run's reservation; a reservation (`pending` / `cancelled`, no commit) of
    /// another run that shares the number stays beside it, so every run keeps its own entry
    /// (reviews r1, r4, r5). The seal and turn-list cache misses persist entries.
    async fn index(&self, thread: &ThreadId, cwd: &Path) -> ThreadIndex {
        let mut index = self.read_index_file(thread).unwrap_or(ThreadIndex {
            v: INDEX_VERSION,
            turns: Vec::new(),
        });
        for from_ref in rebuild_index(thread, cwd).await.turns {
            let own = from_ref.run_id.as_ref().and_then(|run| {
                index
                    .turns
                    .iter()
                    .position(|t| t.run_id.as_ref() == Some(run))
            });
            let same_turn = || {
                index.turns.iter().position(|t| {
                    t.turn == from_ref.turn
                        && !(t.commit.is_none()
                            && t.run_id.is_some()
                            && t.run_id != from_ref.run_id)
                })
            };
            match own.or_else(same_turn) {
                Some(at) => {
                    let known = index.turns[at].clone();
                    if known.commit == from_ref.commit && known.turn == from_ref.turn {
                        continue;
                    }
                    let same_commit = known.commit == from_ref.commit;
                    index.turns[at] = IndexTurn {
                        run_id: from_ref.run_id.clone().or(known.run_id),
                        reserved_at: known.reserved_at,
                        start: from_ref.start.or(known.start),
                        files: known.files.filter(|_| same_commit),
                        files_ws: known.files_ws.filter(|_| same_commit),
                        binary_stats: same_commit && known.binary_stats,
                        local_commits: known.local_commits.filter(|_| same_commit),
                        totals: known.totals.filter(|_| same_commit),
                        ..from_ref
                    };
                }
                None => index.turns.push(from_ref),
            }
        }
        index.turns.sort_by_key(|t| t.turn);
        index
    }

    /// The run whose seal is alive in this host and not finished, if any.
    fn pending_run(&self, thread: &ThreadId) -> Option<RunId> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending
            .get(thread)
            .filter(|p| !*p.sealed.borrow())
            .map(|p| p.run_id.clone())
    }

    /// Writes a reconciled index (from `index`) into the thread's file; the caller holds the
    /// thread lock. An entry written to the file since the merge (a run's reservation takes no
    /// thread lock) is kept when the merge has no entry of its run (or, for a baseline, its turn).
    fn persist_merged(&self, thread: &ThreadId, merged: &ThreadIndex) {
        self.update_index(thread, |index| {
            let mut turns = merged.turns.clone();
            for entry in &index.turns {
                let known = turns.iter().any(|t| match &entry.run_id {
                    Some(run) => t.run_id.as_ref() == Some(run),
                    None => t.run_id.is_none() && t.turn == entry.turn,
                });
                if !known {
                    turns.push(entry.clone());
                }
            }
            turns.sort_by_key(|t| t.turn);
            index.turns = turns;
        });
    }

    /// Before a run starts. First this thread's previous end capture is sealed or, past v1's 5 s
    /// budget, cancelled: the seal task is aborted and its reservation marked 'cancelled' (a file
    /// write, no git) before the run starts, so a checkpoint never holds this run's edits (reviews
    /// r2-r4). Then, within what is left of the same budget, the folder this run starts from: the
    /// previous run's own checkpoint when it has one, else a baseline taken now (turn 0 before the
    /// first run); two timeouts in a row on a folder skip this optional baseline (v1
    /// 'captureRunBaseline', CheckpointService.ts:340-377). The run's reservation records that start;
    /// without one its turn has no list. Never fails the run.
    ///
    /// Tests: a run log beside the thread's data (it survives a restart, as the thread log does)
    /// gives the previous run.
    #[cfg(test)]
    pub async fn before_run(&self, thread: &ThreadId, cwd: &str, run_id: &RunId) {
        let log = self.thread_dir(thread).join("test-runs.log");
        let runs = std::fs::read_to_string(&log).unwrap_or_default();
        let previous = runs
            .lines()
            .last()
            .map_or(PreviousRun::None, |id| PreviousRun::Run(RunId::new(id)));
        std::fs::write(&log, format!("{runs}{}\n", run_id.as_str())).expect("test run log");
        self.before_run_with(thread, cwd, run_id, previous).await;
    }

    /// 'previous': the run before this one by the thread's durable log (the actor reads it before
    /// it writes this run's 'run.started'). Only the previous run's own sealed checkpoint, or a
    /// baseline taken at this start, is this run's start: an index that is missing, older than the
    /// refs, or never got the previous run (a host that stopped, a folder misread as no repository)
    /// can never make another run's checkpoint stand in for it (final reviews r3-r5). Only before
    /// the first run may the folder be taken as turn 0, the base of the Thread scope (final
    /// review r2).
    pub async fn before_run_with(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
    ) {
        // Never allow a turn to start concurrently with an in-flight checkpoint restore on the
        // same folder, one inside it or one around it, even if the restore runs longer than the 5 s
        // baseline budget (R2 P1-1); a restore that begins meanwhile waits for this start (#3703).
        let _starting = self.enter_start(cwd).await;
        self.before_run_marked(thread, cwd, run_id, previous).await;
    }

    /// [Self::before_run_with] on its own task, tracked with the end-of-run seals: host shutdown
    /// waits for it (bounded), then stops it at its next await, so none runs after
    /// [Self::shutdown] returns. The start is marked under way in its folder first
    /// ([StartTask::marked]); then `after`, the checkpoint of an earlier start of the same thread
    /// that is still running, is waited for, so one thread's checkpoints run in order.
    pub fn spawn_before_run(
        self: &Arc<Self>,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
        after: Option<StartTask>,
    ) -> StartTask {
        let (marked_tx, marked) = tokio::sync::oneshot::channel::<()>();
        let (done_tx, done) = tokio::sync::oneshot::channel::<()>();
        let (registered_tx, registered) = tokio::sync::oneshot::channel::<()>();
        let this = Arc::clone(self);
        let (thread, cwd, run_id) = (thread.clone(), cwd.to_owned(), run_id.clone());
        let mut stop_rx = self.stopped.subscribe();
        let task = tokio::spawn(async move {
            // Dropped when the task ends, however it ends: [StartTask::finished] returns then.
            let _done = done_tx;
            if registered.await.is_err() {
                return;
            }
            tokio::select! {
                () = async {
                    let _starting = this.enter_start(&cwd).await;
                    let _ = marked_tx.send(());
                    if let Some(mut earlier) = after {
                        earlier.finished().await;
                    }
                    this.before_run_marked(&thread, &cwd, &run_id, previous).await;
                } => {}
                () = until_stopped(&mut stop_rx) => {}
            }
        });
        let mut task = Some(task);
        {
            let mut state = self.seal_tasks.lock().unwrap_or_else(|e| e.into_inner());
            if !state.closing && !self.fenced() {
                state.tasks.retain(|task| !task.is_finished());
                state.tasks.extend(task.take());
            }
        }
        match task {
            // Shutdown came first: the task never starts (`registered_tx` is dropped).
            Some(task) => task.abort(),
            None => {
                let _ = registered_tx.send(());
            }
        }
        StartTask {
            marked: Some(marked),
            done: Some(done),
        }
    }

    /// The pre-run checkpoint once the start is marked under way in its folder.
    async fn before_run_marked(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
    ) {
        self.start_pause_point().await;
        // A stopped service (its host shut down) touches no ref or index of the next host.
        if self.fenced() {
            return;
        }
        // A new run start: an Undo can no longer re-apply a revert it took back (its undo ref goes).
        self.update_reverts(thread, reverts::Reverts::run_started);
        // Preserve any prior rollback undo snapshot into a 30-day rescue ref before deleting the
        // active undo ref so active Undo expires on new turns while the pre-revert tree is never
        // orphaned for git GC.
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        if !cwd.trim().is_empty() {
            let path = Path::new(cwd);
            restore::archive_and_delete_undo_ref(path, &undo_ref(thread.as_str())).await;
            restore::delete_undo_ref(path, &restored_ref(thread.as_str())).await;
        }
        let start = self.settle_and_baseline(thread, cwd, &previous).await;
        // The run's turn is reserved as it starts (a file write, no git): a run that never reaches
        // its end capture (a host restart settles it, the engine refuses its start) still owns its
        // turn and reads unavailable, never an earlier run's (final review r1).
        if self
            .not_repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(Path::new(cwd))
        {
            return;
        }
        self.update_index(thread, |index| {
            if index
                .turns
                .iter()
                .any(|t| t.run_id.as_ref() == Some(run_id))
            {
                return;
            }
            let turn = index.last_turn().map_or(1, |t| t + 1);
            index.upsert(IndexTurn {
                reserved_at: Some(now()),
                start,
                ..IndexTurn::unavailable(turn, run_id, "running")
            });
        });
    }

    /// Settles the previous seal, then finds or takes this run's start; its turn number, if any.
    async fn settle_and_baseline(
        &self,
        thread: &ThreadId,
        cwd: &str,
        previous: &PreviousRun,
    ) -> Option<u32> {
        let cwd = PathBuf::from(cwd);
        let budget = *self
            .baseline_budget
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let deadline = tokio::time::Instant::now() + budget;
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .map(|p| (p.run_id.clone(), p.sealed.subscribe(), p.abort.clone()));
        if let Some((run_id, mut sealed, abort)) = pending
            && tokio::time::timeout_at(deadline, sealed.wait_for(|d| *d))
                .await
                .is_err()
        {
            tracing::warn!(thread = %thread.as_str(), "checkpoint capture still running at the next run's start; cancelled");
            abort.abort();
            self.update_index(thread, |index| {
                for entry in &mut index.turns {
                    if entry.run_id.as_ref() == Some(&run_id) && entry.status == "pending" {
                        entry.status = "cancelled".into();
                    }
                }
            });
            self.finish_seal(thread, &run_id);
            self.count_baseline_timeout(&cwd, true);
            return None;
        }
        let timeouts = *self
            .baseline_timeouts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cwd)
            .unwrap_or(&0);
        // Repeated timeouts skip only a new baseline capture; the previous run's own checkpoint is
        // still found and reused (v1 looks for the existing checkpoint before its skip check,
        // CheckpointService.ts:304-321; final review r6).
        let fresh = timeouts < BASELINE_TIMEOUTS_BEFORE_SKIP;
        let (captured, start) = match tokio::time::timeout_at(
            deadline,
            self.baseline(thread, &cwd, previous, fresh),
        )
        .await
        {
            Err(_) => {
                tracing::warn!(thread = %thread.as_str(), "checkpoint baseline timed out; starting without a baseline");
                (Some(true), None)
            }
            Ok(done) => done,
        };
        if let Some(timed_out) = captured {
            self.count_baseline_timeout(&cwd, timed_out);
        }
        start
    }

    fn count_baseline_timeout(&self, cwd: &Path, timed_out: bool) {
        let mut map = self
            .baseline_timeouts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if timed_out {
            *map.entry(cwd.to_path_buf()).or_default() += 1;
        } else {
            map.remove(cwd);
        }
    }

    /// The seal of 'run_id' is over in this host: readers stop waiting for it, and a list read it
    /// crossed reads again. What it left (a ref, or a reservation marked as not taken) is on disk
    /// before this runs.
    fn finish_seal(&self, thread: &ThreadId, run_id: &RunId) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = pending.get(thread).filter(|p| p.run_id == *run_id) {
            p.sealed.send_replace(true);
            pending.remove(thread);
        }
        self.seal_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The start of the coming run: (whether a capture ran and git timed out in it, the start's
    /// turn number). 'fresh': whether a new baseline may be captured.
    async fn baseline(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        previous: &PreviousRun,
        fresh: bool,
    ) -> (Option<bool>, Option<u32>) {
        if !self.note_work_tree(cwd).await {
            return (None, None);
        }
        let thread_lock = self.thread_lock(thread);
        let _thread_guard = thread_lock.lock().await;
        let lock = self.lock_for(cwd).await;
        let _guard = lock.lock().await;
        // Starting a new run invalidates any prior rollback undo snapshot so clicking Undo later
        // cannot silently overwrite the new turn's edits, while keeping the commit in a rescue ref.
        restore::archive_and_delete_undo_ref(cwd, &undo_ref(thread.as_str())).await;
        restore::delete_undo_ref(cwd, &restored_ref(thread.as_str())).await;
        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        // The refs are written into the file first (under the thread lock, as the seal does), so the
        // reservation this run takes next comes after every turn another run holds: a stale index
        // never gives a new run a number an older run's ref already has (final review r3).
        let index = self.index(thread, cwd).await;
        self.persist_merged(thread, &index);
        let reusable = match previous {
            // The previous run's own checkpoint (found by its run trailer, so also after the index
            // was lost) is the folder it left; a run without one (cancelled, failed, stopped, never
            // reserved) leaves the folder unknown and a baseline is taken now.
            PreviousRun::Run(prev) => index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(prev) && t.commit.is_some())
                .map(|t| t.turn),
            // Before the first run: the thread's own turn 0, when an earlier start already took it.
            PreviousRun::None => index
                .turns
                .iter()
                .find(|t| t.turn == 0 && t.run_id.is_none() && t.commit.is_some())
                .map(|t| t.turn),
            PreviousRun::Unreadable => None,
        };
        if let Some(turn) = reusable
            && matches!(
                capture::resolve_commit(cwd, &checkpoint_ref(thread.as_str(), turn)).await,
                Ok(Some(_))
            )
        {
            return (None, Some(turn));
        }
        if !fresh {
            tracing::warn!(thread = %thread.as_str(), "checkpoint baseline skipped after repeated capture timeouts");
            return (None, None);
        }
        // A fresh number past every turn (a reserved turn is never filled in later; a ref already
        // there is another start). Turn 0 is the folder before the thread's first run only; a later
        // run's baseline in a thread that has none (its folder became a repository later, or the
        // first baseline failed) takes a later number, so the Thread scope stays unavailable instead
        // of starting late.
        let first = *previous == PreviousRun::None;
        let target = match index.last_turn() {
            None if first => 0,
            None => 1,
            Some(last) => last + 1,
        };
        let name = checkpoint_ref(thread.as_str(), target);
        let captured = capture::capture(CaptureInput {
            cwd,
            publish_ref: Some(&name),
            message_ref: &name,
            previous_checkpoint_ref: None,
            run_id: None,
            start_turn: None,
        })
        .await;
        let timed_out = matches!(&captured, Err(e) if e.is_timeout());
        let (status, commit) = match captured {
            Ok(c) => ("ready", Some(c.commit)),
            Err(CaptureError::Unsupported(_)) => ("missing", None),
            Err(e) => {
                tracing::warn!(thread = %thread.as_str(), error = %e, "checkpoint baseline capture failed; starting without a baseline");
                ("error", None)
            }
        };
        let start = commit.is_some().then_some(target);
        self.update_index(thread, |file| {
            // Never over a run's reservation: the baseline only fills a number no run holds.
            if file
                .turns
                .iter()
                .any(|t| t.turn == target && t.run_id.is_some())
            {
                return;
            }
            file.upsert(IndexTurn {
                turn: target,
                run_id: None,
                status: status.into(),
                commit,
                captured_at: now(),
                reserved_at: None,
                start: None,
                files: None,
                files_ws: None,
                binary_stats: false,
                local_commits: None,
                totals: None,
            })
        });
        (Some(timed_out), start)
    }

    /// When a run that reached the engine ends: reserve its turn number in the thread's index
    /// (a `pending` entry, written before this returns: the number and the run's identity survive
    /// a restart, review r4), then seal the folder as that turn on its own task and return (the
    /// actor, the run permit and a child's report never wait for git or a folder lock; review r1).
    /// The seal (private index, tree, commit, create-only ref) is followed by the file lists.
    pub fn after_run(self: &Arc<Self>, thread: &ThreadId, cwd: &str, run_id: &RunId) {
        // A host that is shutting down starts no seal: its reservation (if any) stays `pending`,
        // which the next host reads like the end of a host that died mid-run.
        if self.closing.load(std::sync::atomic::Ordering::SeqCst) || self.fenced() {
            tracing::info!(thread = %thread.as_str(), "run ended during shutdown; no checkpoint seal");
            return;
        }
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        if self
            .not_repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(Path::new(cwd))
        {
            return;
        }
        // A run without a reservation (none was written at its start) has no known start.
        let (turn, start) = self.update_index(thread, |index| {
            if let Some(entry) = index
                .turns
                .iter_mut()
                .find(|t| t.run_id.as_ref() == Some(run_id) && t.commit.is_none())
            {
                entry.status = "pending".into();
                return (entry.turn, entry.start);
            }
            let turn = index.last_turn().map_or(1, |t| t + 1);
            index.upsert(IndexTurn {
                reserved_at: Some(now()),
                ..IndexTurn::unavailable(turn, run_id, "pending")
            });
            (turn, None)
        });
        let (sealed_tx, _) = tokio::sync::watch::channel(false);
        let cwd = PathBuf::from(cwd);
        // The seal waits until both its pending entry and its shutdown-tracking entry are in place
        // (review r6 + R2: if shutdown won the race, `registered_tx` is dropped and the seal exits
        // without touching any lock, ref or file).
        let (registered_tx, registered) = tokio::sync::oneshot::channel::<()>();
        let seal = {
            let this = self.clone();
            let (thread, cwd, run_id) = (thread.clone(), cwd.clone(), run_id.clone());
            tokio::spawn(async move {
                if registered.await.is_err() {
                    return None;
                }
                let thread_lock = this.thread_lock(&thread);
                let _thread_guard = thread_lock.lock().await;
                let lock = this.lock_for(&cwd).await;
                let _guard = lock.lock().await;
                this.seal_pause_point().await;
                this.seal_turn_end(&thread, &cwd, &run_id, turn, start)
                    .await
            })
        };
        let seal_abort = seal.abort_handle();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                thread.clone(),
                Pending {
                    run_id: run_id.clone(),
                    sealed: sealed_tx,
                    abort: seal_abort.clone(),
                },
            );
        let this = self.clone();
        let (follow_thread, follow_run_id) = (thread.clone(), run_id.clone());
        let mut stop_rx = self.stopped.subscribe();
        let follow_up = tokio::spawn(async move {
            // If shutdown aborts this follow-up task directly (after SEAL_STOP_WAIT), abort the
            // inner seal too instead of detaching it.
            let _abort_seal = AbortOnDrop(seal.abort_handle());
            let mut seal = seal;
            let sealed = tokio::select! {
                sealed = &mut seal => sealed,
                () = until_stopped(&mut stop_rx) => {
                    // Host shutdown ran out of time: the seal is cancelled and awaited here, so
                    // shutdown knows it is over once this task ends.
                    seal.abort();
                    let _ = seal.await;
                    return;
                }
            };
            // A cancelled seal is finished by before_run, which marks its reservation.
            if matches!(&sealed, Err(e) if e.is_cancelled()) {
                return;
            }
            if sealed.is_err() {
                this.mark_reservation(&follow_thread, &follow_run_id, "error");
            }
            this.finish_seal(&follow_thread, &follow_run_id);
            if let Ok(Some(sealed)) = sealed {
                if this.fenced() {
                    return;
                }
                tokio::select! {
                    () = async {
                        let thread_lock = this.thread_lock(&follow_thread);
                        let _thread_guard = thread_lock.lock().await;
                        this.list_turn_files(&follow_thread, &cwd, &follow_run_id, sealed).await;
                    } => {}
                    () = until_stopped(&mut stop_rx) => {}
                }
            }
        });
        let mut follow_up = Some(follow_up);
        let registered = {
            let mut state = self.seal_tasks.lock().unwrap_or_else(|e| e.into_inner());
            if state.closing || self.fenced() {
                false
            } else {
                state.tasks.retain(|task| !task.is_finished());
                if let Some(task) = follow_up.take() {
                    state.tasks.push(task);
                }
                true
            }
        };
        if registered {
            let _ = registered_tx.send(());
        } else {
            // Shutdown won the race between the entry check and registration: drop `registered_tx`
            // so `seal` never starts, abort both handles, and clear our `pending` entry.
            drop(registered_tx);
            if let Some(task) = follow_up {
                task.abort();
            }
            seal_abort.abort();
            self.finish_seal(thread, run_id);
        }
    }

    /// Whether the folder is a git work tree, remembered for after_run. Only git's own answer is
    /// remembered: a git that failed to run says nothing about the folder (final review r5).
    async fn note_work_tree(&self, cwd: &Path) -> bool {
        self.work_tree_answer(cwd).await.unwrap_or(false)
    }

    /// Git's answer to whether the folder is a work tree, remembered; 'None' when git did not
    /// answer (nothing is remembered then).
    async fn work_tree_answer(&self, cwd: &Path) -> Option<bool> {
        let repo = capture::work_tree_answer(cwd).await?;
        let mut set = self
            .not_repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if repo {
            set.remove(cwd);
        } else {
            set.insert(cwd.to_path_buf());
        }
        Some(repo)
    }

    fn mark_reservation(&self, thread: &ThreadId, run_id: &RunId, status: &str) {
        self.update_index(thread, |index| {
            for entry in &mut index.turns {
                if entry.run_id.as_ref() == Some(run_id) && entry.status == "pending" {
                    entry.status = status.into();
                }
            }
        });
    }

    /// The seal: the folder as the reserved turn with a create-only ref; if another run's ref
    /// holds that number (an index older than the refs), the next free number is reserved instead.
    async fn seal_turn_end(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        run_id: &RunId,
        reserved: u32,
        start: Option<u32>,
    ) -> Option<Sealed> {
        // Every side effect below (work tree capture, ref publish or delete, index writes) is
        // fenced: a seal whose host shut down or lost its store stops here (R1 P1).
        if self.fenced() {
            return None;
        }
        match self.work_tree_answer(cwd).await {
            Some(true) => {}
            // Git's own answer: the folder is no repository, so the run has no turn.
            Some(false) => {
                self.update_index(thread, |index| {
                    index
                        .turns
                        .retain(|t| !(t.run_id.as_ref() == Some(run_id) && t.status == "pending"))
                });
                return None;
            }
            // Git did not answer: the run keeps its turn, which reads unavailable (review r6).
            None => {
                self.mark_reservation(thread, run_id, "error");
                return None;
            }
        }
        if self.fenced() {
            return None;
        }
        // Persist the refs into the file and take a number past every turn another run holds, before
        // anything is captured: an index older than the refs (a host that died between a ref and its
        // file write) never puts this run below or beside an older one (review r5).
        let merged = self.index(thread, cwd).await;
        let highest_other = merged
            .turns
            .iter()
            .filter(|t| t.run_id.as_ref() != Some(run_id))
            .map(|t| t.turn)
            .max()
            .unwrap_or(0);
        let mut turn = reserved.max(highest_other + 1);
        self.update_index(thread, |index| {
            let reserved_at = index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(run_id))
                .and_then(|t| t.reserved_at.clone())
                .or_else(|| Some(now()));
            let mut turns: Vec<IndexTurn> = merged
                .turns
                .iter()
                .filter(|t| t.run_id.as_ref() != Some(run_id))
                .cloned()
                .collect();
            // Entries written to the file since the merge (none while this seal holds the thread
            // lock and the run order holds) are kept.
            for entry in &index.turns {
                if entry.run_id.as_ref() != Some(run_id)
                    && !turns
                        .iter()
                        .any(|t| t.turn == entry.turn && t.run_id == entry.run_id)
                {
                    turns.push(entry.clone());
                }
            }
            turns.push(IndexTurn {
                reserved_at,
                start,
                ..IndexTurn::unavailable(turn, run_id, "pending")
            });
            turns.sort_by_key(|t| t.turn);
            index.turns = turns;
        });
        let mut captured = None;
        // The turn is compared with the folder it started from, wherever its number moves.
        let previous = start.map(|s| checkpoint_ref(thread.as_str(), s));
        for _ in 0..3 {
            if self.fenced() {
                return None;
            }
            let name = checkpoint_ref(thread.as_str(), turn);
            let result = capture::capture(CaptureInput {
                cwd,
                publish_ref: Some(&name),
                message_ref: &name,
                previous_checkpoint_ref: previous.as_deref(),
                run_id: Some(run_id.as_str()),
                start_turn: start,
            })
            .await;
            if let Err(CaptureError::RefExists(..)) = &result
                && matches!(capture::resolve_commit(cwd, &name).await, Ok(Some(_)))
            {
                let merged = self.index(thread, cwd).await;
                let next = merged
                    .turns
                    .iter()
                    .filter(|t| t.run_id.as_ref() != Some(run_id))
                    .map(|t| t.turn)
                    .max()
                    .map_or(1, |t| t + 1)
                    .max(turn + 1);
                self.update_index(thread, |index| {
                    let reserved_at = index
                        .turns
                        .iter()
                        .find(|t| t.run_id.as_ref() == Some(run_id))
                        .and_then(|t| t.reserved_at.clone());
                    index.turns.retain(|t| t.run_id.as_ref() != Some(run_id));
                    index.upsert(IndexTurn {
                        reserved_at,
                        start,
                        ..IndexTurn::unavailable(next, run_id, "pending")
                    });
                });
                turn = next;
                continue;
            }
            captured = Some(result);
            break;
        }
        let (status, sealed) = match captured {
            Some(Ok(c)) => (
                "ready",
                Some(Sealed {
                    commit: c.commit,
                    start,
                }),
            ),
            Some(Err(CaptureError::Unsupported(_))) => ("missing", None),
            Some(Err(e)) => {
                tracing::warn!(thread = %thread.as_str(), error = %e, "checkpoint capture failed");
                ("error", None)
            }
            None => {
                tracing::warn!(thread = %thread.as_str(), "checkpoint refs kept moving; capture given up");
                ("error", None)
            }
        };
        if sealed.is_some() {
            if self.fenced() {
                return None;
            }
            self.count_baseline_timeout(cwd, false);
            self.last_restored
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(thread);
            restore::delete_undo_ref(cwd, &restored_ref(thread.as_str())).await;
        }
        let commit = sealed.as_ref().map(|s| s.commit.clone());
        self.update_index(thread, |index| {
            let reserved_at = index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(run_id))
                .and_then(|t| t.reserved_at.clone());
            index.turns.retain(|t| t.run_id.as_ref() != Some(run_id));
            index.upsert(IndexTurn {
                commit,
                reserved_at,
                start,
                ..IndexTurn::unavailable(turn, run_id, status)
            });
        });
        sealed
    }

    /// The sealed turn's file lists (both whitespace settings) into the index.
    async fn list_turn_files(&self, thread: &ThreadId, cwd: &Path, run_id: &RunId, sealed: Sealed) {
        let mut files = None;
        let mut files_ws = None;
        let mut totals_all = None;
        let mut local_commits = None;
        // A pull or rebase can change thousands of files the turn did not write. Both whitespace
        // settings are kept, so the default list (whitespace ignored) needs no diff. A turn whose
        // start is unknown keeps no list.
        if let Some(start) = sealed.start
            && let previous = checkpoint_ref(thread.as_str(), start)
            && let Ok(Some(from)) = capture::resolve_commit(cwd, &previous).await
        {
            match commit_cache::TurnCommits::read(cwd, &from, &sealed.commit).await {
                Ok(commits) => local_commits = Some(commits),
                Err(e) => {
                    tracing::warn!(thread = %thread.as_str(), error = %e, "turn commit list capture failed")
                }
            }
            for ignore_whitespace in [false, true] {
                match turn_files(cwd, &previous, &sealed.commit, ignore_whitespace).await {
                    Ok(list) => {
                        if !ignore_whitespace {
                            totals_all = Some(totals(&list));
                        }
                        if list.len() <= INDEX_FILES_MAX {
                            if ignore_whitespace {
                                files_ws = Some(list);
                            } else {
                                files = Some(list);
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(thread = %thread.as_str(), error = %e, "checkpoint file list failed")
                    }
                }
            }
        }
        self.update_index(thread, |index| {
            if let Some(entry) = index.turns.iter_mut().find(|t| {
                t.run_id.as_ref() == Some(run_id) && t.commit.as_deref() == Some(&sealed.commit)
            }) {
                entry.files = files;
                entry.files_ws = files_ws;
                entry.binary_stats = true;
                if local_commits.is_some() {
                    entry.local_commits = local_commits;
                }
                entry.totals = totals_all;
            }
        });
    }

    fn issue(&self, thread: &ThreadId, list: &DiffList) {
        self.issue_range(thread, list, false, false);
    }

    fn issue_range(&self, thread: &ThreadId, list: &DiffList, commit_range: bool, root: bool) {
        let (Some(from), Some(to)) = (&list.from, &list.to) else {
            return;
        };
        let paths = list
            .files
            .iter()
            .flat_map(|f| std::iter::once(f.path.clone()).chain(f.previous_path.clone()))
            .collect();
        let mut issued = self.issued.lock().unwrap_or_else(|e| e.into_inner());
        let ranges = issued.entry(thread.clone()).or_default();
        ranges.retain(|r| !(r.from == *from && r.to == *to));
        ranges.push_back(IssuedRange {
            from: from.clone(),
            to: to.clone(),
            paths,
            commit_range,
            root,
        });
        while ranges.len() > ISSUED_RANGES_KEPT {
            ranges.pop_front();
        }
    }

    fn issued_mode(
        &self,
        thread: &ThreadId,
        from: &str,
        to: &str,
        paths: &[String],
    ) -> Option<(bool, bool)> {
        let issued = self.issued.lock().unwrap_or_else(|e| e.into_inner());
        issued.get(thread).and_then(|ranges| {
            ranges
                .iter()
                .find(|r| r.from == from && r.to == to && paths.iter().all(|p| r.paths.contains(p)))
                .map(|r| (r.commit_range, r.root))
        })
    }

    /// The Changes tab list for one scope. `active_run` is the thread's running run, if any.
    pub async fn diff_list(
        &self,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        active_run: Option<&RunId>,
    ) -> DiffList {
        self.diff_list_with(
            thread,
            cwd,
            scope,
            run_id,
            ignore_whitespace,
            active_run,
            None,
            None,
        )
        .await
    }

    /// `latest_run`: the thread's latest `run.started` from its durable log; a run there with no
    /// turn entry (the host stopped before reserving it) reads unavailable as itself (final review r2).
    #[allow(clippy::too_many_arguments)]
    pub async fn diff_list_with(
        &self,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        active_run: Option<&RunId>,
        latest_run: Option<&RunId>,
        base_ref: Option<&str>,
    ) -> DiffList {
        // A seal that ends while the list is read can leave it with the refs before the seal and
        // the pending run after it; such a read is done again (review r2).
        let mut attempt = 0;
        loop {
            let before = self.seal_seq.load(std::sync::atomic::Ordering::SeqCst);
            let list = self
                .diff_list_once(
                    thread,
                    cwd,
                    scope,
                    run_id,
                    ignore_whitespace,
                    (active_run, latest_run),
                    base_ref,
                )
                .await;
            attempt += 1;
            if attempt >= 3 || self.seal_seq.load(std::sync::atomic::Ordering::SeqCst) == before {
                return list;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn diff_list_once(
        &self,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        runs: (Option<&RunId>, Option<&RunId>),
        base_ref: Option<&str>,
    ) -> DiffList {
        let cwd = PathBuf::from(cwd);
        let mut list = DiffList {
            scope: scope.clone(),
            state: DiffListState::Ready,
            run_id: None,
            turn: None,
            from: None,
            to: None,
            files: Vec::new(),
            totals: CheckpointFileTotals {
                count: 0,
                additions: 0,
                deletions: 0,
            },
            base_ref: None,
            head_ref: None,
            turns: Vec::new(),
            message: None,
            has_undo: None,
            restore_safety: None,
        };
        if !capture::is_work_tree(&cwd).await {
            list.state = DiffListState::NotRepository;
            list.message = Some("This thread's folder is not a git repository.".into());
            return list;
        }
        list.has_undo = Some(matches!(
            capture::resolve_commit(&cwd, &undo_ref(thread.as_str())).await,
            Ok(Some(_))
        ));
        let index = self.index(thread, &cwd).await;
        let markers = self.read_reverts(thread);
        list.turns = index
            .turns
            .iter()
            .map(|t| TurnCheckpoint {
                turn: t.turn,
                run_id: t.run_id.clone(),
                status: t.status.clone(),
                captured_at: t.captured_at.clone(),
                files: t.totals,
                reverted: markers.is_reverted(t.turn),
            })
            .collect();
        let result = match scope {
            DiffScope::Turn => {
                self.turn_list(
                    thread,
                    &cwd,
                    &index,
                    run_id,
                    ignore_whitespace,
                    runs,
                    &mut list,
                )
                .await
            }
            DiffScope::Thread => {
                thread_list(thread, &cwd, &index, ignore_whitespace, &mut list).await
            }
            DiffScope::Uncommitted => uncommitted_list(&cwd, ignore_whitespace, &mut list).await,
            DiffScope::Staged | DiffScope::Unstaged => {
                index_scope_list(
                    &cwd,
                    matches!(scope, DiffScope::Unstaged),
                    ignore_whitespace,
                    &mut list,
                )
                .await
            }
            DiffScope::Branch => branch_list(&cwd, base_ref, ignore_whitespace, &mut list).await,
            DiffScope::Pr => {
                let linked = self
                    .linked_pull_requests
                    .get()
                    .map(|linked| linked(thread))
                    .unwrap_or_default();
                pr_scope::pr_list(&cwd, &linked, ignore_whitespace, &mut list).await
            }
            _ => {
                list.state = DiffListState::Unavailable;
                list.message = Some(format!(
                    "The {} scope is not available yet.",
                    scope.as_str()
                ));
                Ok(())
            }
        };
        if let Err(e) = result {
            list.state = DiffListState::Unavailable;
            list.message = Some(e.to_string());
            list.files.clear();
            list.from = None;
            list.to = None;
        }
        if *scope == DiffScope::Turn
            && runs.0.is_none()
            && self.pending_run(thread).is_none()
            && list.state != DiffListState::WaitingForCheckpoint
        {
            let budget = *self
                .baseline_budget
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            list.restore_safety =
                tokio::time::timeout(budget, self.restore_safety_in_work_tree(thread, &cwd))
                    .await
                    .ok()
                    .and_then(Result::ok);
        }
        list.totals = totals(&list.files);
        // The pr scope's range is two ordinary commits: its patches read it exactly, as a commit's.
        if *scope == DiffScope::Pr {
            self.issue_range(thread, &list, true, false);
        } else {
            self.issue(thread, &list);
        }
        list
    }

    #[allow(clippy::too_many_arguments)]
    async fn turn_list(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        index: &ThreadIndex,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        (active_run, latest_run): (Option<&RunId>, Option<&RunId>),
        list: &mut DiffList,
    ) -> Result<(), GitError> {
        // Every run that ended has an entry (its reservation is written before run.finished), so a
        // turn is found by its run and never stands in for another (v1 resolveDiffPanelTurn,
        // DiffPanel.logic.ts:6-34; reviews r1-r4).
        let ended: Vec<&IndexTurn> = index
            .turns
            .iter()
            .filter(|t| t.turn > 0 && t.run_id.is_some())
            .collect();
        let find = |id: &RunId| {
            ended
                .iter()
                .find(|t| t.run_id.as_ref() == Some(id))
                .copied()
        };
        // The latest run by the durable log; with no entry of its own it reads unavailable as
        // itself, never as an earlier turn (final review r2).
        let unindexed_latest =
            latest_run.filter(|id| find(id).is_none() && active_run != Some(*id));
        if let Some(id) = unindexed_latest
            && ((run_id.is_none() && active_run.is_none()) || run_id == Some(id))
        {
            list.run_id = Some(id.clone());
            // Its seal is still alive in this host: the index this read took predates the run's
            // reservation (run.finished is on disk, active_run is gone). It reads as waiting, the
            // same as a reserved entry whose seal runs, never as a turn with no checkpoint.
            if self.pending_run(thread).as_ref() == Some(id) {
                list.state = DiffListState::WaitingForCheckpoint;
                list.message = Some("This turn's changes appear here when it finishes.".into());
                return Ok(());
            }
            list.state = DiffListState::Unavailable;
            list.message = Some("This turn has no checkpoint.".into());
            return Ok(());
        }
        let entry = match run_id {
            Some(id) => match find(id) {
                Some(t) => Some(t),
                None if active_run == Some(id) || ended.is_empty() => None,
                // A run this thread never checkpointed (v1 falls back to the newest summary).
                None => ended.last().copied(),
            },
            None if active_run.is_some() => active_run.and_then(find),
            None => match latest_run.and_then(find) {
                Some(t) => Some(t),
                // The newest run by its reservation (durable run order), else by turn (review r5).
                None => ended.iter().copied().max_by_key(|t| (run_order(t), t.turn)),
            },
        };
        let Some(entry) = entry else {
            if active_run.is_some() && (run_id.is_none() || run_id == active_run) {
                list.state = DiffListState::WaitingForCheckpoint;
                list.run_id = active_run.cloned();
                list.message = Some("This turn's changes appear here when it finishes.".into());
            } else {
                list.state = DiffListState::NoCheckpoint;
                list.message = Some("No turn has a checkpoint yet.".into());
            }
            return Ok(());
        };
        list.run_id = entry.run_id.clone();
        list.turn = Some(entry.turn);
        if (entry.status == "pending" || entry.status == "running") && entry.commit.is_none() {
            // Waiting while its run runs or its seal runs in this host; a reservation whose run and
            // seal are gone (cancelled, refused, or a host that stopped) never gets a checkpoint.
            let is_active_running =
                entry.status == "running" && entry.run_id.as_ref() == active_run;
            let live_timeouts = *self
                .baseline_timeouts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(cwd)
                .unwrap_or(&0);
            if is_active_running
                && live_timeouts < BASELINE_TIMEOUTS_BEFORE_SKIP
                && let Some(start) = entry.start
                && let Ok(Some(from)) =
                    capture::resolve_commit(cwd, &checkpoint_ref(thread.as_str(), start)).await
            {
                let budget = *self
                    .baseline_budget
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(to) = self.capture_live_snapshot(thread, cwd, start, budget).await
                    && let Ok(files) = turn_files(cwd, &from, &to, ignore_whitespace).await
                    && !files.is_empty()
                {
                    list.state = DiffListState::Ready;
                    list.files = files;
                    list.from = Some(from);
                    list.to = Some(to);
                    return Ok(());
                }
            }
            let live = entry.run_id.is_some()
                && (self.pending_run(thread) == entry.run_id || is_active_running);
            if live {
                list.state = DiffListState::WaitingForCheckpoint;
                list.message = Some("This turn's changes appear here when it finishes.".into());
            } else {
                list.state = DiffListState::Unavailable;
                list.message = Some("This turn's checkpoint could not be taken.".into());
            }
            return Ok(());
        }
        let Some(to) = entry.commit.clone() else {
            list.state = DiffListState::Unavailable;
            list.message = Some("This turn's checkpoint could not be taken.".into());
            return Ok(());
        };
        // The folder the run started from (its recorded start), never just the number before it:
        // a run whose start is unknown has no list (final review r5).
        let from = match entry.start {
            Some(start) => {
                capture::resolve_commit(cwd, &checkpoint_ref(thread.as_str(), start)).await?
            }
            None => None,
        };
        let Some(from) = from else {
            list.state = DiffListState::Unavailable;
            list.message = Some("The checkpoint before this turn is missing.".into());
            return Ok(());
        };
        list.files = match (&entry.files, &entry.files_ws, ignore_whitespace) {
            (Some(files), _, false) | (_, Some(files), true)
                if entry.binary_stats
                    || !files
                        .iter()
                        .any(|f| f.binary.is_none() && f.additions == 0 && f.deletions == 0) =>
            {
                files.clone()
            }
            _ => {
                let files = turn_files(cwd, &from, &to, ignore_whitespace).await?;
                if files.len() <= INDEX_FILES_MAX {
                    self.update_index(thread, |index| {
                        // `index()` reconstructs missing entries from refs without writing them.
                        // Preserve concurrent reservations instead of overwriting a different turn.
                        if !index.turns.iter().any(|current| {
                            current.run_id == entry.run_id || current.turn == entry.turn
                        }) {
                            index.turns.push(entry.clone());
                        }
                        if let Some(current) = index.turns.iter_mut().find(|current| {
                            current.run_id == entry.run_id
                                && current.commit.as_deref() == Some(&to)
                                && current.start == entry.start
                        }) {
                            // A single version flag covers both variants; discard any legacy
                            // sibling before marking this entry upgraded.
                            if !current.binary_stats {
                                current.files = None;
                                current.files_ws = None;
                            }
                            current.binary_stats = true;
                            if ignore_whitespace {
                                current.files_ws = Some(files.clone());
                            } else {
                                if current.totals.is_none() {
                                    current.totals = Some(totals(&files));
                                }
                                current.files = Some(files.clone());
                            }
                        }
                    });
                }
                files
            }
        };
        list.from = Some(from);
        list.to = Some(to);
        Ok(())
    }

    /// MCP turn-range query over the same index and filtered patches as the Changes panel.
    /// v1 `CheckpointDiffQuery.ts:94-267`.
    pub async fn turn_range_patch(
        &self,
        thread: &ThreadId,
        cwd: &str,
        from: u32,
        to: u32,
        ignore_whitespace: bool,
    ) -> Result<(String, bool), String> {
        self.wait_for_pending_seal(thread).await;
        let cwd = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd).await {
            return Err("This thread's folder is not a git repository.".into());
        }
        let index = self.index(thread, &cwd).await;
        let checkpoint = |turn| {
            index.turns.iter().find(|entry| {
                entry.turn == turn && entry.status == "ready" && entry.commit.is_some()
            })
        };
        let end = checkpoint(to).ok_or_else(|| format!("Checkpoint {to} is unavailable."))?;
        let start_turn = if from.checked_add(1) == Some(to) {
            end.start
                .ok_or_else(|| format!("The start of turn {to} is unavailable."))?
        } else {
            from
        };
        let start =
            checkpoint(start_turn).ok_or_else(|| format!("Checkpoint {from} is unavailable."))?;
        if from == to {
            return Ok((String::new(), false));
        }
        let from_commit = start.commit.as_deref().expect("checked above");
        let to_commit = end.commit.as_deref().expect("checked above");
        let (files, filtered) =
            turn_files_with_filter(&cwd, from_commit, to_commit, ignore_whitespace)
                .await
                .map_err(|e| e.to_string())?;
        let files: Vec<TurnDiffFile> = files
            .into_iter()
            .map(|file| TurnDiffFile {
                path: file.path,
                previous_path: file.previous_path,
                additions: 0,
                deletions: 0,
                binary: false,
            })
            .collect();
        let batches: Vec<Option<Vec<String>>> = if filtered {
            batch_file_paths(&files).into_iter().map(Some).collect()
        } else {
            vec![None]
        };
        diff::capped_patch(
            &cwd,
            from_commit,
            to_commit,
            ignore_whitespace,
            &batches,
            CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        )
        .await
        .map_err(|e| e.to_string())
    }

    /// Capture (or coalesce onto an in-flight capture of) a live mid-turn snapshot for `thread`,
    /// serialized under `lock_for(cwd)` and deduplicated by tree OID.
    async fn capture_live_snapshot(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        start: u32,
        budget: Duration,
    ) -> Option<String> {
        enum Role<'a> {
            Leader(LiveInflightGuard<'a>),
            Waiter(LiveInflightRx),
        }

        let role = {
            let mut inflight = self.live_inflight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rx) = inflight.get(thread) {
                Role::Waiter(rx.clone())
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                inflight.insert(thread.clone(), rx);
                Role::Leader(LiveInflightGuard {
                    svc: self,
                    thread: thread.clone(),
                    tx,
                    published: false,
                })
            }
        };

        match role {
            Role::Waiter(mut rx) => {
                #[cfg(test)]
                self.live_waiter_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let result = tokio::time::timeout(budget, rx.wait_for(|v| v.is_some())).await;
                match result {
                    Ok(Ok(guard)) => guard.as_ref().and_then(|res| res.as_ref().ok().cloned()),
                    _ => None,
                }
            }
            Role::Leader(mut inflight_guard) => {
                let live_ref = format!("{}/live", thread_refs_prefix(thread.as_str()));
                let prev = checkpoint_ref(thread.as_str(), start);
                let work = async {
                    let lock = self.lock_for(cwd).await;
                    let _guard = lock.lock().await;
                    #[cfg(test)]
                    self.live_capture_count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let snapshot = capture::capture(CaptureInput {
                        cwd,
                        publish_ref: None,
                        message_ref: &live_ref,
                        previous_checkpoint_ref: Some(&prev),
                        run_id: None,
                        start_turn: None,
                    })
                    .await
                    .ok()?;
                    let tree = if !snapshot.tree.is_empty() {
                        Some(snapshot.tree)
                    } else {
                        restore::commit_tree_oid(cwd, &snapshot.commit).await
                    };
                    let to = if let Some(tree) = tree {
                        let mut cache = self
                            .live_snapshots
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if let Some((prev_tree, prev_commit)) = cache.get(thread)
                            && *prev_tree == tree
                        {
                            prev_commit.clone()
                        } else {
                            cache.insert(thread.clone(), (tree, snapshot.commit.clone()));
                            snapshot.commit
                        }
                    } else {
                        snapshot.commit
                    };
                    Some(to)
                };
                let to = tokio::time::timeout(budget, work).await.ok().flatten();
                let outcome = to.clone().ok_or(());
                inflight_guard.tx.send_replace(Some(outcome));
                inflight_guard.published = true;
                drop(inflight_guard);
                to
            }
        }
    }

    /// The unified patch of `paths` between two commits a list named (v1 `getTurnDiff` patch loop).
    pub async fn patch(
        &self,
        thread: &ThreadId,
        cwd: &str,
        from: &str,
        to: &str,
        paths: &[String],
        ignore_whitespace: bool,
    ) -> Result<DiffPatch, PatchError> {
        if !is_oid(from) || !is_oid(to) {
            return Err(PatchError::Invalid("from and to must be commit ids"));
        }
        if paths.is_empty()
            || paths.len() > PATCH_PATHS_MAX
            || paths
                .iter()
                .any(|p| p.is_empty() || p.len() > PATCH_PATH_MAX_BYTES || p.contains('\0'))
        {
            return Err(PatchError::Invalid(
                "paths must hold 1 to 2000 non-empty paths of at most 4096 bytes",
            ));
        }
        // Only a range a list of this thread answered with, and only the paths it listed (review r1).
        let (exact, root) =
            self.issued_mode(thread, from, to, paths)
                .ok_or(PatchError::Invalid(
                    "ask vcs_diff first: this range or path was not listed for the thread",
                ))?;
        let _permit = self.patch_permits.acquire().await.ok();
        let cwd = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd).await {
            return Err(PatchError::NotRepository);
        }
        let files: Vec<TurnDiffFile> = paths
            .iter()
            .map(|p| TurnDiffFile {
                path: p.clone(),
                previous_path: None,
                additions: 0,
                deletions: 0,
                binary: false,
            })
            .collect();
        let batches: Vec<Option<Vec<String>>> =
            batch_file_paths(&files).into_iter().map(Some).collect();
        let (patch, truncated) = diff::capped_patch_range(
            &cwd,
            from,
            to,
            ignore_whitespace,
            &batches,
            CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
            exact,
            root,
        )
        .await?;
        Ok(DiffPatch { patch, truncated })
    }

    /// Full old/new text blobs for one diff file between two commits a list named
    /// (v1 `GitVcsDriverCore.ts:3129-3247` `getReviewDiffFileContents`, read from the immutable
    /// snapshot commits `(from, to)` so every diff scope expands without working-tree races).
    #[allow(clippy::too_many_arguments)]
    pub async fn file_contents(
        &self,
        thread: &ThreadId,
        cwd: &str,
        from: &str,
        to: &str,
        old_path: &str,
        new_path: &str,
        change_type: DiffFileChangeType,
    ) -> Result<DiffFileContents, DiffFileContentsError> {
        if !is_oid(from) || !is_oid(to) {
            return Err(DiffFileContentsError::Invalid(
                "from and to must be commit ids",
            ));
        }
        if !valid_relative_git_path(old_path) || !valid_relative_git_path(new_path) {
            return Err(DiffFileContentsError::Invalid(
                "oldPath and newPath must be valid repo-relative paths of at most 4096 bytes",
            ));
        }
        let required_paths: Vec<String> = match change_type {
            DiffFileChangeType::New => vec![new_path.to_owned()],
            DiffFileChangeType::Deleted => vec![old_path.to_owned()],
            DiffFileChangeType::Change
            | DiffFileChangeType::RenamePure
            | DiffFileChangeType::RenameChanged => {
                if old_path == new_path {
                    vec![new_path.to_owned()]
                } else {
                    vec![old_path.to_owned(), new_path.to_owned()]
                }
            }
        };
        if self
            .issued_mode(thread, from, to, &required_paths)
            .is_none()
        {
            return Err(DiffFileContentsError::Invalid(
                "ask vcs_diff first: this range or path was not listed for the thread",
            ));
        }
        let _permit = self.patch_permits.acquire().await.ok();
        let cwd = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd).await {
            return Err(DiffFileContentsError::NotRepository);
        }
        let (old_contents, new_contents) = match change_type {
            DiffFileChangeType::New => (
                String::new(),
                read_blob_at_commit(&cwd, to, new_path).await?,
            ),
            DiffFileChangeType::Deleted => (
                read_blob_at_commit(&cwd, from, old_path).await?,
                String::new(),
            ),
            DiffFileChangeType::Change
            | DiffFileChangeType::RenamePure
            | DiffFileChangeType::RenameChanged => tokio::try_join!(
                read_blob_at_commit(&cwd, from, old_path),
                read_blob_at_commit(&cwd, to, new_path),
            )?,
        };
        let contents = DiffFileContents {
            old_contents,
            new_contents,
        };
        if serde_json::to_string(&contents)
            .is_ok_and(|encoded| encoded.len() > HOST_FRAME_MAX_BYTES.saturating_sub(4_096))
        {
            let target = if change_type == DiffFileChangeType::Deleted {
                old_path
            } else {
                new_path
            };
            return Err(DiffFileContentsError::TooLarge(target.to_owned()));
        }
        Ok(contents)
    }

    /// Whether a recorded checkpoint exists for `(thread, turn)` in git refs or the thread index.
    pub async fn has_checkpoint(&self, thread: &ThreadId, cwd: &str, turn: u32) -> bool {
        self.wait_for_pending_seal(thread).await;
        if !cwd.trim().is_empty() {
            let path = Path::new(cwd);
            if capture::is_work_tree(path).await
                && matches!(
                    capture::resolve_commit(path, &checkpoint_ref(thread.as_str(), turn)).await,
                    Ok(Some(_))
                )
            {
                return true;
            }
        }
        self.read_index_file(thread).is_some_and(|index| {
            index
                .turns
                .iter()
                .any(|t| t.turn == turn && t.status == "ready" && t.commit.is_some())
        })
    }

    /// Whether an undo safety snapshot ref exists for `thread`.
    pub async fn has_undo(&self, thread: &ThreadId, cwd: &str) -> bool {
        if cwd.trim().is_empty() {
            return false;
        }
        let path = Path::new(cwd);
        capture::is_work_tree(path).await
            && matches!(
                capture::resolve_commit(path, &undo_ref(thread.as_str())).await,
                Ok(Some(_))
            )
    }

    /// Detect external or shared-folder working tree edits relative to the thread's latest
    /// checkpoint or restored commit, using a private temporary git index under `lock_for(cwd)`.
    pub async fn restore_safety(
        &self,
        thread: &ThreadId,
        cwd: &str,
    ) -> Result<CheckpointRestoreSafety, RestoreCheckpointError> {
        if cwd.trim().is_empty() {
            return Err(RestoreCheckpointError::NotRepository);
        }
        let cwd_path = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd_path).await {
            return Err(RestoreCheckpointError::NotRepository);
        }
        self.restore_safety_in_work_tree(thread, &cwd_path).await
    }

    async fn restore_safety_in_work_tree(
        &self,
        thread: &ThreadId,
        cwd: &Path,
    ) -> Result<CheckpointRestoreSafety, RestoreCheckpointError> {
        if self.pending_run(thread).is_some() {
            return Err(RestoreCheckpointError::Busy(
                "Checkpoint capture is still in progress.".into(),
            ));
        }
        let lock = self.lock_for(cwd).await;
        let _guard = lock.lock().await;
        let last_restored = self
            .last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .cloned();
        let persisted_restored = match last_restored {
            Some(commit) => Some(commit),
            None => match capture::resolve_commit(cwd, &restored_ref(thread.as_str())).await? {
                Some(commit) => {
                    self.last_restored
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(thread.clone(), commit.clone());
                    Some(commit)
                }
                None => None,
            },
        };
        let baseline = match persisted_restored {
            Some(commit) => Some(commit),
            None => {
                let index = self.index(thread, cwd).await;
                match index
                    .turns
                    .iter()
                    .filter(|t| t.status == "ready" && t.commit.is_some())
                    .max_by_key(|t| t.turn)
                    .and_then(|t| t.commit.clone())
                {
                    Some(commit) => Some(commit),
                    None => capture::resolve_head(cwd).await?,
                }
            }
        };
        let Some(baseline_commit) = baseline else {
            return Ok(CheckpointRestoreSafety {
                external_edit_count: 0,
                external_edit_paths: Vec::new(),
                truncated: false,
            });
        };
        restore::compute_restore_safety(cwd, &baseline_commit).await
    }

    /// Restore `cwd` to `turn`'s recorded checkpoint, capturing the current working tree into the
    /// thread's undo ref first so the person can undo the revert cleanly.
    #[cfg(test)]
    pub async fn restore_checkpoint(
        &self,
        thread: &ThreadId,
        cwd: &str,
        turn: u32,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        self.restore_checkpoint_checked(thread, cwd, cwd, turn, || Ok(()))
            .await
    }

    /// Same as [`Self::restore_checkpoint`], re-checking `check_idle` after acquiring
    /// `(thread_lock, lock_for(cwd))` so concurrent runs or subagents cannot race the restore.
    /// `expected_dir` is the thread's resolved workspace root; `cwd` must equal it or be a
    /// canonical subfolder within it.
    pub async fn restore_checkpoint_checked(
        &self,
        thread: &ThreadId,
        cwd: &str,
        expected_dir: &str,
        turn: u32,
        check_idle: impl Fn() -> Result<(), RestoreCheckpointError>,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        let target_ref = checkpoint_ref(thread.as_str(), turn);
        let missing = || {
            RestoreCheckpointError::MissingCheckpoint(format!(
                "No checkpoint found for turn {turn}."
            ))
        };
        let change = reverts::Change::Revert { target_turn: turn };
        self.restore_ref(
            thread,
            cwd,
            expected_dir,
            &target_ref,
            missing,
            check_idle,
            change,
        )
        .await
    }

    /// Undo the previous checkpoint revert by restoring the pre-revert safety snapshot (and
    /// capturing the current state as the new undo snapshot so undo-of-undo also works).
    #[cfg(test)]
    pub async fn undo_restore(
        &self,
        thread: &ThreadId,
        cwd: &str,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        self.undo_restore_checked(thread, cwd, cwd, || Ok(())).await
    }

    /// Same as [`Self::undo_restore`], re-checking `check_idle` after acquiring locks.
    /// `expected_dir` is the thread's resolved workspace root; `cwd` must equal it or be a
    /// canonical subfolder within it.
    pub async fn undo_restore_checked(
        &self,
        thread: &ThreadId,
        cwd: &str,
        expected_dir: &str,
        check_idle: impl Fn() -> Result<(), RestoreCheckpointError>,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        let target_ref = undo_ref(thread.as_str());
        let missing = || {
            RestoreCheckpointError::MissingUndo(
                "No revert undo snapshot is available for this thread.".into(),
            )
        };
        let change = reverts::Change::Undo;
        self.restore_ref(
            thread,
            cwd,
            expected_dir,
            &target_ref,
            missing,
            check_idle,
            change,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn restore_ref(
        &self,
        thread: &ThreadId,
        cwd: &str,
        expected_dir: &str,
        target_ref: &str,
        missing: impl FnOnce() -> RestoreCheckpointError,
        check_idle: impl Fn() -> Result<(), RestoreCheckpointError>,
        change: reverts::Change,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        let cwd = PathBuf::from(cwd);
        let expected_root = PathBuf::from(expected_dir);
        // Fail closed before acquiring locks or writing refs if `cwd` is outside `expected_root`
        // or the thread's workspace directory is missing. `restore_worktree_to_commit` enforces
        // the exact same check again right before `git restore` and `git clean -fd`.
        restore::validate_restore_directory_bounded(&cwd, &expected_root).await?;
        // Wait for any pending end-of-turn seal before taking locks (lock order: thread, folder).
        self.wait_for_pending_seal(thread).await;
        let thread_lock = self.thread_lock(thread);
        let _thread_guard = thread_lock.lock().await;

        // Publish the folder-level restoring mark BEFORE `check_idle()` so mutual exclusion with
        // actor run starts (`RunStarted` -> `wait_while_restoring`) has zero race window (R2 P1-1).
        // Run starts already under way in an overlapping folder were marked under the same lock:
        // the restore waits for them (GOAT 1 #3703, v1 `checkpointRestoreReservation.ts:34-41`)
        // before it takes this folder's lock, which such a start may be holding.
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        // A folder that stopped answering since the check above refuses (fail closed).
        let restore_key = folder_key(&cwd).await.ok_or_else(|| {
            RestoreCheckpointError::Unsupported(
                "Cannot restore files because this thread's workspace folder is not responding. Rewinding the conversation still works; only files are not restored."
                    .into(),
            )
        })?;
        let starts: Vec<tokio::sync::watch::Receiver<bool>> = {
            let mut restoring = self.restoring.lock().unwrap_or_else(|e| e.into_inner());
            restoring.insert(restore_key.clone(), done_rx);
            self.starting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|(_, folder, _)| overlaps_key(folder.as_deref(), Some(&restore_key)))
                .map(|(_, _, rx)| rx.clone())
                .collect()
        };
        let _restoring_guard = RestoringGuard {
            svc: self,
            key: restore_key,
            done: done_tx,
        };
        for mut start in starts {
            let _ = start.wait_for(|done| *done).await;
        }
        let lock = self.lock_for(&cwd).await;
        let _guard = lock.lock().await;

        // GOAT 1 #3703: the folder claim keeps runs inside this folder, removals and other
        // restores out for the whole rewrite, and refuses while one of them is there.
        let _folder_claim = match self.folder_claim.get() {
            Some(claim) => Some(claim(&cwd).map_err(RestoreCheckpointError::Busy)?),
            None => None,
        };

        // Re-check busy state under both locks to close TOCTOU races (R1 P1-2).
        check_idle()?;

        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_restore_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered_tx, release_rx)) = pause {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
        }

        // A thread the store deleted (its folder renamed to trash) restores nothing: the work
        // tree is left as it is. A delete after this point still never brings the folder back
        // (the revert markers below are written without creating it).
        if !self.thread_dir(thread).is_dir() {
            return Err(RestoreCheckpointError::ThreadGone);
        }

        if !capture::is_work_tree(&cwd).await {
            return Err(RestoreCheckpointError::NotRepository);
        }

        // Resolve the target commit OID before updating `undo_ref` so undo-of-undo works cleanly.
        let Some(target_commit) = capture::resolve_commit(&cwd, target_ref).await? else {
            return Err(missing());
        };

        // Capture the current working tree into an unpublished safety commit, then update `undo`.
        let undo_ref_name = undo_ref(thread.as_str());
        let safety = capture::capture(CaptureInput {
            cwd: &cwd,
            publish_ref: None,
            message_ref: &undo_ref_name,
            previous_checkpoint_ref: None,
            run_id: None,
            start_turn: None,
        })
        .await?;
        restore::update_undo_ref(&cwd, &undo_ref_name, &safety.commit).await?;
        let now_ms = restore::now_unix_ms();
        if let Err(err) = restore::write_rescue_ref(&cwd, &safety.commit, now_ms).await {
            tracing::warn!(
                thread = %thread.as_str(),
                error = %err,
                "checkpoint revert rescue ref write failed"
            );
        }
        restore::prune_expired_rescue_refs(&cwd, now_ms).await;

        if let Err(err) =
            restore::restore_worktree_to_commit(&cwd, &expected_root, &target_commit).await
        {
            // Best-effort automatic recovery back to the safety snapshot so a halfway error does
            // not leave a broken tree.
            if let Err(recovery_err) =
                restore::restore_worktree_to_commit(&cwd, &expected_root, &safety.commit).await
            {
                tracing::warn!(
                    thread = %thread.as_str(),
                    error = %recovery_err,
                    "checkpoint restore recovery to safety snapshot also failed"
                );
            }
            return Err(err);
        }

        if let Err(err) =
            restore::update_undo_ref(&cwd, &restored_ref(thread.as_str()), &target_commit).await
        {
            tracing::warn!(
                thread = %thread.as_str(),
                error = %err,
                "checkpoint restored baseline ref write failed"
            );
        }
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread.clone(), target_commit.clone());
        self.issued
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.seal_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        // backlog P1.md:318: the markers change in the same restore, after the files did.
        let last_turn = match change {
            reverts::Change::Revert { .. } => self
                .index(thread, &cwd)
                .await
                .turns
                .iter()
                .map(|t| t.turn)
                .max()
                .unwrap_or(0),
            reverts::Change::Undo => 0,
        };
        self.update_reverts(thread, |markers| {
            markers.apply(change, last_turn, restore::now_unix_ms());
            true
        });

        Ok(RestoredCheckpoint {
            commit: target_commit,
            undo_available: true,
        })
    }
}

/// `vcs_patch` executed against an already-validated canonical workspace directory.
pub async fn serve_patch_in_cwd(
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    from: &str,
    to: &str,
    paths: &[String],
    ignore_whitespace: bool,
) -> Result<DiffPatch, (&'static str, String)> {
    svc.patch(thread_id, cwd, from, to, paths, ignore_whitespace)
        .await
        .map_err(|e| match e {
            PatchError::Invalid(m) => ("bad_frame", m.to_owned()),
            PatchError::NotRepository => ("not_repository", e.to_string()),
            PatchError::Git(e) => ("git_error", e.to_string()),
        })
}

/// `vcs_diff_file_contents` executed against an already-validated canonical workspace directory.
#[allow(clippy::too_many_arguments)]
pub async fn serve_diff_file_contents_in_cwd(
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    from: &str,
    to: &str,
    old_path: &str,
    new_path: &str,
    change_type: DiffFileChangeType,
) -> Result<DiffFileContents, (&'static str, String)> {
    svc.file_contents(thread_id, cwd, from, to, old_path, new_path, change_type)
        .await
        .map_err(|e| match e {
            DiffFileContentsError::Invalid(m) => ("bad_frame", m.to_owned()),
            DiffFileContentsError::NotRepository => ("not_repository", e.to_string()),
            DiffFileContentsError::TooLarge(_) => ("payload_too_large", e.to_string()),
            DiffFileContentsError::Binary(_) => ("unsupported_file", e.to_string()),
            DiffFileContentsError::Git(e) => ("git_error", e.to_string()),
        })
}

async fn read_blob_at_commit(
    cwd: &Path,
    commit: &str,
    path: &str,
) -> Result<String, DiffFileContentsError> {
    let spec = format!("{commit}:{path}");
    let out = Git::new(cwd, ["cat-file", "--end-of-options", "blob", spec.as_str()])
        .max_output(DIFF_FILE_CONTENTS_MAX_BYTES, git::Overflow::Error)
        .run()
        .await
        .map_err(|err| match err {
            GitError::OutputTooLarge { .. } => DiffFileContentsError::TooLarge(path.to_owned()),
            other => DiffFileContentsError::Git(other),
        })?;
    if out.stdout.contains(&0) {
        return Err(DiffFileContentsError::Binary(path.to_owned()));
    }
    Ok(out.text())
}

/// The files a range changed, without git imports (v1 `CheckpointService.ts:534-566` and
/// `CheckpointDiffQuery.ts:225-235`).
async fn turn_files(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
) -> Result<Vec<DiffFileStat>, GitError> {
    Ok(turn_files_with_filter(cwd, from, to, ignore_whitespace)
        .await?
        .0)
}

async fn turn_files_with_filter(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
) -> Result<(Vec<DiffFileStat>, bool), GitError> {
    let authored = authored::list_authored_paths(cwd, from, to)
        .await
        .unwrap_or(None);
    let (out, _) = diff_checkpoints(
        cwd,
        from,
        to,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    let files = parse_raw_numstat(&out);
    let original_count = files.len();
    let retained: Vec<_> = files
        .into_iter()
        .filter(|f| {
            let file = TurnDiffFile {
                path: f.path.clone(),
                previous_path: f.previous_path.clone(),
                additions: 0,
                deletions: 0,
                binary: false,
            };
            !is_git_import(&file, authored.as_ref())
        })
        .collect();
    let filtered = retained.len() != original_count;
    Ok((retained, filtered))
}

/// `thread` scope (PRD part3/diff.md decision 2): the first turn's start checkpoint to the folder
/// now, one diff (turn diffs are not added up).
async fn thread_list(
    thread: &ThreadId,
    cwd: &Path,
    index: &ThreadIndex,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    // Turn 0 is the folder before the first run; without it the first run's changes would be lost
    // (final review r1), so the scope is unavailable rather than starting later.
    let Some(first) = index
        .turns
        .iter()
        .find(|t| t.turn == 0 && t.commit.is_some())
    else {
        if index.turns.iter().any(|t| t.run_id.is_some()) {
            list.state = DiffListState::Unavailable;
            list.message =
                Some("The folder before this thread's first run was not checkpointed.".into());
        } else {
            list.state = DiffListState::NoCheckpoint;
            list.message = Some("No turn has a checkpoint yet.".into());
        }
        return Ok(());
    };
    let from = first.commit.clone().unwrap_or_default();
    let latest = index
        .last_turn()
        .map(|t| checkpoint_ref(thread.as_str(), t));
    let now_ref = format!("{}/now", thread_refs_prefix(thread.as_str()));
    let snapshot = capture::capture(CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: &now_ref,
        previous_checkpoint_ref: latest.as_deref(),
        run_id: None,
        start_turn: None,
    })
    .await
    .map_err(capture_to_git)?;
    list.files = turn_files(cwd, &from, &snapshot.commit, ignore_whitespace).await?;
    list.from = Some(from);
    list.to = Some(snapshot.commit);
    Ok(())
}

async fn index_scope_list(
    cwd: &Path,
    worktree: bool,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let (root, from, to) = capture::review_snapshots(cwd, worktree)
        .await
        .map_err(capture_to_git)?;
    let (out, _) = diff_checkpoints(
        &root,
        &from,
        &to,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    list.files = parse_raw_numstat(&out);
    list.from = Some(from);
    list.to = Some(to);
    Ok(())
}

/// `uncommitted` scope: HEAD to the folder now, untracked files included (v1 `working-tree`
/// review source), as a snapshot commit so the list and its patches read the same state.
async fn uncommitted_list(
    cwd: &Path,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let snapshot = capture::capture(CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: "uncommitted",
        previous_checkpoint_ref: None,
        run_id: None,
        start_turn: None,
    })
    .await
    .map_err(capture_to_git)?;
    let from = match &snapshot.head {
        Some(head) => head.clone(),
        None => empty_commit(cwd).await?,
    };
    let (out, _) = diff_checkpoints(
        cwd,
        &from,
        &snapshot.commit,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    list.files = parse_raw_numstat(&out);
    list.from = Some(from);
    list.to = Some(snapshot.commit);
    Ok(())
}

/// `branch` scope ("Branch vs base", PRD part3/diff.md section 3; v1 `branch` review source): the merge
/// base of the branch and its base to the folder now, untracked files included, as v1's branch review
/// diff (readBranchChangeTotals: `diff-index <mergeBase>` over the working tree). No base: HEAD, as v1.
async fn branch_list(
    cwd: &Path,
    explicit_base: Option<&str>,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let branch = branch_base::head_branch(cwd).await;
    let base = match branch_base::review_merge_base(cwd, branch.as_deref(), explicit_base).await {
        Ok(base) => base,
        Err(message) => {
            list.state = DiffListState::Unavailable;
            list.message = Some(message);
            list.head_ref = branch;
            return Ok(());
        }
    };
    let snapshot = capture::capture(CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: "branch",
        previous_checkpoint_ref: None,
        run_id: None,
        start_turn: None,
    })
    .await
    .map_err(capture_to_git)?;
    let from = match (base.merge_base, &snapshot.head) {
        (Some(merge_base), _) => merge_base,
        (None, Some(head)) => head.clone(),
        (None, None) => empty_commit(cwd).await?,
    };
    let (out, _) = diff_checkpoints(
        cwd,
        &from,
        &snapshot.commit,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    list.files = parse_raw_numstat(&out);
    list.from = Some(from);
    list.to = Some(snapshot.commit);
    list.base_ref = base.base_ref;
    list.head_ref = branch;
    Ok(())
}

/// A commit of the empty tree (in the repository's hash), the base of an unborn branch.
async fn empty_commit(cwd: &Path) -> Result<String, GitError> {
    let tree = Git::new(cwd, ["mktree"])
        .stdin(Vec::new())
        .run()
        .await?
        .line();
    Ok(
        Git::new(cwd, ["commit-tree", tree.as_str(), "-m", "goat empty tree"])
            .env("GIT_AUTHOR_NAME", "GOAT")
            .env("GIT_AUTHOR_EMAIL", "checkpoint@goat.invalid")
            .env("GIT_COMMITTER_NAME", "GOAT")
            .env("GIT_COMMITTER_EMAIL", "checkpoint@goat.invalid")
            .env("GIT_AUTHOR_DATE", "@0 +0000")
            .env("GIT_COMMITTER_DATE", "@0 +0000")
            .run()
            .await?
            .line(),
    )
}

/// Resolves once the service's shutdown stopped its seals (see [CheckpointService::shutdown]).
async fn until_stopped(stopped: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = stopped.wait_for(|s| *s).await;
}

/// A run's pre-run checkpoint on its own task ([CheckpointService::spawn_before_run]).
pub struct StartTask {
    marked: Option<tokio::sync::oneshot::Receiver<()>>,
    done: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl StartTask {
    /// Waits until the start is marked under way in its folder (a restore that begins later waits
    /// for this checkpoint to end), or until the task ended without marking it.
    pub async fn marked(&mut self) {
        if let Some(marked) = self.marked.as_mut() {
            let _ = marked.await;
            self.marked = None;
        }
    }

    /// Waits for the checkpoint task's end (its work done, or stopped by shutdown).
    pub async fn finished(&mut self) {
        if let Some(done) = self.done.as_mut() {
            let _ = done.await;
            self.done = None;
            self.marked = None;
        }
    }
}

#[derive(Default)]
struct SealTasks {
    closing: bool,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn capture_to_git(e: CaptureError) -> GitError {
    match e {
        CaptureError::Git(e) => e,
        CaptureError::Unsupported(m) => GitError::Exit {
            command: "checkpoint".into(),
            code: 1,
            detail: m,
        },
        CaptureError::Io(e) => GitError::Io(e),
        CaptureError::RefExists(_, detail) => GitError::Exit {
            command: "update-ref".into(),
            code: 1,
            detail,
        },
    }
}

/// The index from the thread's refs: turn numbers, commits and the run trailer.
async fn rebuild_index(thread: &ThreadId, cwd: &Path) -> ThreadIndex {
    let prefix = format!("{}/turn/", thread_refs_prefix(thread.as_str()));
    let mut index = ThreadIndex {
        v: INDEX_VERSION,
        turns: Vec::new(),
    };
    let Ok(out) = Git::new(
        cwd,
        [
            "for-each-ref".to_owned(),
            "--format=%(refname)%00%(objectname)%00%(committerdate:iso-strict)%00%(contents)%00%00"
                .to_owned(),
            prefix.clone(),
        ],
    )
    .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, git::Overflow::Truncate)
    .run()
    .await
    else {
        return index;
    };
    let text = out.text();
    for record in text.split("\0\0") {
        let record = record.trim_start_matches('\n');
        let mut fields = record.splitn(4, '\0');
        let (Some(name), Some(commit), Some(date), Some(body)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(turn) = name
            .strip_prefix(&prefix)
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let run_id = body.lines().find_map(|l| {
            l.strip_prefix(RUN_TRAILER)?
                .strip_prefix(": ")
                .map(|id| RunId::new(id.trim()))
        });
        let start = body.lines().find_map(|l| {
            l.strip_prefix(START_TRAILER)?
                .strip_prefix(": ")
                .and_then(|n| n.trim().parse::<u32>().ok())
        });
        index.upsert(IndexTurn {
            turn,
            run_id,
            status: "ready".into(),
            commit: Some(commit.to_owned()),
            captured_at: date.to_owned(),
            reserved_at: None,
            start,
            files: None,
            files_ws: None,
            binary_stats: false,
            local_commits: None,
            totals: None,
        });
    }
    index
}
