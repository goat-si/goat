//! Turn checkpoints and Changes tab diffs. Git refs under
//! `refs/goat/checkpoints/<base64url(threadId)>/turn/<n>` back a rebuildable index.
//! `vcs_diff` lists files first. `vcs_patch` loads selected paths up to 10,000,000 bytes.

mod after_run;
pub mod authored;
mod before_run;
mod branch_base;
pub mod capture;
mod capture_probe;
mod commit_cache;
mod commit_diff;
pub mod diff;
pub mod git;
#[cfg(test)]
mod git_probe;
mod index_files;
mod index_store;
mod issued;
mod lifecycle;
mod lists;
mod local_commits;
mod patches;
mod pr_scope;
pub mod pre_program;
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
pub use pre_program::{
    DEFAULT_PRE_PROGRAM_TIMEOUT, PRE_PROGRAM_FALLBACK_TOOL, PRE_PROGRAM_REF_PREFIX,
    PRE_PROGRAM_RETENTION_MAX_COUNT, PRE_PROGRAM_RETENTION_MS, PRE_PROGRAM_TOOL_TRAILER,
    PRE_PROGRAM_WORKTREE_TRAILER, PreProgramCaptureReport, PreProgramCaptureRequest,
    PreProgramSnapshot, RepoSnapshotOutcome, RestoredPreProgramSnapshot, sanitize_tool_label,
};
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

pub const BASELINE_CAPTURE_BUDGET: Duration = Duration::from_secs(5);
/// Tests extend the baseline budget under load and force timeouts using a held lock.
#[cfg(not(any(test, feature = "test-support")))]
const INITIAL_BASELINE_BUDGET: Duration = BASELINE_CAPTURE_BUDGET;
#[cfg(any(test, feature = "test-support"))]
const INITIAL_BASELINE_BUDGET: Duration = Duration::from_secs(60);
const BASELINE_TIMEOUTS_BEFORE_SKIP: u32 = 2;
/// Cache only totals for larger file lists.
const INDEX_FILES_MAX: usize = 2_000;
/// Most paths one `vcs_patch` may ask for (schema bound too).
pub const PATCH_PATHS_MAX: usize = 2_000;

const INDEX_VERSION: u32 = 1;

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
    status: String,
    commit: Option<String>,
    captured_at: String,
    /// When the run's turn was reserved (its run order; refs alone carry only commit times).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reserved_at: Option<String>,
    /// `GOAT-Start-Turn` identifies the predecessor or fresh baseline. Unknown starts have no list.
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
    /// Stable capture failure token shown in `DiffList.message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error_reason: Option<String>,
}

/// Map Git and checkpoint failures to stable client-facing tokens.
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

/// Reservation time or commit time in Unix milliseconds, zero if unknown.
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

#[derive(Debug, thiserror::Error)]
pub enum CheckpointWriteError {
    /// The thread disappeared and must never be recreated by a write.
    #[error("the thread folder is gone")]
    ThreadGone,
    /// Store read-only or hot log identity unverified. No write ran.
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

/// Exclusive worktree lease against overlapping runs, removals and restores until drop.
/// Return a user-facing explanation on refusal.
pub type FolderClaim =
    Arc<dyn Fn(&Path) -> Result<Box<dyn std::any::Any + Send>, String> + Send + Sync>;

/// Write under the store's thread lock after verifying hot-log identity. False skips the write.
pub type ThreadWriteGate = Arc<dyn Fn(&ThreadId, &mut dyn FnMut()) -> bool + Send + Sync>;

/// Check the weak store probe before each seal side effect to protect a successor host.
pub type HostAlive = Arc<dyn Fn() -> bool + Send + Sync>;

/// How long [CheckpointService::shutdown] waits for end-of-run seals before it stops them.
pub const SEAL_SHUTDOWN_WAIT: Duration = Duration::from_secs(10);
/// How long a stopped seal task gets to end after the stop (it ends at its next await).
const SEAL_STOP_WAIT: Duration = Duration::from_secs(2);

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
    /// Runs in known non-repositories skip turn reservation.
    not_repositories: Mutex<std::collections::HashSet<PathBuf>>,
    /// Bumped whenever a restore rewrote a folder: a list read that saw it move reads again.
    restore_seq: std::sync::atomic::AtomicU64,
    /// Retry lists only when their own thread's seal count changes.
    seals_ended: Mutex<HashMap<ThreadId, u64>>,
    issued: Mutex<issued::IssuedRanges>,
    patch_permits: tokio::sync::Semaphore,
    baseline_budget: std::sync::Mutex<Duration>,
    /// Reuse the commit for an unchanged tree to keep patch ranges stable.
    live_snapshots: Mutex<HashMap<ThreadId, (String, String)>>,
    /// Share one locked live capture per thread to avoid racing index writes.
    live_inflight: Mutex<HashMap<ThreadId, LiveInflightRx>>,
    run_lists: Coalescer<RunListKey, DiffList>,
    /// Keep local and peer permits until reads finish even if callers disconnect.
    run_list_places: Arc<tokio::sync::Semaphore>,
    peer_run_list_places: Arc<tokio::sync::Semaphore>,
    /// Taken by a viewer's read before it queues for a folder's lock (see viewer_lock.rs).
    viewer_turns: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Use the last restored baseline for safety checks until a turn starts or seals.
    last_restored: Mutex<HashMap<ThreadId, String>>,
    /// Starts wait without timeout while overlapping restores rewrite or clean the folder.
    restoring: Mutex<HashMap<PathBuf, tokio::sync::watch::Receiver<bool>>>,
    /// Restores wait for overlapping starts. An unknown folder overlaps everything.
    /// Lock only under `restoring` and never across an await.
    starting: Mutex<Vec<StartMark>>,
    next_start: std::sync::atomic::AtomicU64,
    /// Threads whose unreadable revert markers were already reported (one warning each).
    reverts_warned: Mutex<std::collections::HashSet<ThreadId>>,
    folder_claim: std::sync::OnceLock<FolderClaim>,
    /// The forge's pull requests linked to a thread, for the `pr` scope (unset: none linked).
    linked_pull_requests: std::sync::OnceLock<LinkedPullRequests>,
    thread_gate: std::sync::OnceLock<ThreadWriteGate>,
    host_alive: std::sync::OnceLock<HostAlive>,
    /// Register tasks under the shutdown latch so shutdown observes every released seal.
    seal_tasks: Mutex<SealTasks>,
    /// Mirror the shutdown latch to skip new index writes.
    closing: std::sync::atomic::AtomicBool,
    /// Fence seal side effects and thread writes on shutdown timeout or completion.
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

/// Resolve off the runtime workers. A timeout gives `None`, other failures use the given path.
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

/// Unknown keys overlap everything. Known keys overlap at equality or containment.
fn overlaps_key(a: Option<&Path>, b: Option<&Path>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => overlaps(a, b),
        _ => true,
    }
}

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
    /// Wait until the start blocks later restores or exits without marking its folder.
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

/// Revert-related refs present under a thread's checkpoint ref prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ThreadRevertRefs {
    pub(super) undo: Option<String>,
    pub(super) restored: bool,
    pub(super) redo: bool,
}

impl ThreadRevertRefs {
    pub(super) fn is_empty(&self) -> bool {
        self.undo.is_none() && !self.restored && !self.redo
    }
}

/// The index and any revert-related refs from the thread's checkpoint ref prefix in one git call.
async fn rebuild_index_and_reverts(
    thread: &ThreadId,
    cwd: &Path,
) -> (ThreadIndex, ThreadRevertRefs) {
    let base = thread_refs_prefix(thread.as_str());
    let turn_prefix = format!("{base}/turn/");
    let undo_name = format!("{base}/undo");
    let restored_name = format!("{base}/restored");
    let redo_name = format!("{base}/redo");
    let mut index = ThreadIndex {
        v: INDEX_VERSION,
        turns: Vec::new(),
    };
    let mut reverts = ThreadRevertRefs::default();
    let Ok(out) = Git::new(
        cwd,
        [
            "for-each-ref".to_owned(),
            "--format=%(refname)%00%(objectname)%00%(committerdate:iso-strict)%00%(contents)%00%00"
                .to_owned(),
            base,
        ],
    )
    .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, git::Overflow::Truncate)
    .run()
    .await
    else {
        return (index, reverts);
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
        if name == undo_name {
            if !commit.is_empty() {
                reverts.undo = Some(commit.to_owned());
            }
            continue;
        }
        if name == restored_name {
            reverts.restored = true;
            continue;
        }
        if name == redo_name {
            reverts.redo = true;
            continue;
        }
        let Some(turn) = name
            .strip_prefix(&turn_prefix)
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
    (index, reverts)
}

/// The index from the thread's refs: turn numbers, commits and the run trailer.
#[cfg(test)]
async fn rebuild_index(thread: &ThreadId, cwd: &Path) -> ThreadIndex {
    rebuild_index_and_reverts(thread, cwd).await.0
}
