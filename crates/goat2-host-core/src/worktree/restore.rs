//! Host worktree status and restore (`Command::GetThreadWorkspaceStatus`,
//! `Command::RestoreThreadWorkspace`; Part 5 S7c / P5-W Slice A4).
//!
//! Lifted from GOAT v1 at `916b5ccc1b2`:
//! - `apps/server/src/orchestration-v2/goat/ThreadWorkspaceService.ts` (`load`, `status`,
//!   `restoreInPlace`, `startFresh`, `replace`),
//! - `apps/server/src/orchestration-v2/goat/restoreThreadWorkspace.ts` (`verifyInterruptedRestore`,
//!   `archiveIncomplete`, `restoreMissing`),
//! - `apps/server/src/orchestration-v2/goat/RecreateWorktree.ts` (`recreateMissingWorktree`),
//! - `apps/server/src/orchestration-v2/goat/restoreSnapshot.ts` (`applySnapshotToWorktree`,
//!   `verifyWorktreeRegistration`, `verifyRestoredWorktree`),
//! - `apps/server/src/orchestration-v2/goat/restorePending.ts` (`RestorePending`),
//! - `apps/server/src/orchestration-v2/goat/setAsideFolder.ts` (`SetAsideFolder`).
//!
//! GOAT 2 addition: interrupted rename-to-trash recovery (`worktree/removal.rs` moves worktrees to
//! `<data dir>/trash/worktrees/<name>-<stamp>-<id>` before removing git's admin entry). When a
//! removal stopped before forgetting the admin entry and a trash entry still unambiguously matches
//! both the worktree's admin entry and branch, restore moves it back atomically before falling
//! back to 30-day snapshot or branch recreation.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::storage_cleanup::{
    CleanupPath, CleanupText, ThreadWorkspaceRestoreFailure, ThreadWorkspaceRestoreResult,
    ThreadWorkspaceState, ThreadWorkspaceStatus, WorkspaceRestoreMode, WorkspaceRestoredFrom,
    WorkspaceSetupScript, WorkspaceStartedFrom, WorktreeSnapshot,
};
use goat2_contracts::{
    IsoDateTime, ProjectScript, ThreadCard, ThreadEnvMode, ThreadId, ThreadStatus, ThreadWorkspace,
    WorktreePreparation,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::create::{CreateWorktreeInput, create_worktree, primary_remote, release_worktree};
use super::directory::{
    is_managed_worktree_path, managed_worktrees_directories, normalize, same_real_path,
};
use super::git::{Git, GitOptions, QUICK_TIMEOUT, complete};
use super::setup_script::{
    ProjectScriptSpec, SetupScriptEnvOptions, SetupScriptGuardOptions, default_shell,
    resolve_project_setup_with_source, run_setup_script_guarded_with_started,
};
use super::snapshot::{SnapshotRow, now_ms, sync_dir_after_rename};
use super::wiring::workspace_changed;

const OP: &str = "worktree.restore";
const RESTORE_GIT_TIMEOUT: Duration = Duration::from_secs(300);
const MARKER_FILENAME: &str = "goat-restore-pending";
/// `git worktree remove` on Windows (and interrupted removals) can leave only these directories
/// behind without a `.git` checkout link (v1 `setAsideFolder.ts:10`).
const LEFTOVER_ENTRIES: [&str; 2] = ["node_modules", ".next"];

/// Why `RestoreThreadWorkspace` was refused or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreError {
    pub kind: RestoreErrorKind,
    pub message: String,
    /// True only for refusals returned before any disk/git mutation happened.
    pub passing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreErrorKind {
    ThreadNotFound,
    ProjectUnavailable,
    NotAWorktreeThread,
    RestartRequired,
    Busy,
    SnapshotConflict,
    GitFailed,
    SetupFailed,
    VerifyFailed,
    Unavailable,
}

impl RestoreError {
    fn passing(kind: RestoreErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            passing: true,
        }
    }

    fn failed(kind: RestoreErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            passing: false,
        }
    }

    pub fn wire_reason(&self) -> &'static str {
        match self.kind {
            RestoreErrorKind::ThreadNotFound => "thread_not_found",
            RestoreErrorKind::ProjectUnavailable => {
                ThreadWorkspaceRestoreFailure::ProjectUnavailable.as_str()
            }
            RestoreErrorKind::NotAWorktreeThread => {
                ThreadWorkspaceRestoreFailure::NotAWorktreeThread.as_str()
            }
            RestoreErrorKind::RestartRequired => "restart_required",
            RestoreErrorKind::Busy => ThreadWorkspaceRestoreFailure::Busy.as_str(),
            RestoreErrorKind::SnapshotConflict => {
                ThreadWorkspaceRestoreFailure::SnapshotConflict.as_str()
            }
            RestoreErrorKind::GitFailed => ThreadWorkspaceRestoreFailure::GitFailed.as_str(),
            RestoreErrorKind::SetupFailed => ThreadWorkspaceRestoreFailure::SetupFailed.as_str(),
            RestoreErrorKind::VerifyFailed => ThreadWorkspaceRestoreFailure::VerifyFailed.as_str(),
            RestoreErrorKind::Unavailable => "not_available",
        }
    }
}

struct LoadedThread {
    card: ThreadCard,
    project_root: PathBuf,
    raw_worktree_path: String,
    worktree_path: PathBuf,
    branch: String,
    project_scripts: Vec<ProjectScript>,
}

fn managed_roots(host: &crate::core::Host) -> Vec<PathBuf> {
    let default_dir = host.inner.opts.data_dir.join("worktrees");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    managed_worktrees_directories("", &[], &default_dir, home.as_deref())
}

fn is_fenced(host: &crate::core::Host, thread_id: &ThreadId) -> bool {
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .get(thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
}

pub(crate) fn card_is_busy(host: &crate::core::Host, card: &ThreadCard) -> bool {
    let preparing = card.workspace.as_ref().is_some_and(|w| {
        matches!(
            w.preparation,
            Some(WorktreePreparation::Preparing | WorktreePreparation::Unknown(_))
        )
    });
    if card.active_run_id.is_some()
        || card.open_asks > 0
        || card.open_resends.unwrap_or(0) > 0
        || preparing
        || matches!(
            card.status,
            ThreadStatus::Queued
                | ThreadStatus::Running
                | ThreadStatus::NeedsYou
                | ThreadStatus::Unknown(_)
        )
    {
        return true;
    }
    if host
        .inner
        .store
        .fold(&card.id)
        .is_some_and(|fold| fold.active_run_id.is_some())
    {
        return true;
    }
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .get(&card.id)
        .is_some_and(|rt| {
            rt.busy || rt.active_run.is_some() || rt.start_gate.is_some() || rt.live_subagents > 0
        })
}

fn is_valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Ask an existing thread actor to stop its warm idle engine session before restoring or rebinding
/// the thread's worktree. If the actor is not idle (running, pending start, open session request,
/// or live subagent), refuses with `Busy` (passing).
async fn stop_idle_session(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<(), RestoreError> {
    host.stop_idle_session_for_workspace(thread_id)
        .await
        .map_err(|()| {
            RestoreError::passing(
                RestoreErrorKind::Busy,
                "The thread is running or has an active session. Try again when it is idle.",
            )
        })
}

fn is_valid_abs_path(raw: &str) -> bool {
    !raw.is_empty() && !raw.contains('\0') && Path::new(raw).is_absolute()
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn is_recreatable_worktree_path(raw: &str, roots: &[PathBuf]) -> bool {
    if !is_valid_abs_path(raw) {
        return false;
    }
    let path = Path::new(raw);
    !is_symlink(path) && is_managed_worktree_path(path, roots)
}

fn load_thread(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<LoadedThread, RestoreError> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ThreadNotFound,
            "thread not found",
        ));
    };
    let Some(workspace) = card.workspace.as_ref() else {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            "This thread does not use a worktree.",
        ));
    };
    let (Some(raw_wt), Some(branch)) = (
        workspace.worktree_path.as_deref().filter(|s| !s.is_empty()),
        workspace.branch.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            "This thread does not use a worktree.",
        ));
    };
    if !is_valid_abs_path(raw_wt) {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            "This thread's worktree path is not valid.",
        ));
    }
    let (project_root, project_scripts) = if let Some(pid) = &card.project_id {
        let Ok(projects) = host.inner.forge.projects() else {
            return Err(RestoreError::passing(
                RestoreErrorKind::ProjectUnavailable,
                "The thread's project is no longer available.",
            ));
        };
        let Some(project) = projects.get(pid, false) else {
            return Err(RestoreError::passing(
                RestoreErrorKind::ProjectUnavailable,
                "The thread's project is no longer available.",
            ));
        };
        (
            PathBuf::from(project.workspace_root.as_str()),
            project.scripts,
        )
    } else if let Ok(projects) = host.inner.forge.projects()
        && let Ok(Some(project)) = projects.get_by_workspace_root(&workspace.root, false)
    {
        (
            PathBuf::from(project.workspace_root.as_str()),
            project.scripts,
        )
    } else if is_valid_abs_path(&workspace.root) {
        (PathBuf::from(&workspace.root), Vec::new())
    } else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ProjectUnavailable,
            "The thread's project is no longer available.",
        ));
    };
    let raw_worktree_path = raw_wt.to_string();
    let worktree_path = normalize(Path::new(&raw_worktree_path));
    let branch = branch.to_string();
    Ok(LoadedThread {
        card,
        project_root,
        raw_worktree_path,
        worktree_path,
        branch,
        project_scripts,
    })
}

fn cleanup_path(path: &Path) -> Result<CleanupPath, RestoreError> {
    let s = path.to_string_lossy().into_owned();
    if s.encode_utf16().count() > 4096 {
        return Err(RestoreError::failed(
            RestoreErrorKind::GitFailed,
            "Worktree path exceeds protocol limit.",
        ));
    }
    Ok(CleanupPath(s))
}

fn cleanup_text(raw: impl Into<String>) -> Result<CleanupText, RestoreError> {
    let s = raw.into();
    if s.encode_utf16().count() > 1024 {
        return Err(RestoreError::failed(
            RestoreErrorKind::GitFailed,
            "Worktree metadata value exceeds protocol limit.",
        ));
    }
    Ok(CleanupText(s))
}

fn bounded_text(raw: impl Into<String>) -> CleanupText {
    let mut s = raw.into();
    while s.encode_utf16().count() > 1024 {
        s.pop();
    }
    CleanupText(s)
}

fn iso(ms: i64) -> IsoDateTime {
    IsoDateTime(
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

fn wire_snapshot(row: &SnapshotRow) -> Option<WorktreeSnapshot> {
    let path = row.worktree_path.to_string_lossy().into_owned();
    if path.encode_utf16().count() > 4096 {
        return None;
    }
    Some(WorktreeSnapshot {
        thread_id: ThreadId::from(row.thread_id.as_str()),
        worktree_path: CleanupPath(path),
        branch: row.branch.clone().map(bounded_text),
        base_ref: row.base_ref.clone().map(bounded_text),
        head_sha: bounded_text(row.head_sha.clone()),
        snapshot_ref: bounded_text(row.snapshot_ref.clone()),
        snapshot_sha: bounded_text(row.snapshot_sha.clone()),
        created_at: iso(row.created_at),
        reason: bounded_text(row.reason.clone()),
    })
}

// ---------------------------------------------------------------------------
// RestorePending marker (v1 restorePending.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PendingRestoredFrom {
    Snapshot,
    Branch,
    RemoteBranch,
    Base,
}

impl From<PendingRestoredFrom> for WorkspaceRestoredFrom {
    fn from(value: PendingRestoredFrom) -> Self {
        match value {
            PendingRestoredFrom::Snapshot => Self::Snapshot,
            PendingRestoredFrom::Branch => Self::Branch,
            PendingRestoredFrom::RemoteBranch => Self::RemoteBranch,
            PendingRestoredFrom::Base => Self::Base,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestorePendingState {
    restored_from: PendingRestoredFrom,
    head_sha: String,
    snapshot_sha: Option<String>,
    snapshot_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    applied: Option<bool>,
}

fn marker_filename(worktree_path: &Path) -> String {
    let canonical = canonical_or_normalized(worktree_path);
    let mut key = canonical.to_string_lossy().into_owned();
    if !cfg!(target_os = "linux") {
        key = key.to_lowercase();
    }
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.json")
}

fn canonical_or_normalized(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(real) => real,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical_or_normalized(parent).join(name),
            _ => normalize(path),
        },
    }
}

fn sidecar_marker(data_dir: &Path, worktree_path: &Path) -> PathBuf {
    data_dir
        .join("worktree-restore-pending")
        .join(marker_filename(worktree_path))
}

fn worktree_admin_from_dotgit(worktree_path: &Path) -> Option<PathBuf> {
    let pointer = std::fs::read_to_string(worktree_path.join(".git")).ok()?;
    let rest = pointer.strip_prefix("gitdir:")?.trim();
    if rest.is_empty() {
        return None;
    }
    let target = Path::new(rest);
    Some(if target.is_absolute() {
        normalize(target)
    } else {
        normalize(&worktree_path.join(target))
    })
}

fn legacy_marker(worktree_path: &Path) -> Option<PathBuf> {
    worktree_admin_from_dotgit(worktree_path).map(|admin| admin.join(MARKER_FILENAME))
}

async fn common_git_dir(
    git: &Git,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(root) = project_root {
        let standard = root.join(".git");
        if standard.is_dir() {
            return Some(standard);
        }
        if let Ok(out) = git_text(
            git,
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            QUICK_TIMEOUT,
        )
        .await
            && !out.is_empty()
        {
            return Some(normalize(&root.join(out)));
        }
    }
    let admin = worktree_admin_from_dotgit(worktree_path)?;
    let commondir = std::fs::read_to_string(admin.join("commondir")).ok()?;
    let trimmed = commondir.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(normalize(&admin.join(trimmed)))
}

async fn shared_marker(
    git: &Git,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    let common = common_git_dir(git, worktree_path, project_root).await?;
    Some(
        common
            .join(MARKER_FILENAME)
            .join(marker_filename(worktree_path)),
    )
}

async fn find_pending_marker(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    let linked = worktree_path.join(".git").exists();
    if (linked || project_root.is_some())
        && let Some(shared) = shared_marker(git, worktree_path, project_root).await
        && shared.exists()
    {
        return Some(shared);
    }
    let sidecar = sidecar_marker(data_dir, worktree_path);
    if sidecar.exists() {
        return Some(sidecar);
    }
    if linked
        && let Some(legacy) = legacy_marker(worktree_path)
        && legacy.exists()
    {
        return Some(legacy);
    }
    None
}

async fn pending_marked(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> bool {
    find_pending_marker(git, data_dir, worktree_path, project_root)
        .await
        .is_some()
}

async fn read_pending_strict(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Result<Option<RestorePendingState>, String> {
    let Some(marker) = find_pending_marker(git, data_dir, worktree_path, project_root).await else {
        return Ok(None);
    };
    let bytes = match std::fs::read(&marker) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not read restore marker: {e}")),
    };
    let state = serde_json::from_slice::<RestorePendingState>(&bytes)
        .map_err(|e| format!("could not decode restore marker: {e}"))?;
    if !is_valid_oid(&state.head_sha)
        || state
            .snapshot_sha
            .as_deref()
            .is_some_and(|sha| !is_valid_oid(sha))
    {
        return Err("restore marker contains an invalid git object id".into());
    }
    Ok(Some(state))
}

async fn write_pending(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
    state: &RestorePendingState,
) -> Result<(), String> {
    let marker = match shared_marker(git, worktree_path, project_root).await {
        Some(p) => p,
        None => {
            legacy_marker(worktree_path).unwrap_or_else(|| sidecar_marker(data_dir, worktree_path))
        }
    };
    let dir = marker.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("could not create restore marker directory: {e}"))?;
    let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(
        ".goat-restore-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    if let Err(e) = std::fs::rename(&tmp, &marker) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    sync_dir_after_rename(dir);
    Ok(())
}

async fn clear_pending(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Result<(), String> {
    let mut targets = vec![sidecar_marker(data_dir, worktree_path)];
    if let Some(shared) = shared_marker(git, worktree_path, project_root).await {
        targets.push(shared);
    }
    if let Some(legacy) = legacy_marker(worktree_path) {
        targets.push(legacy);
    }
    for target in targets {
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not clear restore marker: {e}")),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Set-aside leftover folder handling (v1 setAsideFolder.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderContents {
    Absent,
    Checkout,
    Empty,
    Leftovers,
    Files,
}

fn inspect_folder_contents(worktree_path: &Path) -> FolderContents {
    if !worktree_path.exists() {
        return FolderContents::Absent;
    }
    if worktree_path.join(".git").exists() {
        return FolderContents::Checkout;
    }
    let Ok(read_dir) = std::fs::read_dir(worktree_path) else {
        return FolderContents::Checkout;
    };
    let mut count = 0usize;
    let mut all_leftovers = true;
    for entry in read_dir {
        let Ok(entry) = entry else {
            return FolderContents::Checkout;
        };
        count += 1;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let is_leftover_name = LEFTOVER_ENTRIES.iter().any(|allowed| *allowed == name_str);
        let is_dir = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());
        if !(is_leftover_name && is_dir) {
            all_leftovers = false;
        }
    }
    if count == 0 {
        FolderContents::Empty
    } else if all_leftovers {
        FolderContents::Leftovers
    } else {
        FolderContents::Files
    }
}

fn set_aside_sentence(set_aside_path: &Path) -> String {
    format!(
        "The files that were in the folder are now in {}.",
        set_aside_path.display()
    )
}

/// GOAT 1 #3690: a folder a restore sets aside takes the shells of the terminals inside it along
/// under its old name, so their commands would edit the moved files with nothing on screen saying
/// so. Right before the move (the caller holds the folder's exclusive lease, so no GOAT terminal
/// opens there meanwhile: `TerminalService` open guard) this host's terminals of the restoring thread
/// inside it are closed. Any other live terminal there (another thread's, another GOAT server's, the
/// person's own) refuses the move instead of being killed, and so does a list that fails or does not
/// answer in 5 s, or a close that fails: in doubt the folder stays where it is.
async fn close_terminals_before_set_aside(
    host: &crate::core::Host,
    thread_id: &ThreadId,
    folder: &Path,
) -> Result<(), String> {
    let service = host.inner.files.terminals();
    let unchecked = || {
        format!(
            "GOAT couldn't check the terminals open in {}, so it was left where it is. Try again.",
            folder.display()
        )
    };
    let under = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        service.terminals_under_path(folder),
    )
    .await
    {
        Ok(Ok(under)) => under,
        Ok(Err(err)) => {
            tracing::warn!(path = %folder.display(), error = %err, "could not list terminals in a folder a restore sets aside");
            return Err(unchecked());
        }
        Err(_) => {
            tracing::warn!(path = %folder.display(), "listing terminals in a folder a restore sets aside timed out");
            return Err(unchecked());
        }
    };
    let others = under.others_live
        + under
            .own
            .iter()
            .filter(|t| t.live && t.thread_id != thread_id.as_str())
            .count();
    if others > 0 {
        return Err(format!(
            "A terminal that is not this thread's is open in {}. Close it, then try again.",
            folder.display()
        ));
    }
    for terminal in under
        .own
        .iter()
        .filter(|t| t.thread_id == thread_id.as_str())
    {
        if let Err(err) = service.close(&terminal.address).await {
            tracing::warn!(path = %folder.display(), error = %err, "could not close a terminal in a folder a restore sets aside");
            return Err(format!(
                "GOAT couldn't close this thread's terminal in {}, so it was left where it is. Close it, then try again.",
                folder.display()
            ));
        }
    }
    Ok(())
}
fn move_leftovers_aside(worktree_path: &Path) -> Result<PathBuf, String> {
    let parent = worktree_path
        .parent()
        .ok_or_else(|| "worktree path has no parent directory".to_string())?;
    let base = worktree_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".into());
    let stamp = chrono::Utc::now().format("%Y-%m-%dT%H-%M-%SZ");
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let target = parent.join(format!("{base}-set-aside-{stamp}-{suffix}"));
    std::fs::rename(worktree_path, &target).map_err(|e| {
        format!(
            "GOAT couldn't move the leftover folder at {} aside: {e}",
            worktree_path.display()
        )
    })?;
    Ok(target)
}

fn put_back_set_aside(worktree_path: &Path, set_aside_path: &Path) -> bool {
    if worktree_path.exists() && std::fs::remove_dir(worktree_path).is_err() {
        return false;
    }
    std::fs::rename(set_aside_path, worktree_path).is_ok()
}

// ---------------------------------------------------------------------------
// Git helpers & Snapshot application/verification (v1 restoreSnapshot.ts)
// ---------------------------------------------------------------------------

async fn git_text(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let out = git
        .run(
            OP,
            cwd,
            args,
            GitOptions {
                timeout: Some(timeout),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.detail)?;
    complete(OP, cwd, &out).map_err(|e| e.detail)?;
    Ok(out.stdout.trim().to_string())
}

async fn git_raw(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    env: Vec<(String, String)>,
    stdin: Option<String>,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let out = git
        .run(
            OP,
            cwd,
            args,
            GitOptions {
                env,
                raw_stdout: true,
                stdin,
                timeout: Some(timeout),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.detail)?;
    complete(OP, cwd, &out).map_err(|e| e.detail)?;
    Ok(out.stdout_bytes)
}

async fn head_of(git: &Git, cwd: &Path) -> String {
    git_text(git, cwd, &["rev-parse", "HEAD"], QUICK_TIMEOUT)
        .await
        .unwrap_or_default()
}

struct TempIndexDir(PathBuf);

impl TempIndexDir {
    fn new() -> std::io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("goat-restore-{}", uuid::Uuid::new_v4().simple()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }

    fn index_path(&self) -> PathBuf {
        self.0.join("index")
    }
}

impl Drop for TempIndexDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_index_preserving_mtime(source: &Path, target: &Path) -> std::io::Result<()> {
    let modified = std::fs::metadata(source)?.modified()?;
    std::fs::copy(source, target)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(target)?
        .set_modified(modified)
}

/// Ensures a relative path from git stays strictly inside `root` without traversal or symlinks.
fn confined_snapshot_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.contains('\0') {
        return Err("Invalid snapshot path".into());
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err("Invalid snapshot path".into());
    }
    let mut current = root.to_path_buf();
    let components: Vec<_> = rel_path.components().collect();
    if components.is_empty() {
        return Err("Invalid snapshot path".into());
    }
    for (idx, comp) in components.iter().enumerate() {
        match comp {
            Component::Normal(part) => {
                current.push(part);
                // Reject escaping through a symlink on any parent directory.
                if idx + 1 < components.len()
                    && std::fs::symlink_metadata(&current).is_ok_and(|m| m.file_type().is_symlink())
                {
                    return Err("Invalid snapshot path".into());
                }
            }
            _ => return Err("Invalid snapshot path".into()),
        }
    }
    if !current.starts_with(root) || current == root {
        return Err("Invalid snapshot path".into());
    }
    Ok(current)
}

/// Port of v1 `applySnapshotToWorktree` (`restoreSnapshot.ts:105-211`).
async fn apply_snapshot_to_worktree(
    git: &Git,
    worktree_path: &Path,
    snapshot_sha: &str,
) -> Result<(), String> {
    if !is_valid_oid(snapshot_sha) {
        return Err("invalid snapshot object id".into());
    }
    let cwd = std::fs::canonicalize(worktree_path)
        .map_err(|e| format!("could not resolve worktree path: {e}"))?;
    let parent1 = format!("{snapshot_sha}^1");
    let parent2 = format!("{snapshot_sha}^2");

    // 1. Remove files deleted between HEAD (^1) and the working-tree snapshot.
    let deleted_bytes = git_raw(
        git,
        &cwd,
        &[
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            "--diff-filter=D",
            "--end-of-options",
            &parent1,
            snapshot_sha,
            "--",
        ],
        vec![],
        None,
        RESTORE_GIT_TIMEOUT,
    )
    .await?;
    let deleted_text =
        String::from_utf8(deleted_bytes).map_err(|_| "non-UTF-8 snapshot path".to_string())?;
    let deleted_names: Vec<&str> = deleted_text.split('\0').filter(|s| !s.is_empty()).collect();
    for name in &deleted_names {
        let target = confined_snapshot_path(&cwd, name)?;
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == std::io::ErrorKind::IsADirectory => {
                std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
            }
            Err(e) => return Err(e.to_string()),
        }
        let mut parent = target.parent();
        while let Some(dir) = parent {
            if dir == cwd || !dir.starts_with(&cwd) {
                break;
            }
            match std::fs::remove_dir(dir) {
                Ok(()) => parent = dir.parent(),
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        || e.kind() == std::io::ErrorKind::DirectoryNotEmpty =>
                {
                    break;
                }
                Err(_) => break,
            }
        }
    }

    // 2. Clear skip-worktree / assume-unchanged flags on deleted paths (v1 restoreSnapshot.ts:158-173).
    if !deleted_names.is_empty() {
        let removed: HashSet<&str> = deleted_names.iter().copied().collect();
        let ls_bytes = git_raw(
            git,
            &cwd,
            &["ls-files", "-v", "-z"],
            vec![],
            None,
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
        let ls_text = String::from_utf8_lossy(&ls_bytes);
        let flagged: Vec<(char, &str)> = ls_text
            .split('\0')
            .filter_map(|entry| {
                let mut chars = entry.chars();
                let tag = chars.next()?;
                let space = chars.next()?;
                if space != ' ' || !matches!(tag, 'S' | 's' | 'h') {
                    return None;
                }
                let path = &entry[2..];
                removed.contains(path).then_some((tag, path))
            })
            .collect();
        for (flag, tags) in [
            ("--no-skip-worktree", &['S', 's'][..]),
            ("--no-assume-unchanged", &['s', 'h'][..]),
        ] {
            let names: Vec<&str> = flagged
                .iter()
                .filter(|(t, _)| tags.contains(t))
                .map(|(_, p)| *p)
                .collect();
            if !names.is_empty() {
                let mut stdin = names.join("\0");
                stdin.push('\0');
                git_raw(
                    git,
                    &cwd,
                    &["update-index", flag, "-z", "--stdin"],
                    vec![],
                    Some(stdin),
                    RESTORE_GIT_TIMEOUT,
                )
                .await?;
            }
        }
    }

    // 3. Checkout added/modified/typechanged working-tree files using a private temporary index.
    let changed_bytes = git_raw(
        git,
        &cwd,
        &[
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            "--diff-filter=AMT",
            "--end-of-options",
            &parent1,
            snapshot_sha,
            "--",
        ],
        vec![],
        None,
        RESTORE_GIT_TIMEOUT,
    )
    .await?;
    if !changed_bytes.is_empty() {
        let changed_text =
            String::from_utf8(changed_bytes).map_err(|_| "non-UTF-8 snapshot path".to_string())?;
        for name in changed_text.split('\0').filter(|s| !s.is_empty()) {
            confined_snapshot_path(&cwd, name)?;
        }
        let tmp = TempIndexDir::new().map_err(|e| e.to_string())?;
        let index = tmp.index_path();
        let env = vec![(
            "GIT_INDEX_FILE".to_string(),
            index.to_string_lossy().into_owned(),
        )];
        git_raw(
            git,
            &cwd,
            &["read-tree", "--end-of-options", snapshot_sha],
            env.clone(),
            None,
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
        git_raw(
            git,
            &cwd,
            &["checkout-index", "-f", "-z", "--stdin"],
            env,
            Some(changed_text),
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
    }

    // 4. Restore staged index entries from ^2 using literal pathspecs so bracketed routes
    //    (e.g. `app/users/[id]/page.tsx`) or glob characters are never expanded as globs.
    let staged_bytes = git_raw(
        git,
        &cwd,
        &[
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            "--end-of-options",
            &parent1,
            &parent2,
            "--",
        ],
        vec![],
        None,
        RESTORE_GIT_TIMEOUT,
    )
    .await?;
    if !staged_bytes.is_empty() {
        let staged_text =
            String::from_utf8(staged_bytes).map_err(|_| "non-UTF-8 snapshot path".to_string())?;
        for name in staged_text.split('\0').filter(|s| !s.is_empty()) {
            confined_snapshot_path(&cwd, name)?;
        }
        let source_arg = format!("--source={parent2}");
        git_raw(
            git,
            &cwd,
            &[
                "--literal-pathspecs",
                "restore",
                "--staged",
                &source_arg,
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            vec![("GIT_LITERAL_PATHSPECS".to_string(), "1".to_string())],
            Some(staged_text),
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
    }

    Ok(())
}

/// Port of v1 `verifyWorktreeRegistration` (`restoreSnapshot.ts:215-242`).
async fn verify_worktree_registration(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
) -> Result<(), String> {
    let common_of = async |cwd: &Path| -> Result<PathBuf, String> {
        let raw = git_text(
            git,
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            QUICK_TIMEOUT,
        )
        .await?;
        std::fs::canonicalize(cwd.join(&raw)).map_err(|_| "worktree registration".to_string())
    };
    let project_git = common_of(project_root).await?;
    let checkout_git = common_of(worktree_path).await?;
    let admin_raw = git_text(
        git,
        worktree_path,
        &["rev-parse", "--absolute-git-dir"],
        QUICK_TIMEOUT,
    )
    .await?;
    let admin =
        std::fs::canonicalize(&admin_raw).map_err(|_| "worktree registration".to_string())?;
    let registrations = project_git.join("worktrees");
    if checkout_git != project_git || admin.parent() != Some(registrations.as_path()) {
        return Err("repository or worktree registration".into());
    }
    let pointer = std::fs::read_to_string(admin.join("gitdir"))
        .map_err(|_| "worktree registration".to_string())?;
    let backlink = std::fs::canonicalize(admin.join(pointer.trim()))
        .map_err(|_| "worktree registration".to_string())?;
    let dotgit = std::fs::canonicalize(worktree_path.join(".git"))
        .map_err(|_| "worktree registration".to_string())?;
    if backlink != dotgit {
        return Err("worktree registration".into());
    }
    Ok(())
}

/// Port of v1 `verifyRestoredWorktree` (`restoreSnapshot.ts:244-290`).
async fn verify_restored_worktree(
    git: &Git,
    worktree_path: &Path,
    expected_path: &Path,
    branch: &str,
    expected_head: Option<&str>,
    snapshot_sha: Option<&str>,
) -> Result<(), String> {
    let cwd = std::fs::canonicalize(worktree_path).map_err(|_| "path".to_string())?;
    let expected = std::fs::canonicalize(expected_path).map_err(|_| "path".to_string())?;
    if cwd != expected {
        return Err("path".into());
    }
    let toplevel = git_text(git, &cwd, &["rev-parse", "--show-toplevel"], QUICK_TIMEOUT).await?;
    let toplevel_real = std::fs::canonicalize(&toplevel).map_err(|_| "toplevel".to_string())?;
    if toplevel_real != expected {
        return Err("toplevel".into());
    }
    let sym = git_text(git, &cwd, &["symbolic-ref", "HEAD"], QUICK_TIMEOUT).await?;
    if sym != format!("refs/heads/{branch}") {
        return Err("branch".into());
    }
    if let Some(expected_head) = expected_head {
        let head = git_text(git, &cwd, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
        if head != expected_head {
            return Err("head".into());
        }
    }
    if let Some(snap) = snapshot_sha {
        if !is_valid_oid(snap) {
            return Err("snapshot".into());
        }
        let sparse = git_text(
            git,
            &cwd,
            &[
                "config",
                "--type=bool",
                "--default=false",
                "core.sparseCheckout",
            ],
            QUICK_TIMEOUT,
        )
        .await?
        .starts_with("true");
        let index_rel = git_text(
            git,
            &cwd,
            &["rev-parse", "--git-path", "index"],
            QUICK_TIMEOUT,
        )
        .await?;
        let index_src = cwd.join(index_rel);
        let tmp = TempIndexDir::new().map_err(|_| "verification".to_string())?;
        let tmp_index = tmp.index_path();
        copy_index_preserving_mtime(&index_src, &tmp_index)
            .map_err(|_| "verification".to_string())?;
        let env = vec![(
            "GIT_INDEX_FILE".to_string(),
            tmp_index.to_string_lossy().into_owned(),
        )];
        let mut add_args = vec!["add", "-A"];
        if sparse {
            add_args.push("--sparse");
        }
        add_args.push("--");
        git_raw(git, &cwd, &add_args, env.clone(), None, RESTORE_GIT_TIMEOUT).await?;
        let actual_tree_bytes =
            git_raw(git, &cwd, &["write-tree"], env, None, RESTORE_GIT_TIMEOUT).await?;
        let actual_tree = String::from_utf8_lossy(&actual_tree_bytes)
            .trim()
            .to_string();
        let expected_tree = git_text(
            git,
            &cwd,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{snap}^{{tree}}"),
            ],
            QUICK_TIMEOUT,
        )
        .await?;
        if actual_tree != expected_tree {
            return Err("worktree-tree".into());
        }
        let actual_index_tree = git_text(git, &cwd, &["write-tree"], RESTORE_GIT_TIMEOUT).await?;
        let expected_index_tree = git_text(
            git,
            &cwd,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{snap}^2^{{tree}}"),
            ],
            QUICK_TIMEOUT,
        )
        .await?;
        if actual_index_tree != expected_index_tree {
            return Err("index-tree".into());
        }
    }
    Ok(())
}

/// Port of v1 `verifyInterruptedRestore` (`restoreThreadWorkspace.ts:45-78`).
async fn verify_interrupted_restore(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    state: &RestorePendingState,
) -> Result<(), String> {
    if state.applied == Some(false) || (state.snapshot_sha.is_some() && state.applied != Some(true))
    {
        return Err("snapshot".into());
    }
    if !is_valid_oid(&state.head_sha) {
        return Err("head".into());
    }
    verify_worktree_registration(git, project_root, worktree_path).await?;
    let head = git_text(git, worktree_path, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
    if !is_valid_oid(&head) {
        return Err("head".into());
    }
    git_text(
        git,
        worktree_path,
        &[
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            &state.head_sha,
            &head,
        ],
        QUICK_TIMEOUT,
    )
    .await
    .map_err(|_| "head".to_string())?;
    verify_restored_worktree(git, worktree_path, worktree_path, branch, Some(&head), None).await
}

async fn is_present(git: &Git, data_dir: &Path, worktree_path: &Path, project_root: &Path) -> bool {
    if !worktree_path.join(".git").exists() {
        return false;
    }
    !pending_marked(git, data_dir, worktree_path, Some(project_root)).await
}

// ---------------------------------------------------------------------------
// Stale admin entry cleanup (scoped only to THIS worktree, never other drives)
// ---------------------------------------------------------------------------

async fn forget_stale_entry_for_path(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
) -> Result<(), String> {
    if worktree_path.join(".git").exists() {
        return Ok(());
    }
    let Some(common) = common_git_dir(git, worktree_path, Some(project_root)).await else {
        return Ok(());
    };
    let worktrees_admin = common.join("worktrees");
    if !worktrees_admin.is_dir() {
        return Ok(());
    }
    let _admin = super::admin::lock(git, project_root).await.map_err(|e| {
        format!(
            "could not lock the repository's worktree list: {}",
            e.detail
        )
    })?;
    let Ok(entries) = std::fs::read_dir(&worktrees_admin) else {
        return Ok(());
    };
    let target_dotgit = worktree_path.join(".git");
    for entry in entries.flatten() {
        let admin_dir = entry.path();
        if !admin_dir.is_dir() {
            continue;
        }
        let Ok(pointer) = std::fs::read_to_string(admin_dir.join("gitdir")) else {
            continue;
        };
        let pointed = normalize(&admin_dir.join(pointer.trim()));
        if same_real_path(&pointed, &target_dotgit) {
            if admin_dir.join("locked").exists() {
                continue;
            }
            let _ = std::fs::remove_dir_all(&admin_dir);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Interrupted rename-to-trash recovery (GOAT 2 removal.rs interop)
// ---------------------------------------------------------------------------

/// Parse the UTC move timestamp from a `removal.rs` trash folder name:
/// `<base_name>-<YYYYMMDDTHHMMSSZ>-<8 hex>`.
fn trash_moved_at_ms(base_name: &str, entry_name: &str) -> Option<i64> {
    let rest = entry_name.strip_prefix(base_name)?.strip_prefix('-')?;
    let (stamp, id) = rest.rsplit_once('-')?;
    if id.len() != 8 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let at = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    Some(at.and_utc().timestamp_millis())
}

/// If a prior `removal.rs` run moved `worktree_path` to `<data_dir>/trash/worktrees/<name>-<stamp>-<id>`
/// and stopped before removing its git admin dir (so git's admin entry still points to `worktree_path/.git`
/// and exactly one trash folder unambiguously matches both that admin entry and branch, without
/// predating the admin entry), atomically move the trash folder back to `worktree_path` under the
/// repository's admin lock with a `RestorePending` marker written before the rename.
async fn try_recover_from_trash(
    git: &Git,
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
) -> Result<Option<String>, String> {
    if worktree_path.exists() {
        if inspect_folder_contents(worktree_path) != FolderContents::Empty {
            return Ok(None);
        }
        if std::fs::remove_dir(worktree_path).is_err() {
            return Ok(None);
        }
    }
    let trash_root = data_dir.join("trash").join("worktrees");
    if !trash_root.is_dir() {
        return Ok(None);
    }
    let Some(common) = common_git_dir(git, worktree_path, Some(project_root)).await else {
        return Ok(None);
    };
    let Ok(common_real) = std::fs::canonicalize(&common) else {
        return Ok(None);
    };
    let registrations = common_real.join("worktrees");
    let Some(base_name) = worktree_path.file_name().and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    let Ok(entries) = std::fs::read_dir(&trash_root) else {
        return Ok(None);
    };
    let expected_dotgit = worktree_path.join(".git");
    let mut candidates: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(moved_at_ms) = trash_moved_at_ms(base_name, &name) else {
            continue;
        };
        let path = entry.path();
        if is_symlink(&path) || !path.is_dir() {
            continue;
        }
        // `.git` inside a linked worktree must be a regular file, never a symlink.
        let dotgit_path = path.join(".git");
        if !std::fs::symlink_metadata(&dotgit_path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Some(admin) = worktree_admin_from_dotgit(&path) else {
            continue;
        };
        let Ok(admin_real) = std::fs::canonicalize(&admin) else {
            continue;
        };
        if admin_real.parent() != Some(registrations.as_path()) {
            continue;
        }
        if admin_real.join("locked").exists() {
            continue;
        }
        let gitdir_file = admin_real.join("gitdir");
        // Reject retained trash entries from an earlier lifecycle whose move stamp predates the
        // current admin entry's `gitdir` file (2 s tolerance for filesystem timestamp granularity).
        let Ok(gitdir_meta) = std::fs::metadata(&gitdir_file) else {
            continue;
        };
        if let Ok(mtime) = gitdir_meta.modified()
            && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
        {
            let gitdir_ms = dur.as_millis() as i64;
            if moved_at_ms + 2_000 < gitdir_ms {
                continue;
            }
        }
        let Ok(backlink_raw) = std::fs::read_to_string(&gitdir_file) else {
            continue;
        };
        let backlink = normalize(&admin_real.join(backlink_raw.trim()));
        if !same_real_path(&backlink, &expected_dotgit) {
            continue;
        }
        let Ok(sym) = git_text(git, &path, &["symbolic-ref", "HEAD"], QUICK_TIMEOUT).await else {
            continue;
        };
        if sym != format!("refs/heads/{branch}") {
            continue;
        }
        candidates.push((path, admin_real));
    }
    // Refuse ambiguity: only recover from trash when a single candidate matches unambiguously.
    if candidates.len() != 1 {
        return Ok(None);
    }
    let (candidate, admin_real) = candidates.into_iter().next().expect("checked len == 1");

    // Serialize with `removal.rs::forget_entry` under the repository's admin lock, re-verifying
    // that the admin entry is still intact and the destination is still absent.
    let _admin = super::admin::lock(git, project_root).await.map_err(|e| {
        format!(
            "could not lock the repository's worktree list: {}",
            e.detail
        )
    })?;
    if worktree_path.exists() || admin_real.join("locked").exists() {
        return Ok(None);
    }
    let Ok(backlink_raw) = std::fs::read_to_string(admin_real.join("gitdir")) else {
        return Ok(None);
    };
    let backlink = normalize(&admin_real.join(backlink_raw.trim()));
    if !same_real_path(&backlink, &expected_dotgit) {
        return Ok(None);
    }
    let head_sha = git_text(git, &candidate, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
    if !is_valid_oid(&head_sha) {
        return Err("invalid HEAD in trash worktree".into());
    }

    // Write RestorePending before renaming so any failure after rename never leaves an unmarked
    // checkout that status would misreport as `present`.
    let pending_before = RestorePendingState {
        restored_from: PendingRestoredFrom::Branch,
        head_sha: head_sha.clone(),
        snapshot_sha: None,
        snapshot_ref: None,
        applied: Some(false),
    };
    write_pending(
        git,
        data_dir,
        worktree_path,
        Some(project_root),
        &pending_before,
    )
    .await?;

    if let Some(parent) = worktree_path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        let _ = clear_pending(git, data_dir, worktree_path, Some(project_root)).await;
        return Err(e.to_string());
    }
    if let Err(e) = std::fs::rename(&candidate, worktree_path) {
        let _ = clear_pending(git, data_dir, worktree_path, Some(project_root)).await;
        return Err(format!("could not restore worktree from trash: {e}"));
    }
    drop(_admin);

    verify_worktree_registration(git, project_root, worktree_path).await?;
    let verified_head = git_text(git, worktree_path, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
    if verified_head != head_sha {
        return Err("head".into());
    }
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&head_sha),
        None,
    )
    .await?;
    Ok(Some(head_sha))
}

// ---------------------------------------------------------------------------
// Archive incomplete checkout (v1 restoreThreadWorkspace.ts:104-139)
// ---------------------------------------------------------------------------

async fn archive_incomplete(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    state: &RestorePendingState,
    before_move: impl AsyncFnOnce() -> Result<(), String>,
) -> Result<Option<PathBuf>, String> {
    if !worktree_path.join(".git").exists() {
        return Ok(None);
    }
    verify_worktree_registration(git, project_root, worktree_path).await?;
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&state.head_sha),
        None,
    )
    .await?;
    let parent = worktree_path
        .parent()
        .ok_or_else(|| "worktree has no parent directory".to_string())?;
    let base = worktree_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".into());
    let folder = parent.join(format!(
        "{base}-set-aside-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    // GOAT 1 #3690: only now, with the checks passed and the move next.
    before_move().await?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let archived = folder.join("checkout");
    let wt_s = worktree_path.to_string_lossy().into_owned();
    let archived_s = archived.to_string_lossy().into_owned();
    if let Err(err) = git_text(
        git,
        project_root,
        &["worktree", "move", "--", &wt_s, &archived_s],
        RESTORE_GIT_TIMEOUT,
    )
    .await
    {
        let _ = std::fs::remove_dir(&folder);
        return Err(format!(
            "Git could not move the checkout at {}: {err}. Back up the checkout and each initialized submodule, including uncommitted files and local commits. Then remove the old worktree using GOAT and retry the restore.",
            worktree_path.display()
        ));
    }
    // Detach HEAD only (never checkout, which would overwrite preserved files).
    if !is_valid_oid(&state.head_sha) {
        return Err("detach the preserved checkout".into());
    }
    git_text(
        git,
        &archived,
        &[
            "update-ref",
            "--no-deref",
            "HEAD",
            &state.head_sha,
            &state.head_sha,
        ],
        QUICK_TIMEOUT,
    )
    .await
    .map_err(|_| "detach the preserved checkout".to_string())?;
    Ok(Some(archived))
}

// ---------------------------------------------------------------------------
// Setup script resolution & execution (project scripts + goat.json fallback)
// ---------------------------------------------------------------------------

/// When opted in (`GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=1`), verifies a restore setup script against
/// the host's SHA-256 approval store. Restore has no approval card, so unlike a new worktree
/// thread's preparation (`prepare.rs`, on by default) it does not enforce unless opted in.
pub(crate) fn verify_restore_setup_script(
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    script: &ProjectScriptSpec,
) -> Result<(), String> {
    use super::setup_script::{
        ApprovedScriptDigests, setup_script_digest_enforcement_env_opted_in,
        verify_setup_script_digest_for_project,
    };
    if !setup_script_digest_enforcement_env_opted_in() {
        return Ok(());
    }
    let approved = ApprovedScriptDigests::load_from_data_dir(data_dir)
        .map_err(|err| format!("Setup script refused by SHA-256 verification gate: {err}"))?;
    verify_setup_script_digest_for_project(project_root, worktree_path, script, &approved)
        .map(|_| ())
        .map_err(|err| format!("Setup script refused by SHA-256 verification gate: {err}"))
}

#[allow(clippy::too_many_arguments)]
async fn run_restore_setup(
    data_dir: &Path,
    shell: &Path,
    script: &ProjectScriptSpec,
    file_source: bool,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    started_tx: Option<tokio::sync::oneshot::Sender<std::io::Result<()>>>,
) -> std::io::Result<super::setup_script::SetupCompletion> {
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let scratch = home.as_deref().and_then(|h| {
        super::directory::resolve_worktree_scratch_dir(Some(h), worktree, worktree).ok()
    });
    let opts = SetupScriptEnvOptions {
        scratch_dir: scratch.as_deref(),
        home: home.as_deref(),
    };
    run_setup_script_guarded_with_started(
        shell,
        script,
        project_root,
        worktree,
        &opts,
        on_line,
        SetupScriptGuardOptions {
            cancel: None,
            file_policy_data_dir: file_source.then_some(data_dir),
            started_tx,
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn spawn_async_setup(
    host: crate::core::Host,
    since: crate::projects::scripts::ScriptEpochs,
    thread_id: ThreadId,
    data_dir: PathBuf,
    script: ProjectScriptSpec,
    stop_on_settle: bool,
    file_source: bool,
    project_root: PathBuf,
    worktree_path: PathBuf,
) -> WorkspaceSetupScript {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let shell = host
        .inner
        .opts
        .project_script_shell
        .clone()
        .unwrap_or_else(default_shell);
    tokio::spawn(async move {
        let Ok(_hold) = super::lease::try_share(&worktree_path) else {
            tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                "async restore setup script skipped: worktree became busy"
            );
            let _ = started_tx.send(Err(std::io::Error::other("worktree became busy")));
            return;
        };
        if let Err(reason) =
            verify_restore_setup_script(&data_dir, &project_root, &worktree_path, &script)
        {
            tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                reason = %reason,
                "async restore setup script refused"
            );
            let _ = started_tx.send(Err(std::io::Error::other(reason)));
            return;
        }
        if stop_on_settle {
            match host
                .inner
                .forge
                .project_scripts()
                .spawn_tracked_setup_script(
                    since,
                    thread_id,
                    worktree_path.to_string_lossy().into_owned(),
                    script.id.clone(),
                    &shell,
                    &script.command,
                    &project_root,
                    true,
                    file_source.then_some(&script),
                )
                .await
            {
                Ok(handle) => {
                    let _ = started_tx.send(Ok(()));
                    // Hold `_hold` (the shared worktree lease) until the tracked setup script
                    // exits or is terminated on settle, and log non-zero exits like the
                    // non-tracked path.
                    match handle.wait_exit().await {
                        Some(0) => {}
                        exit => tracing::warn!(
                            worktree = %worktree_path.display(),
                            script = %script.name,
                            exit = ?exit,
                            "async restore tracked setup script failed"
                        ),
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        worktree = %worktree_path.display(),
                        script = %script.name,
                        error = %e,
                        "async restore tracked setup script did not start"
                    );
                    let _ = started_tx.send(Err(e));
                }
            }
            return;
        }
        let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
        match run_restore_setup(
            &data_dir,
            &shell,
            &script,
            file_source,
            &project_root,
            &worktree_path,
            on_line,
            Some(started_tx),
        )
        .await
        {
            Ok(done) if done.exit_code == Some(0) => {}
            Ok(done) => tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                exit = ?done.exit_code,
                "async restore setup script failed"
            ),
            Err(e) => tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                error = %e,
                "async restore setup script did not start"
            ),
        }
    });
    match started_rx.await {
        Ok(Ok(())) => WorkspaceSetupScript::Started,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "async restore setup did not start");
            WorkspaceSetupScript::Failed
        }
        Err(_) => {
            tracing::warn!("async restore setup ended before reporting start");
            WorkspaceSetupScript::Failed
        }
    }
}

// ---------------------------------------------------------------------------
// Recreate missing worktree (v1 RecreateWorktree.ts)
// ---------------------------------------------------------------------------

struct SnapshotTarget {
    snapshot_sha: String,
    head_sha: String,
    snapshot_ref: Option<String>,
}

async fn has_commit(git: &Git, cwd: &Path, rev: &str) -> bool {
    git_text(
        git,
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
        QUICK_TIMEOUT,
    )
    .await
    .is_ok_and(|s| !s.is_empty())
}

async fn resolve_commit(git: &Git, cwd: &Path, rev: &str) -> Result<String, String> {
    git_text(
        git,
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
        QUICK_TIMEOUT,
    )
    .await
}

async fn list_local_branches(git: &Git, cwd: &Path) -> Result<Vec<String>, String> {
    let out = git_text(
        git,
        cwd,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        QUICK_TIMEOUT,
    )
    .await?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

async fn list_remotes(git: &Git, cwd: &Path) -> Vec<String> {
    git_text(git, cwd, &["remote"], QUICK_TIMEOUT)
        .await
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

async fn resolve_recreate_base(
    git: &Git,
    cwd: &Path,
    remote: Option<&str>,
) -> Option<(String, Option<String>)> {
    if let Ok(current) = git_text(
        git,
        cwd,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        QUICK_TIMEOUT,
    )
    .await
        && !current.is_empty()
    {
        let full = format!("refs/heads/{current}");
        if has_commit(git, cwd, &full).await {
            return Some((full.clone(), Some(full)));
        }
    }
    if let Some(remote) = remote {
        let remote_head = format!("refs/remotes/{remote}/HEAD");
        if let Ok(sha) = resolve_commit(git, cwd, &remote_head).await {
            return Some((sha, Some(remote_head)));
        }
    }
    if has_commit(git, cwd, "HEAD").await {
        return Some(("HEAD".into(), None));
    }
    None
}

async fn recreate_missing_worktree(
    git: &Git,
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    snapshot: Option<&SnapshotTarget>,
    had_existing_pending: bool,
) -> Result<(PendingRestoredFrom, String), RestoreError> {
    forget_stale_entry_for_path(git, project_root, worktree_path)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
    let local_branches = list_local_branches(git, project_root)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;

    let (restored_from, ref_name, new_branch, base_ref_name, head_sha) = if let Some(snap) =
        snapshot
    {
        if !is_valid_oid(&snap.snapshot_sha) || !is_valid_oid(&snap.head_sha) {
            return Err(RestoreError::failed(
                RestoreErrorKind::GitFailed,
                "Snapshot record contains an invalid git object id.",
            ));
        }
        let snap_head = resolve_commit(git, project_root, &format!("{}^1", snap.snapshot_sha))
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
        if snap_head != snap.head_sha {
            return Err(RestoreError::passing(
                RestoreErrorKind::SnapshotConflict,
                format!(
                    "Branch {branch} moved since the worktree was cleaned up; restoring the snapshot there could overwrite work."
                ),
            ));
        }
        git_text(
            git,
            project_root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{}^2^{{tree}}", snap.snapshot_sha),
            ],
            QUICK_TIMEOUT,
        )
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
        let (ref_name, new_branch) = if local_branches.iter().any(|b| b == branch) {
            let actual_head = resolve_commit(git, project_root, &format!("refs/heads/{branch}"))
                .await
                .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
            if actual_head != snap.head_sha {
                return Err(RestoreError::passing(
                    RestoreErrorKind::SnapshotConflict,
                    format!(
                        "Branch {branch} moved since the worktree was cleaned up; restoring the snapshot there could overwrite work."
                    ),
                ));
            }
            (branch.to_string(), None)
        } else {
            (snap.head_sha.clone(), Some(branch.to_string()))
        };
        (
            PendingRestoredFrom::Snapshot,
            ref_name,
            new_branch,
            None,
            snap.head_sha.clone(),
        )
    } else if local_branches.iter().any(|b| b == branch) {
        let head = resolve_commit(git, project_root, &format!("refs/heads/{branch}"))
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
        (
            PendingRestoredFrom::Branch,
            branch.to_string(),
            None,
            None,
            head,
        )
    } else {
        let remotes = list_remotes(git, project_root).await;
        let remote = primary_remote(&remotes);
        let remote_ref = remote
            .as_deref()
            .map(|r| format!("refs/remotes/{r}/{branch}"));
        if let Some(rref) = remote_ref
            && let Ok(head) = resolve_commit(git, project_root, &rref).await
        {
            (
                PendingRestoredFrom::RemoteBranch,
                rref,
                Some(branch.to_string()),
                None,
                head,
            )
        } else {
            let Some((base_ref, base_config)) =
                resolve_recreate_base(git, project_root, remote.as_deref()).await
            else {
                return Err(RestoreError::failed(
                    RestoreErrorKind::GitFailed,
                    format!(
                        "Could not recreate branch '{branch}' at {}: the project workspace has no commit to start it from.",
                        worktree_path.display()
                    ),
                ));
            };
            let head = resolve_commit(git, project_root, &base_ref)
                .await
                .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
            (
                PendingRestoredFrom::Base,
                base_ref,
                Some(branch.to_string()),
                base_config,
                head,
            )
        }
    };

    // Write pending marker before git creates the worktree (v1 `beforeCreate`).
    let pending_before = RestorePendingState {
        restored_from,
        head_sha: head_sha.clone(),
        snapshot_sha: snapshot.map(|s| s.snapshot_sha.clone()),
        snapshot_ref: snapshot.and_then(|s| s.snapshot_ref.clone()),
        applied: Some(false),
    };
    write_pending(
        git,
        data_dir,
        worktree_path,
        Some(project_root),
        &pending_before,
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    let input = CreateWorktreeInput {
        cwd: project_root.to_path_buf(),
        ref_name,
        new_branch,
        base_ref_name,
        path: Some(worktree_path.to_path_buf()),
        worktrees_directory: String::new(),
        default_dir: data_dir.join("worktrees"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        submodules: None,
        skip_setup_hook: true,
        gate_post_checkout_hook: super::setup_script::worktree_hook_digest_enforcement_env_opted_in(
        ),
        reuse_existing_branch: false,
        adopt_existing_checkout: false,
        carry_snapshot: None,
        carry_snapshot_oid: None,
    };
    let noop_log = |_: &str| {};
    let created = match create_worktree(git, &input, &noop_log).await {
        Ok(created) => created,
        Err(e) => {
            // If no checkout was created and we were not resuming an existing pending restore,
            // clear the marker we just wrote so a manual checkout later is not stuck marked pending.
            if !had_existing_pending && !worktree_path.join(".git").exists() {
                let _ = clear_pending(git, data_dir, worktree_path, Some(project_root)).await;
            }
            return Err(RestoreError::failed(RestoreErrorKind::GitFailed, e.detail));
        }
    };
    // Release git's creation lock now; our process-wide WorkspaceLease guards the checkout.
    release_worktree(git, project_root, &created).await;

    verify_worktree_registration(git, project_root, worktree_path)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&head_sha),
        None,
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    if let Some(snap) = snapshot {
        apply_snapshot_to_worktree(git, worktree_path, &snap.snapshot_sha)
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
    }
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&head_sha),
        snapshot.map(|s| s.snapshot_sha.as_str()),
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    Ok((restored_from, head_sha))
}

// ---------------------------------------------------------------------------
// Public host API: GetThreadWorkspaceStatus & RestoreThreadWorkspace
// ---------------------------------------------------------------------------

/// `Command::GetThreadWorkspaceStatus` (v1 `ThreadWorkspaceService.status`).
pub async fn get_thread_workspace_status(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> ThreadWorkspaceStatus {
    let none = || ThreadWorkspaceStatus {
        thread_id: thread_id.clone(),
        state: ThreadWorkspaceState::None,
        worktree_path: None,
        branch: None,
        snapshot: None,
        setup_incomplete: None,
        recreatable: None,
    };
    let Ok(loaded) = load_thread(host, thread_id) else {
        return none();
    };
    let Ok(wire_path) = cleanup_path(&loaded.worktree_path) else {
        return none();
    };
    let Ok(wire_branch) = cleanup_text(loaded.branch.clone()) else {
        return none();
    };
    let git = Git::default();
    let data_dir = host.inner.opts.data_dir.clone();

    if is_present(&git, &data_dir, &loaded.worktree_path, &loaded.project_root).await {
        return ThreadWorkspaceStatus {
            thread_id: thread_id.clone(),
            state: ThreadWorkspaceState::Present,
            worktree_path: Some(wire_path),
            branch: Some(wire_branch),
            snapshot: None,
            setup_incomplete: None,
            recreatable: None,
        };
    }

    if let Ok(Some(interrupted)) = read_pending_strict(
        &git,
        &data_dir,
        &loaded.worktree_path,
        Some(&loaded.project_root),
    )
    .await
        && loaded.worktree_path.join(".git").exists()
        && verify_interrupted_restore(
            &git,
            &loaded.project_root,
            &loaded.worktree_path,
            &loaded.branch,
            &interrupted,
        )
        .await
        .is_ok()
    {
        return ThreadWorkspaceStatus {
            thread_id: thread_id.clone(),
            state: ThreadWorkspaceState::Present,
            worktree_path: Some(wire_path),
            branch: Some(wire_branch),
            snapshot: None,
            setup_incomplete: Some(true),
            recreatable: None,
        };
    }

    let snapshot = host
        .inner
        .forge
        .worktree_snapshots()
        .latest_for_thread(&git, thread_id.as_str())
        .await
        .and_then(|row| wire_snapshot(&row));
    let roots = managed_roots(host);
    let recreatable = is_recreatable_worktree_path(&loaded.raw_worktree_path, &roots);
    ThreadWorkspaceStatus {
        thread_id: thread_id.clone(),
        state: if snapshot.is_some() {
            ThreadWorkspaceState::Cleaned
        } else {
            ThreadWorkspaceState::Missing
        },
        worktree_path: Some(wire_path),
        branch: Some(wire_branch),
        snapshot,
        setup_incomplete: None,
        recreatable: Some(recreatable),
    }
}

/// A missing worktree cannot be canonicalized; validate the project root that restore will use.
pub(crate) async fn validate_peer_restore_workspace(
    host: &crate::core::Host,
    card: &goat2_contracts::ThreadCard,
) -> Result<PathBuf, goat2_contracts::CommandError> {
    let loaded = load_thread(host, &card.id).map_err(|error| {
        use goat2_contracts::AgentSurfaceErrorCode as Code;
        let code = match error.kind {
            RestoreErrorKind::ThreadNotFound | RestoreErrorKind::ProjectUnavailable => {
                Code::NotFound
            }
            RestoreErrorKind::NotAWorktreeThread | RestoreErrorKind::RestartRequired => {
                Code::FailedPrecondition
            }
            RestoreErrorKind::Busy | RestoreErrorKind::SnapshotConflict => Code::Conflict,
            RestoreErrorKind::GitFailed
            | RestoreErrorKind::SetupFailed
            | RestoreErrorKind::VerifyFailed => Code::Internal,
            RestoreErrorKind::Unavailable => Code::Unavailable,
        };
        goat2_contracts::CommandError {
            code,
            reason: error.wire_reason().to_owned(),
            message: error.message,
            retryable: false,
            details: None,
        }
    })?;
    if loaded.card.workspace != card.workspace
        || loaded.card.project_id != card.project_id
        || loaded.card.resolved_cwd() != card.resolved_cwd()
    {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Thread workspace changed during peer authorization",
        ));
    }
    let root = PathBuf::from(&card.workspace.as_ref().expect("loaded workspace").root);
    let project = loaded.project_root;
    let approved_project = project.clone();
    let canonical = goat2_host_worktree::fs_gate::probe(root.clone(), move || {
        let root = std::fs::canonicalize(root)?;
        let project = std::fs::canonicalize(project)?;
        Ok::<_, std::io::Error>((root, project))
    })
    .await
    .map_err(goat2_host_ports::ws::remote_panel::validate::fs_gate_error)?
    .map_err(|_| {
        crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Cannot verify the thread's project workspace",
        )
    })?;
    if canonical.0 != canonical.1 {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Project root is outside the thread workspace",
        ));
    }
    let cwd = canonical
        .0
        .to_str()
        .ok_or_else(|| {
            crate::api::command_error(crate::api::Reason::NotAllowed, "Invalid workspace path")
        })?
        .to_owned();
    let ws = goat2_host_ports::ws::remote_panel::validate::ValidatedWorkspace {
        canonical_root: canonical.0,
        canonical_cwd: cwd,
    };
    crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await?;
    Ok(approved_project)
}

/// `Command::RestoreThreadWorkspace` (v1 `ThreadWorkspaceService.restore`).
pub async fn restore_thread_workspace(
    host: &crate::core::Host,
    thread_id: &ThreadId,
    mode: WorkspaceRestoreMode,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    if host.is_shutting_down() {
        return Err(RestoreError::passing(
            RestoreErrorKind::Unavailable,
            "host is shutting down",
        ));
    }
    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    match mode {
        WorkspaceRestoreMode::Restore => restore_in_place(host, thread_id, false).await,
        WorkspaceRestoreMode::Fresh => start_fresh(host, thread_id).await,
    }
}

/// The thread's own start found its worktree folder missing: restore it in place before the
/// engine starts there (GOAT 1 `prepareTurnWorkspace.ts:27-86` -> `restoreThreadWorkspace.ts:176-215`
/// @ 916b5ccc1b2, called from `ProviderTurnStartService.ts:532-583` before every local turn start).
/// The same restore a person's Restore runs (snapshot, else the thread's branch, else its pushed
/// copy, else the project base), at the recorded path, only inside the managed worktrees folder.
/// The thread's actor calls it with the start waiting, so the person-only busy checks (queued
/// inputs, an open resend) do not apply and the actor stops its own session; it also refuses a
/// symlinked path and a folder that holds other files.
pub(crate) async fn restore_missing_for_start(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    if host.is_shutting_down() {
        return Err(RestoreError::passing(
            RestoreErrorKind::Unavailable,
            "host is shutting down",
        ));
    }
    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    restore_in_place(host, thread_id, true).await
}

/// What a restore brought back and what it could not, in GOAT 1's words for the thread notice
/// (`describeThreadWorkspaceRestore`, packages/contracts/src/worktreeRetention.ts:109-152 @
/// 916b5ccc1b2): the summary, the setup sentence, then what is not back.
pub(crate) fn restore_notice(result: &ThreadWorkspaceRestoreResult) -> String {
    let branch = result.branch.0.as_str();
    let setup = if result.setup_script == WorkspaceSetupScript::Started {
        " The setup script is running."
    } else {
        ""
    };
    let (summary, lost): (String, Option<&str>) = match &result.restored_from {
        WorkspaceRestoredFrom::Present => ("The worktree was already in place.".to_owned(), None),
        WorkspaceRestoredFrom::Snapshot => (
            format!(
                "Restored the worktree on {branch} from the snapshot saved when it was cleaned up."
            ),
            Some(
                "Ignored files such as .env and node_modules were not saved, so they are not back.",
            ),
        ),
        WorkspaceRestoredFrom::RemoteBranch => (
            format!("Recreated the worktree from {branch} as it was last pushed."),
            Some(
                "Commits that were never pushed and changes that were never committed are not in it.",
            ),
        ),
        WorkspaceRestoredFrom::Base => (
            format!(
                "Branch {branch} no longer existed, so GOAT started it again from the project's base."
            ),
            Some("Its earlier commits and changes are not in this worktree."),
        ),
        // Branch (and a fresh start, which this path never makes).
        _ => (
            format!("Recreated the worktree from branch {branch}."),
            Some("Changes that were never committed are not in it."),
        ),
    };
    match lost {
        Some(lost) => format!("{summary}{setup} {lost}"),
        None => format!("{summary}{setup}"),
    }
}

async fn restore_in_place(
    host: &crate::core::Host,
    thread_id: &ThreadId,
    for_start: bool,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    // Before the thread is checked: a stop, delete or settle from here on refuses a tracked setup.
    let since = host.inner.forge.project_scripts().script_epochs(thread_id);
    let loaded = load_thread(host, thread_id)?;
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&loaded.card)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    crate::mcp::remote_dispatch::check_peer_restore_project(&loaded.project_root)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    if !loaded.project_root.is_dir() {
        return Err(RestoreError::passing(
            RestoreErrorKind::ProjectUnavailable,
            "The thread's project folder is no longer available.",
        ));
    }
    if !for_start && card_is_busy(host, &loaded.card) {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or has pending work. Try again when it is idle.",
        ));
    }
    if for_start {
        if is_symlink(Path::new(&loaded.raw_worktree_path)) {
            return Err(RestoreError::passing(
                RestoreErrorKind::NotAWorktreeThread,
                format!(
                    "{} is a symbolic link; GOAT does not recreate a worktree through one.",
                    loaded.raw_worktree_path
                ),
            ));
        }
        if inspect_folder_contents(&loaded.worktree_path) == FolderContents::Files {
            return Err(RestoreError::passing(
                RestoreErrorKind::NotAWorktreeThread,
                format!(
                    "A folder with other files is at {}; GOAT does not recreate a worktree over it.",
                    loaded.worktree_path.display()
                ),
            ));
        }
    }
    let roots = managed_roots(host);
    if !is_recreatable_worktree_path(&loaded.raw_worktree_path, &roots) {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            format!(
                "GOAT only restores worktrees in its worktrees folder, and {} is not in it.",
                loaded.raw_worktree_path
            ),
        ));
    }
    let Some(lease) = super::lease::try_lease(&loaded.worktree_path) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "Another task is using this worktree. Try again in a moment.",
        ));
    };

    // Re-check card state under the exclusive lease so no run slipped in before the lease.
    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    let Some(current) = host.inner.store.card(thread_id) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ThreadNotFound,
            "thread not found",
        ));
    };
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&current)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    if (!for_start && card_is_busy(host, &current))
        || current
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_deref())
            != Some(loaded.raw_worktree_path.as_str())
        || current.workspace.as_ref().and_then(|w| w.branch.as_deref())
            != Some(loaded.branch.as_str())
    {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or its worktree changed. Try again when it is idle.",
        ));
    }

    let git = Git::default();
    let data_dir = host.inner.opts.data_dir.clone();

    if is_present(&git, &data_dir, &loaded.worktree_path, &loaded.project_root).await {
        let head_sha = head_of(&git, &loaded.worktree_path).await;
        drop(lease);
        return Ok(ThreadWorkspaceRestoreResult {
            thread_id: thread_id.clone(),
            worktree_path: cleanup_path(&loaded.worktree_path)?,
            branch: cleanup_text(loaded.branch)?,
            head_sha: cleanup_text(head_sha)?,
            restored_from: WorkspaceRestoredFrom::Present,
            setup_script: WorkspaceSetupScript::None,
            started_from: None,
        });
    }

    // Stop any warm idle engine session before mutating/recreating the worktree folder so the
    // next turn spawns fresh in the restored directory rather than a deleted inode.
    // The thread's own start stops its session itself (the actor waits for this restore).
    if !for_start {
        stop_idle_session(host, thread_id).await?;
    }

    // Set aside leftover directories (node_modules / .next) if present without .git.
    let mut aside_path: Option<PathBuf> = None;
    let mut archived_path: Option<PathBuf> = None;
    if inspect_folder_contents(&loaded.worktree_path) == FolderContents::Leftovers {
        close_terminals_before_set_aside(host, thread_id, &loaded.worktree_path)
            .await
            .map_err(|detail| RestoreError::passing(RestoreErrorKind::Busy, detail))?;
        aside_path = Some(
            move_leftovers_aside(&loaded.worktree_path)
                .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?,
        );
    }

    let outcome = restore_folder(
        host,
        &git,
        &data_dir,
        thread_id,
        &loaded,
        &mut archived_path,
    )
    .await;

    let (restored_from, head_sha, async_setup, mut setup_status) = match outcome {
        Ok(ok) => ok,
        Err(mut err) => {
            if let Some(aside) = aside_path.as_deref()
                && put_back_set_aside(&loaded.worktree_path, aside)
            {
                aside_path = None;
            }
            let notes: Vec<String> = [aside_path.as_deref(), archived_path.as_deref()]
                .into_iter()
                .flatten()
                .map(set_aside_sentence)
                .collect();
            if !notes.is_empty() {
                err.message = format!("{} {}", err.message, notes.join(" "));
            }
            return Err(err);
        }
    };

    drop(lease);
    // GOAT made this checkout again: record it as GOAT's (H2 ownership, worktree/managed_record.rs),
    // replacing a record of the removed folder whose identity no longer matches.
    if let Err(error) = super::managed_record::insert(
        &data_dir,
        &loaded.worktree_path,
        &loaded.project_root,
        thread_id.as_str(),
    ) {
        tracing::warn!(thread = %thread_id, %error, "could not record the restored worktree's ownership");
    }
    if let Some((script, file_source)) = async_setup {
        let stop_on_settle = loaded
            .project_scripts
            .iter()
            .find(|s| s.id.as_str() == script.id)
            .and_then(|s| s.stop_on_settle)
            .unwrap_or(false);
        setup_status = spawn_async_setup(
            host.clone(),
            since,
            thread_id.clone(),
            host.inner.opts.data_dir.clone(),
            script,
            stop_on_settle,
            file_source,
            loaded.project_root.clone(),
            loaded.worktree_path.clone(),
        )
        .await;
    }

    Ok(ThreadWorkspaceRestoreResult {
        thread_id: thread_id.clone(),
        worktree_path: cleanup_path(&loaded.worktree_path)?,
        branch: cleanup_text(loaded.branch)?,
        head_sha: cleanup_text(head_sha)?,
        restored_from,
        setup_script: setup_status,
        started_from: None,
    })
}

async fn restore_folder(
    host: &crate::core::Host,
    git: &Git,
    data_dir: &Path,
    thread_id: &ThreadId,
    loaded: &LoadedThread,
    archived_path: &mut Option<PathBuf>,
) -> Result<
    (
        WorkspaceRestoredFrom,
        String,
        Option<(ProjectScriptSpec, bool)>,
        WorkspaceSetupScript,
    ),
    RestoreError,
> {
    let saved = if pending_marked(
        git,
        data_dir,
        &loaded.worktree_path,
        Some(&loaded.project_root),
    )
    .await
    {
        match read_pending_strict(
            git,
            data_dir,
            &loaded.worktree_path,
            Some(&loaded.project_root),
        )
        .await
        {
            Ok(Some(state)) => Some(state),
            _ => {
                return Err(RestoreError::failed(
                    RestoreErrorKind::VerifyFailed,
                    "GOAT couldn't read where the earlier restore stopped.",
                ));
            }
        }
    } else {
        None
    };

    let lenient = saved.as_ref().is_some_and(|s| {
        loaded.worktree_path.join(".git").exists()
            && (s.applied == Some(true) || (s.applied.is_none() && s.snapshot_sha.is_none()))
    });

    if lenient {
        let state = saved.as_ref().expect("lenient implies saved");
        verify_interrupted_restore(
            git,
            &loaded.project_root,
            &loaded.worktree_path,
            &loaded.branch,
            state,
        )
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
    }

    let mut recovered_from_trash = false;
    let state: RestorePendingState = if lenient {
        saved.expect("lenient implies saved")
    } else {
        if let Some(prev) = saved.as_ref() {
            match archive_incomplete(
                git,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
                prev,
                async || {
                    close_terminals_before_set_aside(host, thread_id, &loaded.worktree_path).await
                },
            )
            .await
            {
                Ok(archived) => *archived_path = archived,
                Err(detail) => {
                    return Err(RestoreError::failed(
                        RestoreErrorKind::GitFailed,
                        format!(
                            "Could not set aside the unfinished checkout at {}: {detail}",
                            loaded.worktree_path.display()
                        ),
                    ));
                }
            }
        }

        let snapshot_row = if saved.is_none() {
            host.inner
                .forge
                .worktree_snapshots()
                .latest_for_thread(git, thread_id.as_str())
                .await
        } else {
            None
        };

        // Check for an interrupted rename-to-trash folder whose git admin entry still links here.
        let trash_head = if saved.is_none() {
            try_recover_from_trash(
                git,
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
            )
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?
        } else {
            None
        };

        if let Some(head_sha) = trash_head {
            recovered_from_trash = true;
            let (restored_from, snapshot_sha, snapshot_ref) = match snapshot_row {
                Some(row) if row.head_sha == head_sha => (
                    PendingRestoredFrom::Snapshot,
                    Some(row.snapshot_sha),
                    Some(row.snapshot_ref),
                ),
                _ => (PendingRestoredFrom::Branch, None, None),
            };
            let applied = RestorePendingState {
                restored_from,
                head_sha,
                snapshot_sha,
                snapshot_ref,
                applied: Some(true),
            };
            write_pending(
                git,
                data_dir,
                &loaded.worktree_path,
                Some(&loaded.project_root),
                &applied,
            )
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
            applied
        } else {
            let had_existing_pending = saved.is_some();
            let target = match saved.as_ref() {
                Some(prev) => prev.snapshot_sha.as_ref().map(|sha| SnapshotTarget {
                    snapshot_sha: sha.clone(),
                    head_sha: prev.head_sha.clone(),
                    snapshot_ref: prev.snapshot_ref.clone(),
                }),
                None => snapshot_row.map(|row| SnapshotTarget {
                    snapshot_sha: row.snapshot_sha,
                    head_sha: row.head_sha,
                    snapshot_ref: Some(row.snapshot_ref),
                }),
            };
            let (restored_from, head_sha) = recreate_missing_worktree(
                git,
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
                target.as_ref(),
                had_existing_pending,
            )
            .await?;
            let applied = RestorePendingState {
                restored_from,
                head_sha,
                snapshot_sha: target.as_ref().map(|t| t.snapshot_sha.clone()),
                snapshot_ref: target.and_then(|t| t.snapshot_ref),
                applied: Some(true),
            };
            write_pending(
                git,
                data_dir,
                &loaded.worktree_path,
                Some(&loaded.project_root),
                &applied,
            )
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
            applied
        }
    };

    if !lenient {
        verify_worktree_registration(git, &loaded.project_root, &loaded.worktree_path)
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
    }

    let setup_script = match resolve_project_setup_with_source(
        data_dir,
        &loaded.project_root,
        &loaded.worktree_path,
    ) {
        Ok(script) => script,
        Err(e) => {
            if !lenient {
                handle_post_apply_failure(
                    git,
                    data_dir,
                    &loaded.project_root,
                    &loaded.worktree_path,
                    &loaded.branch,
                    &state,
                    archived_path,
                )
                .await;
            }
            return Err(RestoreError::failed(
                RestoreErrorKind::SetupFailed,
                format!("Could not resolve setup script: {e}"),
            ));
        }
    };
    let mut async_setup: Option<(ProjectScriptSpec, bool)> = None;
    let setup_status = match &setup_script {
        None => WorkspaceSetupScript::None,
        Some((script, file_source)) if script.is_async() => {
            if let Err(msg) = verify_restore_setup_script(
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                script,
            ) {
                if !lenient {
                    handle_post_apply_failure(
                        git,
                        data_dir,
                        &loaded.project_root,
                        &loaded.worktree_path,
                        &loaded.branch,
                        &state,
                        archived_path,
                    )
                    .await;
                }
                return Err(RestoreError::failed(RestoreErrorKind::SetupFailed, msg));
            }
            async_setup = Some((script.clone(), *file_source));
            WorkspaceSetupScript::Started
        }
        Some((script, file_source)) => {
            let setup_err = match verify_restore_setup_script(
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                script,
            ) {
                Err(msg) => Some(msg),
                Ok(()) => {
                    let shell = default_shell();
                    let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
                    let run_result = run_restore_setup(
                        data_dir,
                        &shell,
                        script,
                        *file_source,
                        &loaded.project_root,
                        &loaded.worktree_path,
                        on_line,
                        None,
                    )
                    .await;
                    match run_result {
                        Ok(done) if done.exit_code == Some(0) => None,
                        Ok(done) => {
                            let code = done
                                .exit_code
                                .map_or_else(|| "no exit code".to_string(), |c| c.to_string());
                            Some(format!(
                                "Setup script \"{}\" exited with {code}.",
                                script.name
                            ))
                        }
                        Err(e) => Some(format!(
                            "Setup script \"{}\" did not start: {e}",
                            script.name
                        )),
                    }
                }
            };
            if let Some(msg) = setup_err {
                if !lenient {
                    handle_post_apply_failure(
                        git,
                        data_dir,
                        &loaded.project_root,
                        &loaded.worktree_path,
                        &loaded.branch,
                        &state,
                        archived_path,
                    )
                    .await;
                }
                return Err(RestoreError::failed(RestoreErrorKind::SetupFailed, msg));
            }
            WorkspaceSetupScript::Started
        }
    };

    // Final verification before clearing the pending marker.
    let verify_res = if lenient {
        verify_interrupted_restore(
            git,
            &loaded.project_root,
            &loaded.worktree_path,
            &loaded.branch,
            &state,
        )
        .await
    } else {
        // When recovered directly from trash (preserving live post-snapshot edits), verify HEAD,
        // branch and path without requiring the working tree to still equal the older snapshot.
        let verify_snap = if recovered_from_trash {
            None
        } else {
            state.snapshot_sha.as_deref()
        };
        verify_restored_worktree(
            git,
            &loaded.worktree_path,
            &loaded.worktree_path,
            &loaded.branch,
            Some(&state.head_sha),
            verify_snap,
        )
        .await
    };
    if let Err(detail) = verify_res {
        if !lenient {
            handle_post_apply_failure(
                git,
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
                &state,
                archived_path,
            )
            .await;
        }
        return Err(RestoreError::failed(RestoreErrorKind::VerifyFailed, detail));
    }

    clear_pending(
        git,
        data_dir,
        &loaded.worktree_path,
        Some(&loaded.project_root),
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    if let Some(snapshot_ref) = &state.snapshot_ref
        && let Err(e) = host
            .inner
            .forge
            .worktree_snapshots()
            .mark_restored(snapshot_ref)
    {
        tracing::warn!(snapshot_ref, error = %e, "worktree restored, but snapshot ledger update failed");
    }

    Ok((
        state.restored_from.into(),
        state.head_sha,
        async_setup,
        setup_status,
    ))
}

async fn handle_post_apply_failure(
    git: &Git,
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    state: &RestorePendingState,
    archived_path: &mut Option<PathBuf>,
) {
    // This restore made the checkout moments ago under its exclusive lease, which no terminal open
    // passes (TerminalService open guard): nothing to close before it moves.
    match archive_incomplete(
        git,
        project_root,
        worktree_path,
        branch,
        state,
        async || Ok(()),
    )
    .await
    {
        Ok(archived) => {
            if archived.is_some() {
                *archived_path = archived;
            }
            let mut reset = state.clone();
            reset.applied = Some(false);
            if let Err(e) =
                write_pending(git, data_dir, worktree_path, Some(project_root), &reset).await
            {
                tracing::warn!(path = %worktree_path.display(), error = %e, "could not reset restore marker");
            }
        }
        Err(e) => {
            tracing::warn!(path = %worktree_path.display(), error = %e, "kept the failed restore checkout");
        }
    }
}

// ---------------------------------------------------------------------------
// Start fresh in a new managed worktree (v1 ThreadWorkspaceService.startFresh)
// ---------------------------------------------------------------------------

fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[(value % 36) as usize] as char);
        value /= 36;
    }
    out.into_iter().rev().collect()
}

async fn start_fresh(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    // Before the thread is checked: a stop, delete or settle from here on refuses a tracked setup.
    let since = host.inner.forge.project_scripts().script_epochs(thread_id);
    let loaded = load_thread(host, thread_id)?;
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&loaded.card)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    crate::mcp::remote_dispatch::check_peer_restore_project(&loaded.project_root)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    if !loaded.project_root.is_dir() {
        return Err(RestoreError::passing(
            RestoreErrorKind::ProjectUnavailable,
            "The thread's project folder is no longer available.",
        ));
    }
    if card_is_busy(host, &loaded.card) {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or has pending work. Try again when it is idle.",
        ));
    }

    let Some(_prev_lease) = super::lease::try_lease(&loaded.worktree_path) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "Another task is using this worktree. Try again in a moment.",
        ));
    };

    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    let Some(shell) = host.inner.store.card(thread_id) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ThreadNotFound,
            "thread not found",
        ));
    };
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&shell)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    let expected_raw_path = loaded.raw_worktree_path.clone();
    let expected_branch = loaded.branch.clone();
    if card_is_busy(host, &shell)
        || shell
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_deref())
            != Some(expected_raw_path.as_str())
        || shell.workspace.as_ref().and_then(|w| w.branch.as_deref())
            != Some(expected_branch.as_str())
    {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or its worktree changed. Try again when it is idle.",
        ));
    }

    // Stop any warm idle engine session before creating/rebinding to a new worktree so the next
    // turn spawns in the new worktree instead of reusing an engine in the old directory.
    stop_idle_session(host, thread_id).await?;

    let git = Git::default();
    let data_dir = host.inner.opts.data_dir.clone();

    // Carry the thread's commits along: its branch, else its pushed copy, else the project base.
    let local_rev = format!("refs/heads/{expected_branch}");
    let (started_from, start_sha) =
        if let Ok(sha) = resolve_commit(&git, &loaded.project_root, &local_rev).await {
            (WorkspaceStartedFrom::Branch, sha)
        } else {
            let remotes = list_remotes(&git, &loaded.project_root).await;
            let remote = primary_remote(&remotes).unwrap_or_else(|| "origin".into());
            let remote_rev = format!("refs/remotes/{remote}/{expected_branch}");
            if let Ok(sha) = resolve_commit(&git, &loaded.project_root, &remote_rev).await {
                (WorkspaceStartedFrom::RemoteBranch, sha)
            } else {
                let sha = resolve_commit(&git, &loaded.project_root, "HEAD")
                    .await
                    .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
                (WorkspaceStartedFrom::Base, sha)
            }
        };
    // GOAT 1 #3666: when Storage Cleanup removed the old folder, its snapshot (tracked and untracked
    // changes and the index) comes along into the new worktree, verified as Restore verifies one, and
    // the new branch starts on the commit it was taken on. Only a snapshot of this thread's current
    // worktree and branch that still applies is used (R1: never one of an earlier worktree of the
    // thread). When the branch moved since, the fresh start goes on without it, as it always did: it
    // is the way out when Restore refuses that snapshot (crates/goat2-host/tests/worktree_restore.rs),
    // and the snapshot ref stays for manual recovery.
    // A folder that is still a registered worktree keeps its own work; a leftover `.git` of a folder
    // git no longer lists is not one (R1 P2), so the snapshot still comes along then.
    let present = is_present(&git, &data_dir, &loaded.worktree_path, &loaded.project_root).await
        && verify_worktree_registration(&git, &loaded.project_root, &loaded.worktree_path)
            .await
            .is_ok();
    let snapshot = if present {
        None
    } else {
        host.inner
            .forge
            .worktree_snapshots()
            .latest_for_thread(&git, thread_id.as_str())
            .await
    };
    let snapshot = match snapshot {
        Some(row)
            if is_valid_oid(&row.snapshot_sha)
                // Restore already brought this one back; the person may have dropped those
                // changes since (review P2 at b58f0231f8). It stays for manual recovery.
                && row.restored_at.is_none()
                && is_valid_oid(&row.head_sha)
                && canonical_or_normalized(&row.worktree_path)
                    == canonical_or_normalized(&loaded.worktree_path)
                && row.branch.as_deref() == Some(expected_branch.as_str())
                // The branch, or its pushed copy when the local branch is gone, must still be on the
                // snapshot's commit (R1 P2: a pushed copy that moved on is not dropped for it).
                && (started_from == WorkspaceStartedFrom::Base || start_sha == row.head_sha)
                && resolve_commit(
                    &git,
                    &loaded.project_root,
                    &format!("{}^1", row.snapshot_sha),
                )
                .await
                .is_ok_and(|head| head == row.head_sha)
                && git_text(
                    &git,
                    &loaded.project_root,
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{}^2^{{tree}}", row.snapshot_sha),
                    ],
                    QUICK_TIMEOUT,
                )
                .await
                .is_ok() =>
        {
            Some(row)
        }
        Some(row) => {
            tracing::info!(thread = %thread_id.as_str(), snapshot = %row.snapshot_ref, "start fresh without the cleanup snapshot: it does not apply to the thread's branch now");
            None
        }
        None => None,
    };
    let start_sha = match &snapshot {
        Some(row) => row.head_sha.clone(),
        None => start_sha,
    };

    let stamp = base36(now_ms().max(0) as u64);
    let candidate_branch = format!("{expected_branch}-fresh-{stamp}");
    let new_branch = if has_commit(
        &git,
        &loaded.project_root,
        &format!("refs/heads/{candidate_branch}"),
    )
    .await
    {
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..4];
        format!("{candidate_branch}-{suffix}")
    } else {
        candidate_branch
    };

    let input = CreateWorktreeInput {
        cwd: loaded.project_root.clone(),
        ref_name: start_sha.clone(),
        new_branch: Some(new_branch.clone()),
        base_ref_name: None,
        path: None,
        worktrees_directory: String::new(),
        default_dir: data_dir.join("worktrees"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        submodules: None,
        skip_setup_hook: true,
        gate_post_checkout_hook: super::setup_script::worktree_hook_digest_enforcement_env_opted_in(
        ),
        reuse_existing_branch: false,
        adopt_existing_checkout: false,
        carry_snapshot: None,
        carry_snapshot_oid: None,
    };
    let noop_log = |_: &str| {};
    let created = create_worktree(&git, &input, &noop_log)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e.detail))?;
    release_worktree(&git, &loaded.project_root, &created).await;

    let new_path = created.path;
    let new_branch = created.branch.unwrap_or(new_branch);
    let kept_note = |kind: RestoreErrorKind, detail: String| {
        RestoreError::failed(
            kind,
            format!(
                "{detail} The new worktree was kept at {}.",
                new_path.display()
            ),
        )
    };

    let Some(new_lease) = super::lease::try_lease(&new_path) else {
        return Err(kept_note(
            RestoreErrorKind::Busy,
            "The new worktree is in use. Try again.".into(),
        ));
    };

    verify_worktree_registration(&git, &loaded.project_root, &new_path)
        .await
        .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;
    verify_restored_worktree(
        &git,
        &new_path,
        &new_path,
        &new_branch,
        Some(&start_sha),
        None,
    )
    .await
    .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;

    if let Some(row) = &snapshot {
        apply_snapshot_to_worktree(&git, &new_path, &row.snapshot_sha)
            .await
            .map_err(|e| kept_note(RestoreErrorKind::GitFailed, e))?;
        verify_restored_worktree(
            &git,
            &new_path,
            &new_path,
            &new_branch,
            Some(&start_sha),
            Some(&row.snapshot_sha),
        )
        .await
        .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;
    }

    let setup_script =
        resolve_project_setup_with_source(&data_dir, &loaded.project_root, &new_path).map_err(
            |e| {
                kept_note(
                    RestoreErrorKind::SetupFailed,
                    format!("Could not resolve setup script: {e}"),
                )
            },
        )?;
    let mut async_setup: Option<(ProjectScriptSpec, bool)> = None;
    let mut setup_status = match &setup_script {
        None => WorkspaceSetupScript::None,
        Some((script, file_source)) if script.is_async() => {
            if let Err(msg) =
                verify_restore_setup_script(&data_dir, &loaded.project_root, &new_path, script)
            {
                return Err(kept_note(RestoreErrorKind::SetupFailed, msg));
            }
            async_setup = Some((script.clone(), *file_source));
            WorkspaceSetupScript::Started
        }
        Some((script, file_source)) => {
            if let Err(msg) =
                verify_restore_setup_script(&data_dir, &loaded.project_root, &new_path, script)
            {
                return Err(kept_note(RestoreErrorKind::SetupFailed, msg));
            }
            let shell = default_shell();
            let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
            match run_restore_setup(
                &data_dir,
                &shell,
                script,
                *file_source,
                &loaded.project_root,
                &new_path,
                on_line,
                None,
            )
            .await
            {
                Ok(done) if done.exit_code == Some(0) => WorkspaceSetupScript::Started,
                Ok(done) => {
                    let code = done
                        .exit_code
                        .map_or_else(|| "no exit code".to_string(), |c| c.to_string());
                    return Err(kept_note(
                        RestoreErrorKind::SetupFailed,
                        format!("Setup script \"{}\" exited with {code}.", script.name),
                    ));
                }
                Err(e) => {
                    return Err(kept_note(
                        RestoreErrorKind::SetupFailed,
                        format!("Setup script \"{}\" did not start: {e}", script.name),
                    ));
                }
            }
        }
    };

    // As Restore does after its setup script: the snapshot's content must still be there (R1 P1: a
    // setup script that rewrote a restored file fails here instead of passing as restored).
    verify_restored_worktree(
        &git,
        &new_path,
        &new_path,
        &new_branch,
        Some(&start_sha),
        snapshot.as_ref().map(|row| row.snapshot_sha.as_str()),
    )
    .await
    .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;

    // Atomically rebind the thread card under the thread fence lock, verifying the thread is
    // still idle, unfenced, and bound to the same previous worktree and branch (v1 CAS check).
    let new_path_str = new_path.to_string_lossy().into_owned();
    let new_branch_clone = new_branch.clone();
    let _fence = host.fence_lock(thread_id).lock_owned().await;
    if is_fenced(host, thread_id) {
        return Err(kept_note(
            RestoreErrorKind::RestartRequired,
            "The thread log failed to write; restart the host before restoring its workspace."
                .into(),
        ));
    }
    let mut rebind_refusal: Option<(RestoreErrorKind, String)> = None;
    let appended = host.append_decided(thread_id, |current| {
        if card_is_busy(host, current) {
            rebind_refusal = Some((
                RestoreErrorKind::Busy,
                "The thread started running. Try again when it is idle.".into(),
            ));
            return Vec::new();
        }
        let Some(prev_ws) = current.workspace.as_ref() else {
            rebind_refusal = Some((
                RestoreErrorKind::Busy,
                "The thread's worktree changed. Try again when it is idle.".into(),
            ));
            return Vec::new();
        };
        if prev_ws.worktree_path.as_deref() != Some(expected_raw_path.as_str())
            || prev_ws.branch.as_deref() != Some(expected_branch.as_str())
        {
            rebind_refusal = Some((
                RestoreErrorKind::Busy,
                "The thread's worktree changed. Try again when it is idle.".into(),
            ));
            return Vec::new();
        }
        let updated = ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: prev_ws.root.clone(),
            worktree_path: Some(new_path_str.clone()),
            branch: Some(new_branch_clone.clone()),
            base_ref: prev_ws.base_ref.clone(),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            note: None,
            repository: prev_ws.repository.clone(),
            same_repository: Some(true),
        };
        vec![workspace_changed(updated)]
    });
    drop(_fence);

    if let Some((kind, detail)) = rebind_refusal {
        return Err(kept_note(kind, detail));
    }
    match appended {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Err(kept_note(
                RestoreErrorKind::GitFailed,
                "Couldn't switch the thread to the new worktree.".into(),
            ));
        }
        Err(e) => {
            return Err(kept_note(
                RestoreErrorKind::GitFailed,
                format!("Couldn't switch the thread to the new worktree: {e}"),
            ));
        }
    }

    let head_sha = head_of(&git, &new_path).await;
    // As Restore does once the thread uses the restored checkout.
    if let Some(row) = &snapshot
        && let Err(e) = host
            .inner
            .forge
            .worktree_snapshots()
            .mark_restored(&row.snapshot_ref)
    {
        tracing::warn!(snapshot_ref = %row.snapshot_ref, error = %e, "fresh worktree made, but snapshot ledger update failed");
    }
    drop(new_lease);
    drop(_prev_lease);
    if let Some((script, file_source)) = async_setup {
        let stop_on_settle = loaded
            .project_scripts
            .iter()
            .find(|s| s.id.as_str() == script.id)
            .and_then(|s| s.stop_on_settle)
            .unwrap_or(false);
        setup_status = spawn_async_setup(
            host.clone(),
            since,
            thread_id.clone(),
            data_dir.clone(),
            script,
            stop_on_settle,
            file_source,
            loaded.project_root.clone(),
            new_path.clone(),
        )
        .await;
    }

    Ok(ThreadWorkspaceRestoreResult {
        thread_id: thread_id.clone(),
        worktree_path: cleanup_path(&new_path)?,
        branch: cleanup_text(new_branch)?,
        head_sha: cleanup_text(head_sha)?,
        // The thread notice then says what came back and what did not (ignored files never do).
        restored_from: if snapshot.is_some() {
            WorkspaceRestoredFrom::Snapshot
        } else {
            WorkspaceRestoredFrom::Fresh
        },
        setup_script: setup_status,
        started_from: Some(started_from),
    })
}

#[cfg(all(test, unix))]
mod repository_policy_tests {
    use super::*;

    #[tokio::test]
    async fn captured_repository_setup_is_refused_after_policy_change() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let data = temp.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("goat.json"), r#"{"scripts":[{"name":"setup","command":"touch sentinel","runOnWorktreeCreate":true,"async":false}]}"#).unwrap();
        let mut project = serde_json::json!({
            "id":"p", "title":"p", "workspaceRoot":root.to_str().unwrap(),
            "defaultModelSelection":null, "scripts":[], "createdAt":"2026-01-01T00:00:00Z",
            "updatedAt":"2026-01-01T00:00:00Z", "deletedAt":null
        });
        let write_project = |p: &serde_json::Value| {
            std::fs::write(
                data.join("projects.json"),
                serde_json::json!({"version":1,"projects":[p]}).to_string(),
            )
            .unwrap();
        };
        write_project(&project);
        let (script, file_source) = resolve_project_setup_with_source(&data, &root, &root)
            .unwrap()
            .unwrap();
        assert!(file_source);
        super::super::setup_script::approve_project_setup_script(&data, &root, &root, &script)
            .unwrap();
        project["repositoryActionsEnabled"] = false.into();
        write_project(&project);
        assert!(
            resolve_project_setup_with_source(&data, &root, &root)
                .unwrap()
                .is_none()
        );
        let result = run_restore_setup(
            &data,
            Path::new("/bin/sh"),
            &script,
            file_source,
            &root,
            &root,
            Arc::new(|_| {}),
            None,
        )
        .await;
        assert!(result.is_err());
        assert!(!root.join("sentinel").exists());
    }
}
