//! `git worktree add` for a thread.
//!
//! Ported from v1 `GitVcsDriverCore.ts:3776-4345` (`createWorktree`), with the helpers it uses:
//! `readBranchTip` / `inspectExistingBranch` (`:3621-3703`), `resolveBranchBase`
//! (`:3256-3286`), `findPrimaryRemoteName` (`:1056-1063`), `resolveWorktreeBaseRemote`
//! (`:4543-4581`), `removeStaleTemporaryPacks` (`:4588-4613`), `fetchWorktreeBase` /
//! `fetchWorktreeBaseCommit` (`:4621-4725`), `existingBranchConflict.ts`,
//! `worktreeCreationLock.ts` and `gitBranchBaseKeys.ts`. The start-from-origin rule follows
//! `ThreadLaunchService.ts:407-459`.
//!
//! Not ported (see `docs/PROVENANCE.md`): sparse-checkout excludes, Windows checkout settings,
//! `core.worktree` pinning and post-checkout replay for submodule git dirs, keeping a worktree
//! whose post-checkout hook stalled, the submodule clone-recovery retry and workspace leases (GOAT 2
//! re-checks the branch state instead). The index refresh after the add is ported in
//! [`super::index_refresh`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::attach::outside_managed_note;
use super::blocking::Hold;
use super::directory::{
    WorktreesDirectoryStatus, cache_scratch_root, ensure_unindexed, is_managed_worktree_path,
    managed_worktrees_directories, resolve_available_worktrees_directory,
    resolve_worktree_scratch_dir,
};
use super::git::{
    Git, GitCommandError, GitFailureReason, GitOptions, LineSink, NON_INTERACTIVE_ENV,
    WORKTREE_ADD_STALL, WORKTREE_BASE_FETCH_STALL,
};
use super::include::{IncludeReport, copy_worktree_include_holding};
use super::list::{WorktreeRecord, list_worktrees};
use super::names::{
    available_worktree_path, generated_worktree_name, is_same_worktree_path, refuse_option_like_ref,
};
use super::space::{DiskSpace, SpaceLevel};
use super::symlinks::{SymlinkDirectoriesReport, apply_project_symlink_directories};

mod base_fetch;
mod branch;
mod hooks;
mod submodules;

pub use base_fetch::*;
pub use branch::*;
pub use hooks::*;
pub use submodules::*;

const OP: &str = "worktree.create";

/// v1 `WorktreeSubmodules` (`environment.ts:68`); built-in default `recursive`
/// (`goatProjectFile.ts:147`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SubmoduleMode {
    #[default]
    Recursive,
    TopLevel,
    None,
}

#[derive(Debug, Clone)]
pub struct CreateWorktreeInput {
    /// The project checkout the worktree is added to.
    pub cwd: PathBuf,
    /// Where the worktree starts: a branch, remote ref or commit.
    pub ref_name: String,
    /// The branch the worktree creates (`-b`); `None` checks out `ref_name` itself.
    pub new_branch: Option<String>,
    /// The base recorded for the new branch (`branch.<b>.goat2-merge-base`).
    pub base_ref_name: Option<String>,
    /// An explicit folder; `None` = a generated folder in the managed directory.
    pub path: Option<PathBuf>,
    /// The `worktreesDirectory` setting as typed (empty = default).
    pub worktrees_directory: String,
    pub default_dir: PathBuf,
    pub home: Option<PathBuf>,
    /// The person's or thread's submodule choice; `None` = `goat.json`, else recursive.
    pub submodules: Option<SubmoduleMode>,
    /// Sets `GOAT_WORKTREE_SETUP=0` for the repository's own hooks while GOAT runs setup itself.
    pub skip_setup_hook: bool,
    /// Gate the repository's `post-checkout` hook by its approved SHA-256: refuse one that is
    /// unapproved or changed since its approval, and pin a relative `core.hooksPath` so git runs
    /// the file that was checked. A thread's preparation sets it by default (its refusal card lets
    /// the person approve); surfaces without that card pass
    /// [`super::setup_script::worktree_hook_digest_enforcement_env_opted_in`], so without the
    /// opt-in they neither refuse nor dead-end on a hook approved earlier and changed since.
    pub gate_post_checkout_hook: bool,
    /// v1 `reuseExistingBranch`: continue a branch an earlier attempt left, when that loses
    /// nothing (no commits the base lacks, no uncommitted changes, checked out only here).
    pub reuse_existing_branch: bool,
    /// With `reuse_existing_branch`: whether a checkout of the branch that already exists may be
    /// continued. A thread's preparation says no: it continues only checkouts it recorded as
    /// made, so a checkout found here (another launch's, or one made in between) is refused,
    /// and `git worktree add` itself refuses a branch checked out after this check.
    pub adopt_existing_checkout: bool,
    /// Link `goat.json` `symlinkDirectories` to the project's own folders. Off for a snapshot:
    /// a write through such a link changes the source checkout.
    pub link_project_directories: bool,
    pub carry_snapshot: Option<String>,
    pub carry_snapshot_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleOutcome {
    pub mode: SubmoduleMode,
    pub ok: bool,
    pub detail: Option<String>,
}

/// How an existing branch was continued (v1 `onExistingBranch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExistingBranch {
    /// Its worktree already was this launch's folder.
    Reused,
    /// It had no worktree; one was added for it.
    Added,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    /// The managed directory used, when the path was generated.
    pub directory: Option<WorktreesDirectoryStatus>,
    /// Git's lock on the new worktree while GOAT prepares it; [`release_worktree`] removes it.
    pub lock_reason: Option<String>,
    pub submodules: Option<SubmoduleOutcome>,
    pub existing: Option<ExistingBranch>,
    pub fast_forwarded: bool,
    /// An explicit path outside the managed folder: shown as set by hand, never auto-cleaned.
    pub outside_managed_root: bool,
    /// One line for the person or agent, when something is unusual.
    pub note: Option<String>,
    /// The worktree's own scratch folder (`GOAT_SCRATCH`), removed with it.
    pub scratch: Option<PathBuf>,
    /// What `.worktreeinclude` copied.
    pub include: Option<IncludeReport>,
    /// What `symlinkDirectories` in `goat.json` linked or skipped.
    pub symlinks: Option<SymlinkDirectoriesReport>,
    /// Free space is low (v1 elevated level); the worktree was still made.
    pub disk_warning: Option<String>,
    pub carry_snapshot_oid: Option<String>,
}

/// Creation locks this process holds (by reason) until [`release_worktree`].
static ACTIVE_LOCKS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

const LOCK_PREFIX: &str = "goat2-create-";

/// v1 `worktreeCreationReason` (`worktreeCreationLock.ts:9-12`). GOAT 2 records its process id
/// as the holder, and uses its own prefix so a v1 server on the same machine never takes GOAT 2's
/// lock for its own (or the reverse).
fn creation_reason() -> String {
    format!(
        "{LOCK_PREFIX}{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolderState {
    /// Still being prepared.
    Live,
    /// The preparing process is gone; the lock can be recovered.
    Dead,
    /// GOAT cannot tell (a v1 lock, or a process id now used by another program).
    Unknown,
}

/// v1 `worktreeCreationHolder` (`worktreeCreationLock.ts:14-17`); `None` for a lock that is not
/// a creation lock.
pub fn creation_holder(reason: &str) -> Option<HolderState> {
    if reason.starts_with("goat-create-") {
        return Some(HolderState::Unknown);
    }
    let rest = reason.strip_prefix(LOCK_PREFIX)?;
    let pid: u32 = rest.split('-').next()?.parse().ok()?;
    if pid == std::process::id() {
        let live = ACTIVE_LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(reason);
        return Some(if live {
            HolderState::Live
        } else {
            HolderState::Dead
        });
    }
    Some(if pid_alive(pid) {
        HolderState::Unknown
    } else {
        HolderState::Dead
    })
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks whether the process exists.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// The free space where the worktree goes (a test can stand in a value for a branch).
fn disk_space_for(path: &Path, branch: Option<&str>) -> Option<DiskSpace> {
    #[cfg(test)]
    if let Some(b) = branch
        && let Some(space) = test_hooks::DISK_SPACE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(b)
    {
        return Some(*space);
    }
    let _ = branch;
    super::space::disk_space(path)
}

/// v1 `defaultCheckoutWorkers` (`worktreeCheckout.ts:114-116`).
fn default_checkout_workers() -> &'static str {
    if cfg!(windows) { "8" } else { "0" }
}

/// Reads `worktreeSubmodules` from the new worktree's `goat.json` (or legacy `t3.json`); an
/// unreadable or invalid file means the built-in `recursive` (`GitVcsDriverCore.ts:4198-4233`).
fn project_file_submodules(worktree: &Path) -> SubmoduleMode {
    for name in ["goat.json", "t3.json"] {
        match std::fs::read_to_string(worktree.join(name)) {
            Ok(text) => {
                return serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("worktreeSubmodules").cloned())
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or_default();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return SubmoduleMode::default(),
        }
    }
    SubmoduleMode::default()
}

/// `<base>-<N>` beside `base` (the names [`available_worktree_path`] gives).
fn is_suffixed_variant(candidate: &Path, base: &Path) -> bool {
    let (Some(name), Some(base_name)) = (candidate.file_name(), base.file_name()) else {
        return false;
    };
    let (name, base_name) = (name.to_string_lossy(), base_name.to_string_lossy());
    let suffixed = name
        .strip_prefix(base_name.as_ref())
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    suffixed
        && match (candidate.parent(), base.parent()) {
            (Some(a), Some(b)) => real(a) == real(b),
            _ => false,
        }
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Releases GOAT's creation lock if the creation is dropped (cancelled) before it hands the
/// worktree to its caller, once the last bulk step that still writes there has ended (v1's interruption-safe `release`, `GitVcsDriverCore.ts:3969-3980,4142-4188`).
struct LockGuard {
    git: Git,
    cwd: PathBuf,
    path: PathBuf,
    reason: String,
    armed: AtomicBool,
}

impl LockGuard {
    fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if !*self.armed.get_mut() {
            return;
        }
        ACTIVE_LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.reason);
        let (git, cwd, path, reason) = (
            self.git.clone(),
            self.cwd.clone(),
            self.path.clone(),
            self.reason.clone(),
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move { unlock_if_ours(&git, &cwd, &path, &reason).await });
        }
    }
}

/// Creates the worktree. The new worktree stays locked by git (`--lock --reason goat2-create-…`)
/// until [`release_worktree`], so a concurrent `git worktree prune` or cleanup never removes it
/// while GOAT prepares it. On failure or cancellation the lock is released; a checkout git already
/// registered is kept and named in the error, and a retry with `reuse_existing_branch` continues
/// it.
pub async fn create_worktree(
    git: &Git,
    input: &CreateWorktreeInput,
    log: LineSink<'_>,
) -> Result<CreatedWorktree, GitCommandError> {
    create_worktree_cancellable(git, input, log, None).await
}

/// [`create_worktree`] that a Stop can cut short where it may run without limit: once `cancel`
/// reads true, a running submodule update is killed with its process group (dropping its run)
/// and reported as not done. Everything else finishes, so the checkout is complete enough to be
/// recorded and unlocked by the caller, which then settles the stop.
pub async fn create_worktree_cancellable(
    git: &Git,
    input: &CreateWorktreeInput,
    log: LineSink<'_>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<CreatedWorktree, GitCommandError> {
    let cwd = input.cwd.as_path();
    refuse_option_like_ref(OP, cwd, Some(&input.ref_name))?;
    refuse_option_like_ref(OP, cwd, input.new_branch.as_deref())?;
    let target_branch = input.new_branch.as_deref().unwrap_or(&input.ref_name);
    let (mut path, directory) = match &input.path {
        Some(p) => (super::directory::normalize(&cwd.join(p)), None),
        None => {
            let repo = repository_paths(git, cwd).await?;
            let repo_name = repo
                .worktree_root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .map(|n| {
                    n.strip_suffix(".git")
                        .filter(|stem| !stem.is_empty())
                        .map_or(n.clone(), str::to_owned)
                })
                .unwrap_or_else(|| "repository".into());
            let name =
                generated_worktree_name(target_branch, &repo.git_common_dir.to_string_lossy());
            let status = resolve_available_worktrees_directory(
                &input.worktrees_directory,
                &input.default_dir,
                input.home.as_deref(),
            );
            if let Some(u) = &status.unavailable {
                log(&format!(
                    "Worktree location \"{}\" {}; using {}",
                    status.configured,
                    u.reason.describe(),
                    status.directory.display()
                ));
            }
            (status.directory.join(&repo_name).join(name), Some(status))
        }
    };

    let new_branch = input.new_branch.as_deref();
    let reuse = new_branch.is_some() && input.reuse_existing_branch;
    let state = match (reuse, new_branch) {
        (true, Some(b)) => inspect_existing_branch(git, cwd, b, &input.ref_name).await?,
        _ => None,
    };
    let mut existing = None;
    let mut fast_forwarded = false;
    // (inspected tip, base) of an existing branch to fast-forward in the new checkout.
    let mut move_after_add: Option<(String, String)> = None;
    if let (Some(branch), Some(state)) = (new_branch, &state) {
        let checked_out_at = state.worktree_path.clone();
        let target = path.to_string_lossy().into_owned();
        let conflict = |problem: String| GitCommandError {
            operation: OP,
            command: "git worktree add".into(),
            cwd: cwd.to_path_buf(),
            detail: existing_branch_conflict_detail(
                branch,
                &problem,
                checked_out_at
                    .as_deref()
                    .map(|p| p.to_string_lossy())
                    .as_deref(),
                &target,
            ),
            reason: GitFailureReason::BranchAlreadyExists,
            exit_code: None,
        };
        if state.unique_commits > 0 {
            return Err(conflict(unique_commits_problem(
                state.unique_commits,
                &input.ref_name,
            )));
        }
        fast_forwarded = state.tip != state.base_sha;
        if let Some(at) = &checked_out_at {
            if input.carry_snapshot.is_some() {
                return Err(conflict(
                    "already has a worktree; carrying changes requires a new checkout".into(),
                ));
            }
            let at_str = at.to_string_lossy();
            if !input.adopt_existing_checkout {
                return Err(conflict(format!(
                    "is checked out at {at_str}, which GOAT did not make for this launch"
                )));
            }
            // A generated folder may have been given a -N suffix by the attempt that left it.
            let same = is_same_worktree_path(&at_str, &target)
                || is_same_worktree_path(&at_str, &real(&path).to_string_lossy())
                || real(at) == real(&path)
                || (input.path.is_none() && is_suffixed_variant(at, &path));
            if !same {
                return Err(conflict(format!(
                    "is checked out at {at_str}, outside this launch's worktree folder {target}"
                )));
            }
            if state.dirty {
                return Err(conflict(format!(
                    "its worktree {at_str} has uncommitted changes"
                )));
            }
            // v1 holds the workspace lease across the recheck and the fast-forward
            // (`GitVcsDriverCore.ts:3871-3899`), so no thread starts in the checkout meanwhile.
            let Some(_lease) = super::lease::try_lease(at) else {
                return Err(conflict("has a worktree that is in use".into()));
            };
            let current = inspect_existing_branch(git, cwd, branch, &input.ref_name).await?;
            let unchanged = current.as_ref().is_some_and(|c| {
                c.worktree_path.as_deref() == Some(at.as_path()) && c.tip == state.tip && !c.dirty
            });
            if !unchanged {
                return Err(conflict(
                    "changed while GOAT was checking its worktree".into(),
                ));
            }
            if fast_forwarded {
                // Never over an ignored file the base starts tracking (a local config, say).
                git.run(
                    OP,
                    at,
                    &[
                        "merge",
                        "--ff-only",
                        "--no-overwrite-ignore",
                        "--quiet",
                        &state.base_sha,
                    ],
                    GitOptions::default(),
                )
                .await?;
            }
            path = at.clone();
            existing = Some(ExistingBranch::Reused);
        } else {
            if fast_forwarded {
                #[cfg(test)]
                test_hooks::before_branch_move(branch);
                // Moved only once this launch's own checkout holds the branch (below, after
                // `git worktree add`): moving the ref first could move it under a checkout another
                // process made in between. v1 force-moves it first (GitVcsDriverCore.ts:3901-3909).
                move_after_add = Some((state.tip.clone(), state.base_sha.clone()));
            }
            existing = Some(ExistingBranch::Added);
        }
        log(&format!(
            "Branch {branch} already exists; {}{}.",
            if existing == Some(ExistingBranch::Reused) {
                "continuing in its worktree"
            } else {
                "adding a worktree for it"
            },
            if fast_forwarded {
                " after moving it to the base"
            } else {
                ""
            }
        ));
    }
    if input.path.is_none() && existing != Some(ExistingBranch::Reused) {
        path = available_worktree_path(&path).map_err(|e| {
            GitCommandError::new(
                OP,
                cwd,
                GitFailureReason::Spawn,
                format!("Could not inspect the worktree destination: {e}"),
            )
        })?;
    }
    // Only a new checkout needs room; continuing one never is refused (owner 2026-11-29).
    let mut disk_warning = None;
    if existing != Some(ExistingBranch::Reused) {
        match disk_space_for(&path, new_branch).map(super::space::level) {
            Some(SpaceLevel::Critical(detail)) => {
                return Err(GitCommandError {
                    operation: OP,
                    command: "git worktree add".into(),
                    cwd: cwd.to_path_buf(),
                    detail: format!(
                        "Not enough free disk space for a new worktree: {detail}. Free up space or run it on another machine."
                    ),
                    reason: GitFailureReason::DiskSpace,
                    exit_code: None,
                });
            }
            Some(SpaceLevel::Low(detail)) => {
                log(&format!("Disk space is low: {detail}."));
                disk_warning = Some(detail);
            }
            _ => {}
        }
    }
    let managed_roots = managed_worktrees_directories(
        &input.worktrees_directory,
        &[],
        &input.default_dir,
        input.home.as_deref(),
    );
    let outside_managed_root =
        input.path.is_some() && !is_managed_worktree_path(&path, &managed_roots);
    let path_str = path.to_string_lossy().into_owned();
    let base = match (new_branch, &input.base_ref_name) {
        (Some(_), Some(b)) => resolve_branch_base(git, cwd, b).await?,
        _ => None,
    };
    let mut created = CreatedWorktree {
        path: path.clone(),
        branch: input.new_branch.clone(),
        directory,
        lock_reason: None,
        submodules: None,
        existing,
        fast_forwarded,
        outside_managed_root,
        note: outside_managed_root.then(|| outside_managed_note(&input.default_dir)),
        scratch: None,
        include: None,
        symlinks: None,
        disk_warning,
        carry_snapshot_oid: None,
    };
    if let Some(status) = &created.directory {
        ensure_unindexed(&status.directory).await;
    }

    // GOAT's creation lock stays releasable until the worktree is handed to the caller: a
    // cancellation anywhere before `Ok` (submodules, config writes) unlocks it.
    let mut guard: Option<Arc<LockGuard>> = None;
    if existing != Some(ExistingBranch::Reused) {
        let pinned_hooks_dir = verify_post_checkout_hook_before_add(git, input).await?;
        let help = git
            .run(
                OP,
                cwd,
                &["worktree", "add", "-h"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await?;
        let lock_on_add = format!("{}\n{}", help.stdout, help.stderr).contains("--reason");
        let lock_reason = creation_reason();
        let workers = config_value(git, cwd, "checkout.workers")
            .await?
            .unwrap_or_else(|| default_checkout_workers().to_string());
        let mut args: Vec<String> = vec!["-c".into(), format!("checkout.workers={workers}")];
        let creates_branch = new_branch.is_some() && existing.is_none();
        if creates_branch {
            args.extend(["-c".into(), "branch.autoSetupMerge=false".into()]);
        }
        let data_dir = input.default_dir.parent().unwrap_or(&input.default_dir);
        let is_managed_bare = git.allows_explicit_bare_root(cwd)
            || super::managed_repo::is_managed_repo_or_linked_worktree(data_dir, cwd);
        if is_managed_bare {
            args.extend([
                "-c".into(),
                format!("core.hooksPath={}", super::managed_repo::null_hooks_path()),
            ]);
        } else if let Some(dir) = &pinned_hooks_dir {
            // The verified hooks directory, not the new checkout's copy of a relative path.
            args.extend([
                "-c".into(),
                format!("core.hooksPath={}", dir.to_string_lossy()),
            ]);
        }
        let start = match (existing, new_branch) {
            (Some(ExistingBranch::Added), Some(branch)) => branch.to_string(),
            (Some(ExistingBranch::Added), None) => {
                return Err(GitCommandError::new(
                    OP,
                    cwd,
                    GitFailureReason::InvalidInput,
                    "Existing branch has no name",
                ));
            }
            _ => input.ref_name.clone(),
        };
        // Only a branch created by this carry attempt may be rolled back.
        // Compare its tip with the original base before deleting the ref.
        let rollback_base = if input.carry_snapshot.is_some() && creates_branch {
            Some(
                git.stdout(
                    OP,
                    cwd,
                    &["rev-parse", "--verify", &format!("{start}^{{commit}}")],
                )
                .await?,
            )
        } else {
            None
        };
        let cow_plan = if move_after_add.is_none() {
            super::cow_seed::plan_cow_seed(
                git,
                cwd,
                &start,
                is_managed_bare,
                pinned_hooks_dir.is_some(),
            )
            .await
            .ok()
        } else {
            None
        };
        args.extend(["worktree".into(), "add".into()]);
        if cow_plan.is_some() {
            args.push("--no-checkout".into());
        }
        if lock_on_add {
            args.extend(["--lock".into(), "--reason".into(), lock_reason.clone()]);
        }
        if let Some(branch) = new_branch.filter(|_| creates_branch) {
            args.extend(["-b".into(), branch.to_string()]);
        }
        args.extend(["--".into(), path_str.clone(), start]);
        let mut env = vec![("GIT_PROGRESS_DELAY".to_string(), "0".to_string())];
        if input.skip_setup_hook {
            env.push(("GOAT_WORKTREE_SETUP".into(), "0".into()));
        }
        ACTIVE_LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(lock_reason.clone());
        let lock_guard = Arc::new(LockGuard {
            git: git.clone(),
            cwd: cwd.to_path_buf(),
            path: path.clone(),
            reason: lock_reason.clone(),
            armed: AtomicBool::new(true),
        });
        created.lock_reason = Some(lock_reason.clone());
        let added = async {
            // One admin change at a time per repository (admin.rs); a transient race with a git
            // outside GOAT is retried once when it left no folder behind.
            super::admin::run(
                git,
                OP,
                cwd,
                &args,
                || GitOptions {
                    env: env.clone(),
                    stall: Some(WORKTREE_ADD_STALL),
                    on_line: Some(log),
                    fallback_detail: Some("git worktree add failed"),
                    ..Default::default()
                },
                // Nothing left behind: no folder, and no branch when this add was making it.
                || async {
                    !path.exists()
                        && match (creates_branch, new_branch) {
                            (true, Some(b)) => read_branch_tip(git, cwd, b)
                                .await
                                .is_ok_and(|tip| tip.is_none()),
                            _ => true,
                        }
                },
            )
            .await?;
            if !lock_on_add {
                // Git before 2.29 cannot lock on add; lock right after (best effort, as v1).
                let _ = git
                    .run(
                        OP,
                        cwd,
                        &[
                            "worktree",
                            "lock",
                            "--reason",
                            &lock_reason,
                            "--",
                            &path_str,
                        ],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await;
            }
            if let Some(plan) = &cow_plan {
                super::cow_seed::execute_cow_seed_or_fallback(
                    git,
                    plan,
                    &path,
                    std::sync::Arc::new(super::cow_seed::OsCowCloner),
                    super::cow_seed::CowFallbackCheckoutConfig {
                        workers: &workers,
                        env: &env,
                        on_line: Some(log),
                        hold: Some(lock_guard.clone()),
                    },
                )
                .await?;
            }
            if let Some((tip, base)) = &move_after_add {
                // The checkout holds the branch now, so nothing else can check it out. Its tip must
                // still be the one inspected (a commit made since is never lost), then it moves
                // forward to the base, never over an ignored file the base starts tracking.
                let head = git.stdout(OP, &path, &["rev-parse", "HEAD"]).await?;
                if head.trim() != tip {
                    return Err(GitCommandError::new(
                        OP,
                        cwd,
                        GitFailureReason::BranchAlreadyExists,
                        format!(
                            "Branch {} changed while GOAT was checking it.",
                            new_branch.unwrap_or_default()
                        ),
                    ));
                }
                git.run(
                    OP,
                    &path,
                    &[
                        "merge",
                        "--ff-only",
                        "--no-overwrite-ignore",
                        "--quiet",
                        base,
                    ],
                    GitOptions::default(),
                )
                .await?;
            }
            if let Some(branch) = new_branch.filter(|_| creates_branch) {
                let start = if input.ref_name == "-" {
                    "@{-1}"
                } else {
                    input.ref_name.as_str()
                };
                let symbolic = git
                    .lenient(OP, cwd, &["rev-parse", "--symbolic-full-name", start])
                    .await?;
                if symbolic.starts_with("refs/remotes/") {
                    git.run(
                        OP,
                        cwd,
                        &[
                            "branch",
                            &format!("--set-upstream-to={symbolic}"),
                            "--",
                            branch,
                        ],
                        GitOptions::default(),
                    )
                    .await?;
                }
            }
            Ok::<(), GitCommandError>(())
        }
        .await;
        if let Err(mut error) = added {
            let registered = registered_with(git, cwd, &path, &lock_reason).await;
            // The guard stays armed until the unlock finished: a cancellation during it still
            // releases the lock (the guard's drop unlocks again; unlocking twice is harmless).
            unlock_if_ours(git, cwd, &path, &lock_reason).await;
            ACTIVE_LOCKS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&lock_reason);
            lock_guard.disarm();
            if error.detail.contains("already exists") && error.detail.contains("branch") {
                error.reason = GitFailureReason::BranchAlreadyExists;
            }
            if registered
                && error.reason == GitFailureReason::NonZeroExit
                && let (Some(base), Some(branch)) = (rollback_base.as_deref(), new_branch)
                && git
                    .stdout(OP, &path, &["rev-parse", "HEAD"])
                    .await
                    .is_ok_and(|oid| oid.trim() == base.trim())
                && git
                    .stdout(OP, &path, &["symbolic-ref", "HEAD"])
                    .await
                    .is_ok_and(|name| name.trim() == format!("refs/heads/{branch}"))
                && super::remove::remove_worktree(git, cwd, &path, false)
                    .await
                    .is_ok()
                && !path.exists()
            {
                if git
                    .run(
                        OP,
                        cwd,
                        &[
                            "update-ref",
                            "--no-deref",
                            "-d",
                            &format!("refs/heads/{branch}"),
                            base.trim(),
                        ],
                        GitOptions::default(),
                    )
                    .await
                    .is_err()
                {
                    error
                        .detail
                        .push_str(" Checkout removed but the branch could not be rolled back.");
                }
                return Err(error);
            }
            if registered {
                error.detail = format!(
                    "{}. The unfinished checkout and branch were kept at {}.",
                    error.detail, path_str
                );
            }
            return Err(error);
        }
        guard = Some(lock_guard);
        #[cfg(test)]
        test_hooks::pause_after_add(new_branch).await;
    }

    if let Some(ref_name) = input.carry_snapshot.as_deref() {
        let carried = match input.carry_snapshot_oid.as_deref() {
            Some(oid) => super::carry::carry_uncommitted(git, &path, ref_name, oid, log).await,
            None => Err(GitCommandError::new(
                OP,
                &path,
                GitFailureReason::Carry,
                "Fork snapshot identity is missing.",
            )),
        };
        match carried {
            Ok(oid) => created.carry_snapshot_oid = Some(oid),
            Err(mut error) => {
                error.reason = GitFailureReason::Carry;
                if let Some(g) = &guard {
                    unlock_if_ours(git, cwd, &path, &g.reason).await;
                }
                let retained = super::remove::remove_worktree(git, cwd, &path, true)
                    .await
                    .is_err()
                    || path.exists();
                if retained {
                    error.detail = format!(
                        "{}; unfinished worktree retained at {}",
                        error.detail,
                        path.display()
                    );
                } else if let Some(g) = &guard {
                    ACTIVE_LOCKS
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&g.reason);
                    g.disarm();
                }
                return Err(error);
            }
        }
    }

    // v1 `refreshNewWorktreeIndex` (GitVcsDriverCore.ts:4191): a checkout this call has just made
    // gets one index refresh, so the host's lock-free status reads stop hashing its files again
    // (index_refresh.rs). Never fails the creation.
    if guard.is_some()
        && let super::index_refresh::IndexRefresh::Skipped(reason) =
            super::index_refresh::refresh_new_worktree_index(git, &path).await
    {
        tracing::warn!(worktree = %path.display(), %reason, "worktree index refresh skipped");
    }

    if path.join(".gitmodules").exists() {
        let data_dir = input.default_dir.parent().unwrap_or(&input.default_dir);
        let is_managed_bare = git.allows_explicit_bare_root(cwd)
            || super::managed_repo::is_managed_repo_or_linked_worktree(data_dir, cwd)
            || super::managed_repo::is_managed_repo_or_linked_worktree(data_dir, &path);
        let mode = if is_managed_bare {
            log("Skipping submodule checkout for auto-bootstrapped managed repository.");
            SubmoduleMode::None
        } else {
            input
                .submodules
                .unwrap_or_else(|| project_file_submodules(&path))
        };
        created.submodules = Some(update_submodules(git, &path, mode, log, cancel).await);
    }

    if existing != Some(ExistingBranch::Reused) {
        if input.link_project_directories
            && let Some(report) = apply_project_symlink_directories(cwd, &path)
        {
            if !report.linked.is_empty() {
                log(&format!(
                    "Symlinked {} configured directories from project root.",
                    report.linked.len()
                ));
            }
            for (what, why) in &report.skipped {
                log(&format!("symlinkDirectories: skipped {what}: {why}."));
            }
            if let Some(warning) = &report.exclude_warning {
                log(&format!(
                    "symlinkDirectories: git exclude warning: {warning}."
                ));
            }
            created.symlinks = Some(report);
        }
        let hold = guard.clone().map(|lock| lock as Hold);
        match copy_worktree_include_holding(git, cwd, &path, hold).await {
            Ok(Some(report)) => {
                if !report.copied.is_empty() {
                    log(&format!(
                        "Copied {} files listed in .worktreeinclude.",
                        report.copied.len()
                    ));
                }
                for (what, why) in &report.skipped {
                    log(&format!(".worktreeinclude: skipped {what}: {why}."));
                }
                created.include = Some(report);
            }
            Ok(None) => {}
            Err(e) => log(&format!(".worktreeinclude was not applied: {}", e.detail)),
        }
    }
    let scratch_root = cache_scratch_root(input.home.as_deref(), &input.default_dir);
    ensure_unindexed(&scratch_root).await;
    match resolve_worktree_scratch_dir(input.home.as_deref(), &input.default_dir, &path) {
        Ok(scratch) => match std::fs::create_dir_all(&scratch) {
            Ok(()) => created.scratch = Some(scratch),
            Err(e) => log(&format!(
                "Could not create the scratch folder {}: {e}",
                scratch.display()
            )),
        },
        Err(e) => log(&format!("Refused invalid scratch folder location: {e}")),
    }

    if let (Some(branch), Some(base)) = (new_branch, &base) {
        let env = vec![("LC_ALL".to_string(), "C".to_string())];
        let mut write = vec![(branch_base_config_key(branch), base.branch_name.clone())];
        if base.base_ref.starts_with("refs/remotes/") {
            // The base key names a branch on this machine; this one keeps the remote it came from.
            write.push((
                format!("branch.{branch}.goat2-merge-base-ref"),
                base.base_ref.clone(),
            ));
        }
        for (key, value) in write {
            let r = git
                .run(
                    OP,
                    cwd,
                    &["config", key.as_str(), value.as_str()],
                    GitOptions {
                        env: env.clone(),
                        ..Default::default()
                    },
                )
                .await;
            if r.is_err() {
                tracing::warn!(
                    "worktree base-ref configuration failed; using base-branch fallback"
                );
                break;
            }
        }
    }
    if let Some(g) = &guard {
        g.disarm();
    }
    Ok(created)
}

#[cfg(test)]
pub mod test_hooks {
    //! Lets a test stop a creation right after `git worktree add`, to cancel it there.
    use std::collections::HashSet;
    use std::sync::{LazyLock, Mutex};

    pub static PAUSE_AFTER_ADD: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
    /// Branches whose create reached the pause above (`git worktree add` done), so a test can
    /// wait for that before cancelling instead of racing a fixed timeout.
    pub static PAUSED_AFTER_ADD: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
    /// Free space a test stands in for the creation of a branch.
    pub static DISK_SPACE: LazyLock<Mutex<std::collections::HashMap<String, super::DiskSpace>>> =
        LazyLock::new(Default::default);

    /// Paths whose next unlock stops once (taken on use), so a test can cancel it there.
    pub static PAUSE_BEFORE_UNLOCK: LazyLock<Mutex<HashSet<std::path::PathBuf>>> =
        LazyLock::new(Default::default);

    pub async fn pause_before_unlock(path: &std::path::Path) {
        let paused = PAUSE_BEFORE_UNLOCK.lock().unwrap().remove(path);
        if paused {
            std::future::pending::<()>().await;
        }
    }

    /// Runs once before a reused branch is moved to its base, so a test can race it.
    #[allow(clippy::type_complexity)]
    pub static BEFORE_BRANCH_MOVE: LazyLock<
        Mutex<std::collections::HashMap<String, Box<dyn FnOnce() + Send>>>,
    > = LazyLock::new(Default::default);

    pub fn before_branch_move(branch: &str) {
        let hook = BEFORE_BRANCH_MOVE.lock().unwrap().remove(branch);
        if let Some(hook) = hook {
            hook();
        }
    }

    pub async fn pause_after_add(branch: Option<&str>) {
        let paused = branch.is_some_and(|b| PAUSE_AFTER_ADD.lock().unwrap().contains(b));
        if paused {
            if let Some(b) = branch {
                PAUSED_AFTER_ADD.lock().unwrap().insert(b.to_owned());
            }
            std::future::pending::<()>().await;
        }
    }
}
