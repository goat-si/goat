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
//! whose post-checkout hook stalled, the background index refresh, the submodule clone-recovery
//! retry and workspace leases (GOAT 2 re-checks the branch state instead).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::attach::outside_managed_note;
use super::directory::{
    WorktreesDirectoryStatus, cache_scratch_root, ensure_unindexed, is_managed_worktree_path,
    managed_worktrees_directories, resolve_available_worktrees_directory,
    resolve_worktree_scratch_dir,
};
use super::git::{
    Git, GitCommandError, GitFailureReason, GitOptions, LineSink, NON_INTERACTIVE_ENV,
    WORKTREE_ADD_STALL, WORKTREE_BASE_FETCH_STALL,
};
use super::include::{IncludeReport, copy_worktree_include};
use super::list::{WorktreeRecord, list_worktrees};
use super::names::{
    available_worktree_path, generated_worktree_name, is_same_worktree_path, refuse_option_like_ref,
};
use super::space::{DiskSpace, SpaceLevel};
use super::symlinks::{SymlinkDirectoriesReport, apply_project_symlink_directories};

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
    /// The base recorded for the new branch (`branch.<b>.t3-merge-base`).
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
        let live = ACTIVE_LOCKS.lock().unwrap().contains(reason);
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

/// v1 `branchBaseConfigKey` (`gitBranchBaseKeys.ts:2`). The key is shared with v1 on the same
/// repositories, so both read the same base.
pub fn branch_base_config_key(branch: &str) -> String {
    format!("branch.{branch}.t3-merge-base")
}

/// v1 `uniqueCommitsProblem` (`existingBranchConflict.ts:1-3`).
pub fn unique_commits_problem(count: u64, base_ref: &str) -> String {
    format!(
        "has {count} commit{} that {base_ref} does not",
        if count == 1 { "" } else { "s" }
    )
}

/// v1 `existingBranchConflictDetail` (`existingBranchConflict.ts:6-24`).
pub fn existing_branch_conflict_detail(
    branch: &str,
    problem: &str,
    worktree_path: Option<&str>,
    suggested_path: &str,
) -> String {
    let workspace = serde_json::json!({
        "type": "existing_worktree",
        "worktreePath": worktree_path.unwrap_or(suggested_path),
        "branch": branch,
    });
    let relaunch = format!(
        "relaunch with workspaceStrategy (workspace for ssh.thread_launch through goat_call) {workspace}"
    );
    let resume = match worktree_path {
        None => format!(
            "To continue it, run git worktree add \"{suggested_path}\" {branch}, then {relaunch}."
        ),
        Some(_) => format!("To continue in that worktree, {relaunch}."),
    };
    format!(
        "Branch {branch} already exists and {problem}, so GOAT will not reuse or reset it. {resume} To start fresh, launch with a different branch name."
    )
}

pub struct RepositoryPaths {
    pub worktree_root: PathBuf,
    pub git_common_dir: PathBuf,
}

pub async fn repository_paths(git: &Git, cwd: &Path) -> Result<RepositoryPaths, GitCommandError> {
    let out = git
        .stdout(
            OP,
            cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
            ],
        )
        .await?;
    let mut lines = out.lines();
    let root = lines.next().unwrap_or_default();
    let common = lines.next().unwrap_or_default();
    Ok(RepositoryPaths {
        worktree_root: PathBuf::from(root),
        git_common_dir: PathBuf::from(common),
    })
}

/// Remote names in git's order (`git remote`).
async fn remote_names(git: &Git, cwd: &Path) -> Result<Vec<String>, GitCommandError> {
    let out = git.lenient(OP, cwd, &["remote"]).await?;
    Ok(out
        .lines()
        .map(str::to_string)
        .filter(|n| !n.is_empty())
        .collect())
}

/// Longest first, so `a/b` beats `a` when matching `a/b/main` (v1 sorts before parsing).
fn longest_first(remotes: &[String]) -> Vec<String> {
    let mut sorted = remotes.to_vec();
    sorted.sort_by_key(|n| std::cmp::Reverse(n.len()));
    sorted
}

/// v1 `findPrimaryRemoteName` (`GitVcsDriverCore.ts:1056-1063`): `origin` when it exists, else
/// the first remote git lists.
pub fn primary_remote(remotes: &[String]) -> Option<String> {
    if remotes.iter().any(|r| r == "origin") {
        Some("origin".into())
    } else {
        remotes.first().cloned()
    }
}

/// v1 `parseRemoteRefWithRemoteNames`: `origin/main` -> (origin, main), remotes longest first.
fn parse_remote_ref(reference: &str, longest_first: &[String]) -> Option<(String, String)> {
    longest_first.iter().find_map(|r| {
        reference
            .strip_prefix(r.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|b| !b.is_empty())
            .map(|b| (r.clone(), b.to_string()))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchBase {
    pub base_ref: String,
    pub branch_name: String,
}

/// `GitVcsDriverCore.ts:3256-3286`.
pub async fn resolve_branch_base(
    git: &Git,
    cwd: &Path,
    ref_name: &str,
) -> Result<Option<BranchBase>, GitCommandError> {
    let full = git
        .lenient(
            OP,
            cwd,
            &[
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--end-of-options",
                ref_name,
            ],
        )
        .await?;
    let remotes = remote_names(git, cwd).await?;
    if full.is_empty() {
        let Some(remote) = primary_remote(&remotes) else {
            return Ok(None);
        };
        let tracking = format!("refs/remotes/{remote}/{ref_name}");
        let exists = !git
            .lenient(OP, cwd, &["rev-parse", "--verify", "--quiet", &tracking])
            .await?
            .is_empty();
        return Ok(exists.then(|| BranchBase {
            base_ref: tracking,
            branch_name: ref_name.to_string(),
        }));
    }
    if let Some(branch) = full.strip_prefix("refs/heads/") {
        return Ok(Some(BranchBase {
            base_ref: full.clone(),
            branch_name: branch.to_string(),
        }));
    }
    let Some(rest) = full.strip_prefix("refs/remotes/") else {
        return Ok(None);
    };
    Ok(
        parse_remote_ref(rest, &longest_first(&remotes)).map(|(_, branch)| BranchBase {
            base_ref: full.clone(),
            branch_name: branch,
        }),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteBranch {
    pub remote_name: String,
    pub branch_name: String,
}

/// `GitVcsDriverCore.ts:4543-4581`: the remote branch a base ref follows — its upstream when it
/// is a local branch with one, `<remote>/<branch>` when it names a remote ref, else
/// `origin/<ref>`; `None` when that remote is not configured.
pub async fn resolve_worktree_base_remote(
    git: &Git,
    cwd: &Path,
    ref_name: &str,
) -> Result<Option<RemoteBranch>, GitCommandError> {
    let ref_name = ref_name.strip_prefix("refs/heads/").unwrap_or(ref_name);
    let remotes = remote_names(git, cwd).await?;
    let local_ref = format!("refs/heads/{ref_name}");
    let listing = git
        .stdout(
            OP,
            cwd,
            &[
                "for-each-ref",
                "--format=%(refname)\t%(upstream:remotename)\t%(upstream:remoteref)",
                &local_ref,
            ],
        )
        .await?;
    let local = listing
        .lines()
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|parts| parts.first() == Some(&local_ref.as_str()));
    let target = match local {
        Some(parts) => {
            let remote = parts.get(1).copied().unwrap_or_default();
            let merge = parts.get(2).copied().unwrap_or_default();
            // A remote of "." tracks another local branch; it is not a remote.
            match merge.strip_prefix("refs/heads/") {
                Some(b) if remotes.iter().any(|r| r == remote) => {
                    Some((remote.to_string(), b.to_string()))
                }
                _ => None,
            }
        }
        None => parse_remote_ref(ref_name, &longest_first(&remotes)),
    };
    let (remote_name, branch_name) = target.unwrap_or(("origin".into(), ref_name.to_string()));
    if branch_name.starts_with('-') || !is_plain_branch_name(&branch_name) {
        return Ok(None);
    }
    // v1 `servedRemoteBranch` (`primaryDefaultBranch.ts:29-33`).
    Ok(
        (remotes.contains(&remote_name) && branch_name != "HEAD").then_some(RemoteBranch {
            remote_name,
            branch_name,
        }),
    )
}

/// v1's refusal of `[\x00-\x20\x7f~^:?*[\]\\]|\.\.|@\{` (`GitVcsDriverCore.ts:4579`).
fn is_plain_branch_name(name: &str) -> bool {
    !name.contains("..")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|c| (c as u32) <= 0x20 || c == '\x7f' || "~^:?*[]\\".contains(c))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedBase {
    pub commit_sha: String,
    /// `<remote>/<branch>`.
    pub remote_ref_name: String,
}

/// `removeStaleTemporaryPacks` (`GitVcsDriverCore.ts:4588-4613`): the temporary packs a killed
/// fetch leaves in objects/pack, untouched for a whole stall window. Best effort.
pub async fn remove_stale_temporary_packs(git: &Git, cwd: &Path, untouched_for: Duration) -> usize {
    let Ok(dir) = git
        .stdout(OP, cwd, &["rev-parse", "--git-path", "objects/pack"])
        .await
    else {
        return 0;
    };
    let dir = cwd.join(dir);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("tmp_pack_") && !name.starts_with("tmp_idx_") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= untouched_for);
        if old && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// `GitVcsDriverCore.ts:4621-4725`: fetch the base branch from its remote. `Ok(None)` when the
/// remote has no such branch (a stale tracking ref is never used); any other fetch failure, such
/// as no network, is an error. A stalled fetch is retried once after the packs it abandoned are
/// cleared; another fetch winning the tracking-ref lock is retried once.
pub async fn fetch_worktree_base_commit(
    git: &Git,
    cwd: &Path,
    remote: &RemoteBranch,
    on_line: Option<LineSink<'_>>,
) -> Result<Option<FetchedBase>, GitCommandError> {
    fetch_with_stall(git, cwd, remote, on_line, WORKTREE_BASE_FETCH_STALL).await
}

pub async fn fetch_with_stall(
    git: &Git,
    cwd: &Path,
    remote: &RemoteBranch,
    on_line: Option<LineSink<'_>>,
    stall: Duration,
) -> Result<Option<FetchedBase>, GitCommandError> {
    let RemoteBranch {
        remote_name,
        branch_name,
    } = remote;
    let refspec = format!("+refs/heads/{branch_name}:refs/remotes/{remote_name}/{branch_name}");
    // Looked for in git's raw stderr: redaction may mask the branch name (`feature/token-x`).
    let missing = format!("fatal: couldn't find remote ref refs/heads/{branch_name}");
    let args = [
        "fetch",
        "--progress",
        "--no-tags",
        "--",
        remote_name.as_str(),
        refspec.as_str(),
    ];
    let once = || {
        git.run(
            "worktree.fetchBase",
            cwd,
            &args,
            GitOptions {
                env: NON_INTERACTIVE_ENV
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
                allow_non_zero_exit: true,
                stall: Some(stall),
                on_line,
                stderr_watch: Some(&missing),
                ..Default::default()
            },
        )
    };
    let run = || async {
        let first = once().await?;
        if !first.success() && is_ref_lock_failure(&first.stderr) {
            return once().await;
        }
        Ok(first)
    };
    let result = match run().await {
        Err(e) if e.reason == GitFailureReason::Stalled => {
            let removed = remove_stale_temporary_packs(git, cwd, stall).await;
            tracing::warn!(cwd = %cwd.display(), removed, "worktree base fetch stalled; retrying once");
            if let Some(sink) = on_line {
                let packs = match removed {
                    0 => String::new(),
                    1 => " after removing 1 abandoned temporary pack file".into(),
                    n => format!(" after removing {n} abandoned temporary pack files"),
                };
                sink(&format!("{} Retrying once{packs}.", e.detail));
            }
            run().await.map_err(|mut retry| {
                if retry.reason == GitFailureReason::Stalled {
                    retry.detail = format!(
                        "{} It had already stalled once and was retried.",
                        retry.detail
                    );
                }
                retry
            })?
        }
        other => other?,
    };
    if !result.success() {
        if result.stderr_watch_seen {
            return Ok(None);
        }
        let detail = super::git::stderr_summary(&result.stderr)
            .unwrap_or_else(|| format!("git fetch {remote_name} failed"));
        return Err(GitCommandError {
            operation: "worktree.fetchBase",
            command: format!("git {}", args.join(" ")),
            cwd: cwd.to_path_buf(),
            detail,
            reason: GitFailureReason::NonZeroExit,
            exit_code: result.exit_code,
        });
    }
    let remote_ref_name = format!("{remote_name}/{branch_name}");
    let sha = git
        .lenient(
            OP,
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/remotes/{remote_ref_name}^{{commit}}"),
            ],
        )
        .await?;
    Ok((!sha.is_empty()).then_some(FetchedBase {
        commit_sha: sha,
        remote_ref_name,
    }))
}

fn is_ref_lock_failure(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("cannot lock ref") || s.contains("unable to update local ref")
}

async fn config_value(git: &Git, cwd: &Path, key: &str) -> Result<Option<String>, GitCommandError> {
    let v = git.lenient(OP, cwd, &["config", "--get", key]).await?;
    Ok((!v.is_empty()).then_some(v))
}

/// v1 `readBranchTip` (`GitVcsDriverCore.ts:3621-3627`).
pub async fn read_branch_tip(
    git: &Git,
    cwd: &Path,
    branch: &str,
) -> Result<Option<String>, GitCommandError> {
    let tip = git
        .lenient(
            OP,
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}^{{commit}}"),
            ],
        )
        .await?;
    Ok((!tip.is_empty()).then_some(tip))
}

/// What an existing branch holds (v1 `inspectExistingBranch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchState {
    pub tip: String,
    pub base_sha: String,
    /// Commits on the branch its base lacks.
    pub unique_commits: u64,
    pub worktree_path: Option<PathBuf>,
    pub dirty: bool,
}

/// `inspectExistingBranch` (`GitVcsDriverCore.ts:3629-3703`): `None` when the branch does not
/// exist. A creation lock left by a preparing process that is gone is recovered (unlocked); one
/// still held, or one GOAT cannot place, refuses.
pub async fn inspect_existing_branch(
    git: &Git,
    cwd: &Path,
    branch: &str,
    base_ref: &str,
) -> Result<Option<BranchState>, GitCommandError> {
    let Some(tip) = read_branch_tip(git, cwd, branch).await? else {
        return Ok(None);
    };
    let base_sha = git
        .stdout(
            OP,
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base_ref}^{{commit}}"),
            ],
        )
        .await?;
    // A record whose folder is gone still claims the branch until pruned.
    super::admin::run(
        git,
        OP,
        cwd,
        &["worktree", "prune"],
        || GitOptions {
            timeout: Some(Duration::from_secs(15)),
            ..Default::default()
        },
        || async { true },
    )
    .await?;
    let find = |records: Vec<WorktreeRecord>| {
        records
            .into_iter()
            .find(|r| r.branch.as_deref() == Some(branch))
    };
    let checkout = find(list_worktrees(git, OP, cwd).await?);
    if let Some(record) = &checkout
        && let Some(reason) = record.locked.as_deref()
        && let Some(holder) = creation_holder(reason)
    {
        let mut recovered = false;
        if holder == HolderState::Dead {
            let current = list_worktrees(git, OP, cwd).await?.into_iter().find(|r| {
                is_same_worktree_path(&r.path.to_string_lossy(), &record.path.to_string_lossy())
            });
            if current.as_ref().and_then(|c| c.locked.as_deref()) == Some(reason)
                && current.as_ref().and_then(|c| c.branch.as_deref()) == Some(branch)
            {
                let path = record.path.to_string_lossy().into_owned();
                git.run(
                    OP,
                    cwd,
                    &["worktree", "unlock", "--", &path],
                    GitOptions::default(),
                )
                .await?;
                recovered = true;
            }
        }
        if !recovered {
            let recovery = if holder == HolderState::Live {
                "It is still being prepared.".to_string()
            } else {
                "GOAT cannot tell if it is still being prepared. After confirming no GOAT setup is using it, run git worktree unlock -- \"<checkout path>\" from the project, then retry.".to_string()
            };
            return Err(GitCommandError {
                operation: OP,
                command: "git worktree list".into(),
                cwd: cwd.to_path_buf(),
                detail: format!(
                    "Branch {branch} has a reserved checkout at {}. {recovery}",
                    record.path.display()
                ),
                reason: GitFailureReason::BranchAlreadyExists,
                exit_code: None,
            });
        }
    }
    let worktree_path = checkout.map(|r| r.path);
    let unique_commits = git
        .stdout(
            OP,
            cwd,
            &[
                "rev-list",
                "--count",
                "--end-of-options",
                &format!("{base_sha}..{tip}"),
            ],
        )
        .await?
        .parse::<u64>()
        .unwrap_or(u64::MAX);
    let dirty = match &worktree_path {
        Some(p) => !git
            .stdout(
                OP,
                p,
                &[
                    "-c",
                    "status.showUntrackedFiles=normal",
                    "status",
                    "--porcelain",
                ],
            )
            .await?
            .is_empty(),
        None => false,
    };
    Ok(Some(BranchState {
        tip,
        base_sha,
        unique_commits,
        worktree_path,
        dirty,
    }))
}

/// The free space where the worktree goes (a test can stand in a value for a branch).
fn disk_space_for(path: &Path, branch: Option<&str>) -> Option<DiskSpace> {
    #[cfg(test)]
    if let Some(b) = branch
        && let Some(space) = test_hooks::DISK_SPACE.lock().unwrap().get(b)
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
/// worktree to its caller (v1's interruption-safe `release`, `GitVcsDriverCore.ts:3969-3980,4142-4188`).
struct LockGuard {
    git: Git,
    cwd: PathBuf,
    path: PathBuf,
    reason: String,
    armed: bool,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        ACTIVE_LOCKS.lock().unwrap().remove(&self.reason);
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
    let mut guard: Option<LockGuard> = None;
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
        if let Some(dir) = &pinned_hooks_dir {
            // The verified hooks directory, not the new checkout's copy of a relative path.
            args.extend([
                "-c".into(),
                format!("core.hooksPath={}", dir.to_string_lossy()),
            ]);
        }
        args.extend(["worktree".into(), "add".into()]);
        if lock_on_add {
            args.extend(["--lock".into(), "--reason".into(), lock_reason.clone()]);
        }
        if creates_branch {
            args.extend(["-b".into(), new_branch.unwrap().to_string()]);
        }
        let start = if existing == Some(ExistingBranch::Added) {
            new_branch.unwrap().to_string()
        } else {
            input.ref_name.clone()
        };
        args.extend(["--".into(), path_str.clone(), start]);
        let mut env = vec![("GIT_PROGRESS_DELAY".to_string(), "0".to_string())];
        if input.skip_setup_hook {
            env.push(("GOAT_WORKTREE_SETUP".into(), "0".into()));
        }
        ACTIVE_LOCKS.lock().unwrap().insert(lock_reason.clone());
        let mut lock_guard = LockGuard {
            git: git.clone(),
            cwd: cwd.to_path_buf(),
            path: path.clone(),
            reason: lock_reason.clone(),
            armed: true,
        };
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
            if creates_branch {
                let branch = new_branch.unwrap();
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
            ACTIVE_LOCKS.lock().unwrap().remove(&lock_reason);
            lock_guard.armed = false;
            if error.detail.contains("already exists") && error.detail.contains("branch") {
                error.reason = GitFailureReason::BranchAlreadyExists;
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
                if let Some(g) = guard.as_mut() {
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
                } else if let Some(g) = guard.as_mut() {
                    ACTIVE_LOCKS.lock().unwrap().remove(&g.reason);
                    g.armed = false;
                }
                return Err(error);
            }
        }
    }

    if path.join(".gitmodules").exists() {
        let mode = input
            .submodules
            .unwrap_or_else(|| project_file_submodules(&path));
        created.submodules = Some(update_submodules(git, &path, mode, log, cancel).await);
    }

    if existing != Some(ExistingBranch::Reused) {
        if let Some(report) = apply_project_symlink_directories(cwd, &path) {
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
        match copy_worktree_include(git, cwd, &path).await {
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
                format!("branch.{branch}.t3-merge-base-ref"),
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
    if let Some(g) = guard.as_mut() {
        g.armed = false;
    }
    Ok(created)
}

/// For a Retry that continues a recorded checkout: finishes its submodule update when an earlier
/// attempt left a submodule not checked out (stopped during the update, or the update failed).
/// `requested` is the launch's choice (`None`: the project's file, else recursive). Returns
/// what the update did, or `None` when nothing was left to do. Same rules as at creation: no time
/// limit, a stop kills it.
pub async fn finish_submodules(
    git: &Git,
    worktree: &Path,
    requested: Option<SubmoduleMode>,
    log: LineSink<'_>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Option<SubmoduleOutcome> {
    if !worktree.join(".gitmodules").exists() {
        return None;
    }
    let mode = requested.unwrap_or_else(|| project_file_submodules(worktree));
    if mode == SubmoduleMode::None {
        return None;
    }
    let mut args = vec!["submodule", "status"];
    if mode == SubmoduleMode::Recursive {
        args.push("--recursive");
    }
    // '-' not initialized, '+' not at the recorded commit, 'U' conflicted. When status cannot
    // tell, update anyway: the update is idempotent.
    let pending = match git.run(OP, worktree, &args, GitOptions::default()).await {
        Ok(status) => status
            .stdout
            .lines()
            .any(|line| matches!(line.as_bytes().first(), Some(b'-' | b'+' | b'U'))),
        Err(_) => true,
    };
    if !pending {
        return None;
    }
    log("Finishing the submodule update an earlier attempt left undone.");
    Some(update_submodules(git, worktree, mode, log, cancel).await)
}

/// `GitVcsDriverCore.ts:4198-4315`: `worktree add` leaves submodules empty, which can omit a
/// project's skills, tools or source. Bounded by [`WORKTREE_ADD_STALL`] (no total cap while
/// progress continues) and [`NON_INTERACTIVE_ENV`] so private/hung `.gitmodules` never pop OS
/// credential prompts or wedge worktree preparation. A failure is reported, not fatal. A stop
/// (`cancel` set) ends it at once: the run is dropped, which kills git's process group.
async fn update_submodules(
    git: &Git,
    worktree: &Path,
    mode: SubmoduleMode,
    log: LineSink<'_>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> SubmoduleOutcome {
    if mode == SubmoduleMode::None {
        return SubmoduleOutcome {
            mode,
            ok: true,
            detail: None,
        };
    }
    let run = async {
        git.run(OP, worktree, &["submodule", "init"], GitOptions::default())
            .await?;
        let mut args = vec!["submodule", "update", "--init", "--progress"];
        if mode == SubmoduleMode::Recursive {
            args.push("--recursive");
        }
        git.run(OP, worktree, &args, submodule_update_options(log))
            .await
    };
    let stopped = async move {
        match cancel {
            // A dropped sender cannot stop it any more.
            Some(mut c) => {
                if c.wait_for(|stop| *stop).await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            None => std::future::pending().await,
        }
    };
    let result = tokio::select! {
        biased;
        () = stopped => {
            log("Submodule update stopped.");
            return SubmoduleOutcome {
                mode,
                ok: false,
                detail: Some("Submodule update stopped.".into()),
            };
        }
        result = run => result,
    };
    match result {
        Ok(_) => SubmoduleOutcome {
            mode,
            ok: true,
            detail: None,
        },
        Err(e) => {
            tracing::warn!(path = %worktree.display(), "worktree submodule checkout failed; submodules may be incomplete");
            SubmoduleOutcome {
                mode,
                ok: false,
                detail: Some(e.detail),
            }
        }
    }
}

pub fn submodule_update_options(log: LineSink<'_>) -> GitOptions<'_> {
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    env.push(("LANGUAGE".into(), "C".into()));
    GitOptions {
        env,
        stall: Some(WORKTREE_ADD_STALL),
        on_line: Some(log),
        fallback_detail: Some("git submodule update failed"),
        ..Default::default()
    }
}

async fn registered_with(git: &Git, cwd: &Path, path: &Path, reason: &str) -> bool {
    let physical = real(path);
    let Ok(records) = list_worktrees(git, OP, cwd).await else {
        return false;
    };
    records.iter().any(|r| {
        r.locked.as_deref() == Some(reason)
            && (is_same_worktree_path(&r.path.to_string_lossy(), &path.to_string_lossy())
                || is_same_worktree_path(&r.path.to_string_lossy(), &physical.to_string_lossy()))
    })
}

async fn unlock_if_ours(git: &Git, cwd: &Path, path: &Path, reason: &str) {
    #[cfg(test)]
    test_hooks::pause_before_unlock(path).await;
    if !registered_with(git, cwd, path, reason).await {
        return;
    }
    let path = path.to_string_lossy().into_owned();
    if let Err(e) = git
        .run(
            OP,
            cwd,
            &["worktree", "unlock", "--", &path],
            GitOptions::default(),
        )
        .await
    {
        tracing::warn!(worktree = %path, error = %e, "could not unlock the created worktree");
    }
}

/// Unlocks the worktree GOAT created, when its lock is still GOAT's (v1 `release`,
/// `GitVcsDriverCore.ts:3969-3980`). Best effort: a failure is logged.
pub async fn release_worktree(git: &Git, cwd: &Path, created: &CreatedWorktree) {
    let Some(reason) = &created.lock_reason else {
        return;
    };
    // Armed until the unlock finished, so a cancelled release still unlocks.
    let mut guard = LockGuard {
        git: git.clone(),
        cwd: cwd.to_path_buf(),
        path: created.path.clone(),
        reason: reason.clone(),
        armed: true,
    };
    unlock_if_ours(git, cwd, &created.path, reason).await;
    ACTIVE_LOCKS.lock().unwrap().remove(reason);
    guard.armed = false;
}

/// Fail-closed SHA-256 verification for a repository hook before worktree setup uses it.
pub fn verify_worktree_hook_digest(
    hook_path: &Path,
    expected_sha256: &str,
) -> Result<String, super::setup_script::ScriptDigestError> {
    super::setup_script::verify_hook_file_digest(hook_path, expected_sha256)
}

/// The `post-checkout` hook name GOAT verifies before `git worktree add` runs it.
pub const POST_CHECKOUT_HOOK: &str = "post-checkout";

/// The `post-checkout` hook `git worktree add` would run in a repository, and the repository
/// root its approval is keyed by (`hook:post-checkout` under that root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostCheckoutHook {
    pub path: PathBuf,
    pub repo_root: PathBuf,
}

/// The hooks directory git uses for `cwd` (`core.hooksPath`, else `<git-common-dir>/hooks`),
/// whether `core.hooksPath` was relative, and the repository root approvals are keyed by.
async fn resolve_hooks_dir(
    git: &Git,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<(PathBuf, bool, PathBuf), GitCommandError> {
    let repo = repository_paths(git, cwd).await?;
    let (dir, relative) = match config_value(git, cwd, "core.hooksPath").await? {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
                home.map(|h| h.join(rest))
                    .unwrap_or_else(|| PathBuf::from(trimmed))
            } else {
                PathBuf::from(trimmed)
            };
            if expanded.is_absolute() {
                (expanded, false)
            } else {
                (repo.worktree_root.join(expanded), true)
            }
        }
        _ => (repo.git_common_dir.join("hooks"), false),
    };
    Ok((dir, relative, repo.worktree_root))
}

/// The executable `post-checkout` hook in `hooks_dir`, or `None` when git would not run one.
fn inspect_post_checkout_hook(
    cwd: &Path,
    hooks_dir: &Path,
    repo_root: PathBuf,
) -> Result<Option<PostCheckoutHook>, GitCommandError> {
    let hook_path = hooks_dir.join(POST_CHECKOUT_HOOK);
    let refused = |detail: String| {
        GitCommandError::new(
            OP,
            cwd,
            GitFailureReason::InvalidInput,
            format!("Worktree post-checkout hook refused by SHA-256 verification gate: {detail}"),
        )
    };
    match std::fs::symlink_metadata(&hook_path) {
        Ok(_) => {}
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(err) => {
            return Err(refused(format!(
                "could not inspect {}: {err}",
                hook_path.display()
            )));
        }
    }
    let meta = std::fs::metadata(&hook_path)
        .map_err(|err| refused(format!("could not read {}: {err}", hook_path.display())))?;
    if !meta.is_file() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Ok(None);
        }
    }
    Ok(Some(PostCheckoutHook {
        path: hook_path,
        repo_root,
    }))
}

/// Resolves the repository's effective `post-checkout` hook (respecting `core.hooksPath` when
/// configured, otherwise `<git-common-dir>/hooks/post-checkout`) as seen from `cwd`. `None` when
/// no executable hook file is there. A relative `core.hooksPath` resolves against `cwd`'s
/// checkout; [`create_worktree`] pins that directory for `git worktree add` so git runs this
/// file (and not the new checkout's) when it gates hooks.
pub async fn resolve_post_checkout_hook(
    git: &Git,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<Option<PostCheckoutHook>, GitCommandError> {
    let (dir, _, repo_root) = resolve_hooks_dir(git, cwd, home).await?;
    inspect_post_checkout_hook(cwd, &dir, repo_root)
}

/// The hook gate for `git worktree add` when [`CreateWorktreeInput::gate_post_checkout_hook`] is
/// set: fails closed via [`verify_worktree_hook_digest`] when an executable `post-checkout` hook
/// is present and unapproved or changed since its approval, with
/// [`GitFailureReason::HookApproval`] so a thread's preparation can offer the person the hook.
///
/// Returns the hooks directory to pin with `-c core.hooksPath=<dir>` when `core.hooksPath` is
/// relative: git resolves a relative path in the checkout it runs the hook in, which for
/// `worktree add` is the NEW checkout, so without the pin git could run a different file (or one
/// the source checkout does not have) than the one verified here.
///
/// What this guarantees: a hook whose bytes differ from the approved digest when GOAT checks it
/// (e.g. after a `git pull` or a branch switch) does not run. It does not pin the bytes against a
/// concurrent local writer, nor hash scripts the hook itself calls.
async fn verify_post_checkout_hook_before_add(
    git: &Git,
    input: &CreateWorktreeInput,
) -> Result<Option<PathBuf>, GitCommandError> {
    use super::setup_script::{ApprovedScriptDigests, ScriptDigestError, compute_file_sha256};

    if !input.gate_post_checkout_hook {
        return Ok(None);
    }
    let cwd = input.cwd.as_path();
    let refused = |reason: GitFailureReason, detail: String| {
        GitCommandError::new(
            OP,
            cwd,
            reason,
            format!("Worktree post-checkout hook refused by SHA-256 verification gate: {detail}"),
        )
    };
    let (dir, relative, repo_root) = resolve_hooks_dir(git, cwd, input.home.as_deref()).await?;
    let pin = relative.then(|| dir.clone());
    let Some(hook) = inspect_post_checkout_hook(cwd, &dir, repo_root)? else {
        return Ok(pin);
    };
    let data_dir = input.default_dir.parent().unwrap_or(&input.default_dir);
    let loaded = ApprovedScriptDigests::load_from_data_dir_optional(data_dir)
        .map_err(|err| refused(GitFailureReason::InvalidInput, err.to_string()))?;
    let expected = loaded
        .as_ref()
        .and_then(|store| store.expected_project_hook_digest(&hook.repo_root, POST_CHECKOUT_HOOK));
    let Some(expected) = expected else {
        let actual = compute_file_sha256(&hook.path).map_err(|err| {
            refused(
                GitFailureReason::InvalidInput,
                format!("could not hash {}: {err}", hook.path.display()),
            )
        })?;
        return Err(refused(
            GitFailureReason::HookApproval,
            format!(
                "hook \"{}\" (sha256:{actual}) is not approved for execution (review it and choose Approve & Run, or set {}=0)",
                hook.path.display(),
                super::setup_script::ENFORCE_WORKTREE_HOOK_DIGEST_ENV,
            ),
        ));
    };
    verify_worktree_hook_digest(&hook.path, expected).map_err(|err| {
        let reason = match err {
            ScriptDigestError::DigestMismatch { .. } => GitFailureReason::HookApproval,
            _ => GitFailureReason::InvalidInput,
        };
        refused(reason, err.to_string())
    })?;
    Ok(pin)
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
