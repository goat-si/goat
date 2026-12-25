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

mod after_run;
pub mod authored;
mod before_run;
mod branch_base;
pub mod capture;
mod commit_cache;
mod commit_diff;
pub mod diff;
pub mod git;
#[cfg(test)]
mod git_probe;
mod index_files;
mod index_store;
mod lifecycle;
mod lists;
mod local_commits;
mod patches;
mod pr_scope;
pub mod restore;
mod restore_apply;
mod restore_diff;
pub mod restore_isolation;
mod restore_ops;
mod restore_plan;
mod restore_plan_checks;
mod restore_plan_ops;
mod reverts;
mod shadow;
pub mod turn_start;
mod viewer_lock;

pub use lists::ListCaller;
pub use patches::{serve_diff_file_contents_in_cwd, serve_patch_in_cwd};
pub use pr_scope::{LinkedPullRequestBranches, LinkedPullRequests};
pub use restore::{RestoreCheckpointError, RestoredCheckpoint};
pub use restore_plan::CheckpointPlanError;
pub use restore_plan_ops::{CheckpointRestoreApplied, stale_plan_refusal};

#[cfg(test)]
mod restore_plan_tests;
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
    diff_checkpoints, is_git_import, parse_raw_numstat, redo_ref, restored_ref, thread_refs_prefix,
    undo_ref,
};
use git::{Git, GitError};
use goat2_host_kit::coalesce::Coalescer;
use lists::{
    LOCAL_RUN_LISTS_AT_ONCE, PEER_RUN_LISTS_AT_ONCE, RunListKey, turn_files, turn_files_with_filter,
};
use viewer_lock::Place;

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
    /// Classified failure reason when `status == "error"` (e.g. `disk_pressure`,
    /// `permission_denied`, `missing_file`), surfaced in `DiffList.message` (#5532).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error_reason: Option<String>,
}

/// Classify a git/checkpoint failure message into a stable reason token so remote callers and UIs
/// can explain why a checkpoint could not be captured or loaded (#5532).
pub(crate) fn classify_checkpoint_error(detail: &str) -> &'static str {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("no space left")
        || lower.contains("enospc")
        || lower.contains("disk full")
        || lower.contains("disk quota")
        || lower.contains("disk_pressure")
    {
        "disk_pressure"
    } else if lower.contains("operation not permitted")
        || lower.contains("permission denied")
        || lower.contains("eperm")
        || lower.contains("eacces")
        || lower.contains("permission_denied")
    {
        "permission_denied"
    } else if lower.contains("no such file")
        || lower.contains("enoent")
        || lower.contains("does not exist")
        || lower.contains("not found")
        || lower.contains("missing")
    {
        "missing_file"
    } else {
        "capture_failed"
    }
}

pub(crate) fn checkpoint_unavailable_message(reason: Option<&str>) -> String {
    match reason {
        Some("disk_pressure") => {
            "This turn's checkpoint could not be taken (disk_pressure: low disk space on host)."
                .into()
        }
        Some("permission_denied") => {
            "This turn's checkpoint could not be taken (permission_denied: folder access blocked)."
                .into()
        }
        Some("missing_file") => {
            "This turn's checkpoint could not be taken (missing_file: workspace or checkpoint file missing)."
                .into()
        }
        Some("timeout") => {
            "This turn's checkpoint could not be taken (timed out while inspecting the repository)."
                .into()
        }
        Some("unsupported") => {
            "Checkpoints are not supported in this repository layout (sparse checkout).".into()
        }
        _ => "This turn's checkpoint could not be taken.".into(),
    }
}

#[cfg(test)]
mod reason_tests {
    use super::{checkpoint_unavailable_message, classify_checkpoint_error};

    #[test]
    fn classifies_checkpoint_error_causes() {
        assert_eq!(
            classify_checkpoint_error("git write-tree failed: No space left on device (ENOSPC)"),
            "disk_pressure"
        );
        assert_eq!(
            classify_checkpoint_error("open /Volumes/SSD: Operation not permitted"),
            "permission_denied"
        );
        assert_eq!(
            classify_checkpoint_error("The checkpoint before this turn is missing."),
            "missing_file"
        );
        assert_eq!(
            classify_checkpoint_error("unexpected git exit 128"),
            "capture_failed"
        );
        assert!(checkpoint_unavailable_message(Some("disk_pressure")).contains("disk_pressure"));
        assert!(
            checkpoint_unavailable_message(Some("permission_denied")).contains("permission_denied")
        );
        assert!(checkpoint_unavailable_message(Some("missing_file")).contains("missing_file"));
    }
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
    /// Bumped whenever a restore rewrote a folder: a list read that saw it move reads again.
    restore_seq: std::sync::atomic::AtomicU64,
    /// How many seals of each thread ended: a list of that thread that saw it move reads again
    /// (review r2). A neighbour's seal changes nothing a thread's list shows.
    seals_ended: Mutex<HashMap<ThreadId, u64>>,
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
    /// Identical lists of one run asked at the same time share one read (see [RunListKey]).
    run_lists: Coalescer<RunListKey, DiffList>,
    /// How many of those reads run at once, for this machine's windows and for other machines. A read
    /// holds its place to its end, also when its caller left, so asking and leaving again cannot pile
    /// up git processes.
    run_list_places: Arc<tokio::sync::Semaphore>,
    peer_run_list_places: Arc<tokio::sync::Semaphore>,
    /// Taken by a viewer's read before it queues for a folder's lock (see viewer_lock.rs).
    viewer_turns: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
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
    /// Test-only count of the restore safety reads.
    #[cfg(test)]
    safety_count: std::sync::atomic::AtomicUsize,
    /// Test-only step run once by the next write into the thread's `checkpoints` folder (index
    /// or revert markers), where the thread folder may disappear under it (a store delete).
    #[cfg(test)]
    write_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// The caller that captures for a thread; dropped without an answer (it left), its waiters try again.
struct LiveInflightGuard<'a> {
    svc: &'a CheckpointService,
    thread: ThreadId,
    tx: LiveInflightTx,
    rx: LiveInflightRx,
}

impl LiveInflightGuard<'_> {
    /// Lets no one else join: a caller from now on needs a capture of its own.
    fn close(&self) {
        let mut inflight = self
            .svc
            .live_inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if inflight
            .get(&self.thread)
            .is_some_and(|rx| rx.same_channel(&self.rx))
        {
            inflight.remove(&self.thread);
        }
    }
}

impl Drop for LiveInflightGuard<'_> {
    fn drop(&mut self) {
        self.close();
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
    /// The folder it seals: as written, then resolved before the seal queues for the folder.
    folder: PathBuf,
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
            error_reason: None,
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
            error_reason: None,
        });
    }
    index
}
