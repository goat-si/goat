//! Preparing a thread's workspace before its first run.
//!
//! Ported from v1 `orchestration-v2/ThreadLaunchService.ts:383-459` (branch, start from origin,
//! fetch), `:740-822` (setup script, sync vs async), `launchBranch.ts`,
//! `packages/shared/src/git.ts:19,108-127` (`goat/<hex>` branch names) and the v1 setting default
//! `newWorktreesStartFromOrigin: true` (`settings.ts:1307-1309`). PRD part5/worktree §3-4: the
//! send is accepted first; preparation runs before `run.started`, so a failure is "not sent yet"
//! (an `item.completed` of kind `workspace_preparation` with Retry), never "maybe sent".
//!
//! The setup script uses the unified resolution shared with restore and approval seeding:
//! stored `project.scripts` (`runOnWorktreeCreate`) in `<data_dir>/projects.json`, falling back
//! to the new worktree's `goat.json` (or legacy `t3.json`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    PreparationFailureReason, ThreadEnvMode, ThreadWorkspace, WorkspaceNote, WorkspaceStrategy,
    WorktreePreparation, WorktreeSubmodulesKnown,
};

use super::attach::check_worktree_path;
use super::create::{
    CreateWorktreeInput, SubmoduleMode, create_worktree_cancellable, ensure_worktree_base_commit,
    fetch_worktree_base_commit, finish_submodules, has_local_commit, inspect_existing_branch,
    release_worktree, resolve_worktree_base_remote,
};
use super::directory::{managed_worktrees_directories, resolve_worktree_scratch_dir};
use super::git::{Git, GitFailureReason};
use super::preflight::{PreflightError, WorktreeLaunch, check_worktree_base};
use super::prep_log::PreparationLog;
use super::setup_script::{
    ApprovedScriptDigests, SetupScriptApproval, SetupScriptEnvOptions, SetupScriptGuardOptions,
    run_setup_script_guarded, run_setup_script_guarded_with_started, select_project_setup,
    setup_script_digest_enforcement_env_enabled, verify_setup_script_digest_for_project,
};

mod flow;
mod setup;
mod snapshot;

use flow::*;
pub use setup::*;

/// v1 `newWorktreesStartFromOrigin` default (`settings.ts:1307-1309`).
pub const START_FROM_ORIGIN_DEFAULT: bool = true;

/// Where and how a thread's workspace is prepared.
#[derive(Debug, Clone)]
pub struct PrepareRequest {
    pub project_title: String,
    pub project_root: PathBuf,
    pub strategy: WorkspaceStrategy,
    /// `<data dir>/worktrees`.
    pub default_dir: PathBuf,
    /// The `worktreesDirectory` setting as typed.
    pub worktrees_directory: String,
    pub home: Option<PathBuf>,
    pub shell: PathBuf,
    pub extras: PrepareExtras,
    /// A Retry after a setup failure: the worktree that attempt made (from the card).
    pub resume: Option<CreatedCheckout>,
    /// The branch an earlier attempt recorded before it asked git for the worktree (saved
    /// launch): when that attempt stopped before its checkout was recorded, Retry finds the
    /// checkout by this branch.
    pub planned_branch: Option<String>,
}

/// What a start adds that the contract's [`WorkspaceStrategy`] does not carry.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareExtras {
    /// In-memory choice for one preparation attempt; never persisted across a restart.
    #[serde(skip)]
    pub skip_setup: bool,
    /// A fork's pinned snapshot of the source's uncommitted changes
    /// (`refs/goat/snapshots/fork-<uuid>`, P5-K), applied in the new worktree under the creation
    /// lock.
    pub carry_snapshot: Option<String>,
    #[serde(default)]
    pub carry_snapshot_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparationFailure {
    pub error: String,
    pub can_retry: bool,
    pub reason: PreparationFailureReason,
    pub log: Option<String>,
    /// The worktree this attempt created before it failed (the setup script failed): kept on
    /// the card so a Retry continues in it instead of making another.
    pub created: Option<Box<CreatedCheckout>>,
    pub setup_script_approval: Option<Box<goat2_contracts::SetupScriptApproval>>,
}

/// A worktree a preparation made: where it is and the branch checked out in it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreatedCheckout {
    pub path: String,
    pub branch: String,
}

/// What a preparation records as it goes, before the step that could leave something behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareProgress {
    /// The branch is chosen; git is asked for the worktree next. Must be durable before that.
    Planned { branch: String },
    /// Git made the worktree.
    Created(CreatedCheckout),
    /// The carried snapshot ref was consumed after the checkout was durably recorded.
    SnapshotConsumed { reference: String, oid: String },
}

/// Records [`PrepareProgress`] durably; an error stops a `Planned` step before git runs.
pub type OnProgress<'a> = &'a (dyn Fn(PrepareProgress) -> std::io::Result<()> + Send + Sync);

/// The ready workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub workspace: ThreadWorkspace,
    pub started_from_origin: bool,
}

/// A `GitRefName` as text (the contract type serialises as a plain string).
pub fn ref_text(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Derives a display project title from a repository or bare-repository path
/// (stripping GOAT's managed bare-repo `--<sha256_12>.git` suffix or a plain `.git`).
pub fn project_title_for_root(root: &Path, fallback: &str) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .map(|n| {
            let stripped = super::managed_repo::strip_managed_bare_repo_suffix(&n);
            if stripped != n {
                return stripped.to_owned();
            }
            n.strip_suffix(".git")
                .filter(|stem| !stem.is_empty())
                .map_or(n.clone(), str::to_owned)
        })
        .unwrap_or_else(|| fallback.to_owned())
}

const SNAPSHOT_NOTE: (&str, &str) = ("Private snapshot of ", ". Changes here do not reach it.");

/// The card note of a snapshot of `source`: shown to people, and read back by [snapshot_source].
pub fn snapshot_note(source: &Path) -> WorkspaceNote {
    let (before, after) = SNAPSHOT_NOTE;
    // Within the note's limit of 2,000 also for a very long path.
    let source = clip(&source.to_string_lossy(), 1900);
    WorkspaceNote(format!("{before}{source}{after}"))
}

/// The folder a [WorkspaceStrategy::Snapshot] workspace was copied from; `None` for any other. It is
/// the launch's folder, where `root` is the bare mirror for a checkout of a managed repository.
pub fn snapshot_source(workspace: &ThreadWorkspace) -> Option<&str> {
    let (before, after) = SNAPSHOT_NOTE;
    let note = (workspace.note.as_ref())
        .filter(|_| workspace.managed && workspace.mode == ThreadEnvMode::Worktree)?;
    note.0.strip_prefix(before)?.strip_suffix(after)
}

/// Whether a workspace is a [WorkspaceStrategy::Snapshot] the host made.
pub fn is_snapshot(workspace: &ThreadWorkspace) -> bool {
    snapshot_source(workspace).is_some()
}

/// The workspace a strategy starts with, written by `start_thread` before preparation runs.
pub fn initial_workspace(root: &Path, strategy: &WorkspaceStrategy) -> ThreadWorkspace {
    let root_s = root.to_string_lossy().into_owned();
    let (mode, worktree_path, branch, base_ref, preparation) = match strategy {
        WorkspaceStrategy::Root { branch } => (
            ThreadEnvMode::Local,
            None,
            branch.as_ref().map(ref_text),
            None,
            None,
        ),
        WorkspaceStrategy::Worktree {
            base_ref, branch, ..
        } => (
            ThreadEnvMode::Worktree,
            None,
            branch.as_ref().map(ref_text),
            Some(
                base_ref
                    .as_ref()
                    .map(ref_text)
                    .unwrap_or_else(|| "HEAD".to_owned()),
            ),
            Some(WorktreePreparation::Preparing),
        ),
        WorkspaceStrategy::ExistingWorktree {
            worktree_path,
            branch,
        } => (
            ThreadEnvMode::Worktree,
            Some(worktree_path.clone()),
            branch.as_ref().map(ref_text),
            None,
            Some(WorktreePreparation::Preparing),
        ),
        WorkspaceStrategy::Snapshot {} => (
            ThreadEnvMode::Worktree,
            None,
            None,
            Some("HEAD".to_owned()),
            Some(WorktreePreparation::Preparing),
        ),
    };
    ThreadWorkspace {
        mode,
        root: root_s,
        worktree_path,
        branch,
        base_ref,
        managed: strategy.makes_worktree(),
        preparation,
        note: matches!(strategy, WorkspaceStrategy::Snapshot {}).then(|| snapshot_note(root)),
        repository: None,
        same_repository: None,
    }
}

/// The strategy a stored workspace stands for, for Retry: what the card keeps (base, branch,
/// path); options it does not keep take their defaults.
pub fn strategy_of(workspace: &ThreadWorkspace) -> Option<WorkspaceStrategy> {
    if is_snapshot(workspace) {
        return Some(WorkspaceStrategy::Snapshot {});
    }
    let value = match (
        &workspace.mode,
        &workspace.base_ref,
        &workspace.worktree_path,
    ) {
        (ThreadEnvMode::Worktree, Some(base), _) => serde_json::json!({
            "type": "worktree", "baseRef": base, "branch": workspace.branch,
        }),
        (ThreadEnvMode::Worktree, None, _) if workspace.managed => serde_json::json!({
            "type": "worktree", "branch": workspace.branch,
        }),
        (ThreadEnvMode::Worktree, None, Some(path)) => serde_json::json!({
            "type": "existing_worktree", "worktreePath": path, "branch": workspace.branch,
        }),
        _ => return None,
    };
    let mut value = value;
    if let Some(obj) = value.as_object_mut() {
        obj.retain(|_, v| !v.is_null());
    }
    serde_json::from_value(value).ok()
}

/// v1 `buildTemporaryWorktreeBranchName` (`git.ts:108-117`).
fn temporary_branch() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("goat/{}", &hex[..8])
}

struct Log(Arc<Mutex<PreparationLog>>);

impl Log {
    fn note(&self, line: &str) {
        super::prep_log::append_shared(&self.0, line);
    }
    fn render(&self) -> Option<String> {
        super::prep_log::render_shared(&self.0)
    }
}

fn fail(
    log: &Log,
    reason: PreparationFailureReason,
    can_retry: bool,
    error: String,
) -> PreparationFailure {
    log.note(&error);
    PreparationFailure {
        error: clip(&error, 2000),
        can_retry,
        reason,
        log: log.render(),
        created: None,
        setup_script_approval: None,
    }
}

/// A `post-checkout` hook refusal (`create.rs` digest gate) with what a person needs to approve
/// it: the hook's path and the SHA-256 of the whole file as it is now. The hook's content is not
/// copied into the thread (like setup commands, shell text may hold credentials); the person
/// reviews the file itself, and approving re-hashes it so only the content they saw is approved.
async fn hook_refusal(
    git: &Git,
    req: &PrepareRequest,
    log: &Log,
    detail: &str,
) -> PreparationFailure {
    let mut failure = fail(
        log,
        PreparationFailureReason::WorktreeHook,
        true,
        super::redact::redact_preview(detail),
    );
    let hook =
        super::create::resolve_post_checkout_hook(git, &req.project_root, req.home.as_deref())
            .await
            .ok()
            .flatten();
    if let Some(hook) = hook
        && let Ok(digest) = super::setup_script::compute_file_sha256(&hook.path)
    {
        failure.setup_script_approval = Some(Box::new(goat2_contracts::SetupScriptApproval {
            name: super::create::POST_CHECKOUT_HOOK.to_string(),
            command: super::redact::redact_preview(&hook.path.to_string_lossy()),
            digest,
        }));
    }
    failure
}

fn clip(text: &str, units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        used += c.len_utf16();
        if used > units.saturating_sub(1) {
            out.push('…');
            return out;
        }
        out.push(c);
    }
    out
}

fn git_reason(reason: GitFailureReason) -> (PreparationFailureReason, bool) {
    match reason {
        GitFailureReason::DiskSpace => (PreparationFailureReason::DiskSpace, true),
        GitFailureReason::BranchAlreadyExists => (PreparationFailureReason::BranchConflict, true),
        // The snapshot ref stays available so Retry can carry the same changes again.
        GitFailureReason::Carry => (PreparationFailureReason::Add, true),
        GitFailureReason::InvalidInput => (PreparationFailureReason::InvalidInput, false),
        _ => (PreparationFailureReason::Add, true),
    }
}

/// Prepares the workspace. Never retries by itself (PRD §4): a failure waits for Retry.
pub async fn prepare(git: &Git, req: &PrepareRequest) -> Result<Prepared, PreparationFailure> {
    prepare_with(git, req, &|_| Ok(())).await
}

/// [`prepare`], recording through `on_progress` the branch before git is asked for the worktree
/// and the checkout as soon as git made it (before its setup script): a failed setup, a
/// cancellation, a host stop or a crash leaves the checkout findable, and a Retry continues in
/// it instead of making another.
pub async fn prepare_with(
    git: &Git,
    req: &PrepareRequest,
    on_progress: OnProgress<'_>,
) -> Result<Prepared, PreparationFailure> {
    prepare_with_approval(git, req, &SetupScriptApproval::FromDataDir, on_progress).await
}

/// [`prepare_with`] with an explicit setup-script SHA-256 approval policy.
pub async fn prepare_with_approval(
    git: &Git,
    req: &PrepareRequest,
    approval: &SetupScriptApproval,
    on_progress: OnProgress<'_>,
) -> Result<Prepared, PreparationFailure> {
    Box::pin(prepare_with_approval_inner(
        git,
        req,
        approval,
        on_progress,
        None,
        false,
        false,
    ))
    .await
}

/// [`prepare_with`] that a Stop can end (`cancel` set to true). Checkout creation is never cut
/// short: a stop during `git worktree add` lets it finish, record the checkout and release its
/// lock, and the attempt then fails with Retry carrying that checkout. A running setup script is
/// killed with its process group. A stop after a successful setup (or after an async setup was
/// handed off) leaves the preparation ready; the held input then waits for resume.
pub async fn prepare_cancellable(
    git: &Git,
    req: &PrepareRequest,
    on_progress: OnProgress<'_>,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<Prepared, PreparationFailure> {
    Box::pin(prepare_with_approval_inner(
        git,
        req,
        &SetupScriptApproval::FromDataDir,
        on_progress,
        Some(cancel),
        false,
        false,
    ))
    .await
}

/// [`prepare`] for a surface without the approval card (an agent's `worktree.handoff`): the
/// setup-script and hook digest gates apply only when explicitly opted in (`GOAT2_ENFORCE_*=1`).
/// The agent already runs commands in its own shell, so a gate here would protect nothing; a
/// changed script it could not approve would only dead-end the handoff.
pub async fn prepare_without_card(
    git: &Git,
    req: &PrepareRequest,
) -> Result<Prepared, PreparationFailure> {
    prepare_with_approval(
        git,
        req,
        &SetupScriptApproval::FromDataDirOptIn,
        &|_| Ok(()),
    )
    .await
}

/// Prepare a new checkout without running setup before its workspace is bound.
pub async fn prepare_deferred_setup(
    git: &Git,
    req: &PrepareRequest,
) -> Result<Prepared, PreparationFailure> {
    Box::pin(prepare_with_approval_inner(
        git,
        req,
        &SetupScriptApproval::FromDataDir,
        &|_| Ok(()),
        None,
        true,
        false,
    ))
    .await
}

type Cancel = Option<tokio::sync::watch::Receiver<bool>>;

fn stop_requested(cancel: &Cancel) -> bool {
    cancel.as_ref().is_some_and(|c| *c.borrow())
}

#[cfg(all(test, unix))]
mod deferred_setup_tests;

#[cfg(test)]
mod log_tests;

#[cfg(test)]
mod snapshot_tests;

/// Resolves once a stop is requested; never without a cancel channel (or once its sender is gone).
async fn stop_signal(cancel: Cancel) {
    if let Some(mut c) = cancel
        && c.wait_for(|stop| *stop).await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

/// The launch's submodule choice as `create_worktree` takes it (`None`: the project's file).
fn submodule_mode(choice: Option<WorktreeSubmodulesKnown>) -> Option<SubmoduleMode> {
    choice.map(|m| match m {
        WorktreeSubmodulesKnown::Recursive => SubmoduleMode::Recursive,
        WorktreeSubmodulesKnown::TopLevel => SubmoduleMode::TopLevel,
        WorktreeSubmodulesKnown::None => SubmoduleMode::None,
    })
}

const STOPPED: &str = "Workspace preparation stopped.";

fn stopped(log: &Log, reason: PreparationFailureReason) -> PreparationFailure {
    fail(log, reason, true, STOPPED.into())
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    pub static REPLACE_SETUP_BEFORE_SPAWN: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>,
    > = std::sync::LazyLock::new(Default::default);
    pub static FAIL_CLEANUP: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashSet<String>>,
    > = std::sync::LazyLock::new(Default::default);
    pub struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub static AFTER_DELETE: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Pause>>>,
    > = std::sync::LazyLock::new(Default::default);
}
