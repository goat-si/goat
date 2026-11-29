//! `git worktree add` for a thread.
//!
//! Ported from v1 `GitVcsDriverCore.ts:3776-4345` (`createWorktree`), with the helpers it uses:
//! `resolveBranchBase` (`:3256-3286`), `resolveWorktreeBaseRemote` (`:4543-4581`),
//! `fetchWorktreeBase` / `fetchWorktreeBaseCommit` (`:4621-4725`), `worktreeCreationLock.ts`,
//! `gitBranchBaseKeys.ts`. The start-from-origin rule follows `ThreadLaunchService.ts:407-459`.
//!
//! Not ported (see `docs/PROVENANCE.md`): reusing an existing branch (`reuseExistingBranch`),
//! sparse-checkout excludes, Windows checkout settings, `core.worktree` pinning for submodule
//! git dirs, post-checkout hook replay, keeping a worktree whose post-checkout hook stalled, and the
//! background index refresh.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::directory::{WorktreesDirectoryStatus, resolve_available_worktrees_directory};
use super::git::{
    Git, GitCommandError, GitFailureReason, GitOptions, LineSink, NON_INTERACTIVE_ENV,
    WORKTREE_ADD_STALL, WORKTREE_BASE_FETCH_STALL,
};
use super::list::list_worktrees;
use super::names::{
    available_worktree_path, generated_worktree_name, is_same_worktree_path, refuse_option_like_ref,
};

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleOutcome {
    pub mode: SubmoduleMode,
    pub ok: bool,
    pub detail: Option<String>,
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
}

/// v1 `worktreeCreationReason` without a workspace-lease holder (`worktreeCreationLock.ts:9-12`).
fn creation_reason() -> String {
    format!("goat-create-{}", uuid::Uuid::new_v4())
}

/// v1 `branchBaseConfigKey` (`gitBranchBaseKeys.ts:2`). The key is shared with v1 on the same
/// repositories, so both read the same base.
pub fn branch_base_config_key(branch: &str) -> String {
    format!("branch.{branch}.t3-merge-base")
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

/// Remote names, longest first, so `a/b` beats `a` when matching `a/b/main`.
async fn remote_names(git: &Git, cwd: &Path) -> Result<Vec<String>, GitCommandError> {
    let out = git.lenient(OP, cwd, &["remote"]).await?;
    let mut names: Vec<String> = out
        .lines()
        .map(str::to_string)
        .filter(|n| !n.is_empty())
        .collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    Ok(names)
}

/// v1 `parseRemoteRefWithRemoteNames`: `origin/main` -> (origin, main).
fn parse_remote_ref(reference: &str, remotes: &[String]) -> Option<(String, String)> {
    remotes.iter().find_map(|r| {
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
        let primary = if remotes.iter().any(|r| r == "origin") {
            Some("origin".to_string())
        } else {
            remotes.last().cloned()
        };
        let Some(remote) = primary else {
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
        parse_remote_ref(rest, &remotes).map(|(_, branch)| BranchBase {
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
        None => parse_remote_ref(ref_name, &remotes),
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

/// `GitVcsDriverCore.ts:4621-4725`: fetch the base branch from its remote. `Ok(None)` when the
/// remote has no such branch (a stale tracking ref is never used); any other fetch failure, such
/// as no network, is an error. A stalled fetch is retried once; another fetch winning the
/// tracking-ref lock is retried once.
pub async fn fetch_worktree_base_commit(
    git: &Git,
    cwd: &Path,
    remote: &RemoteBranch,
    on_line: Option<LineSink<'_>>,
) -> Result<Option<FetchedBase>, GitCommandError> {
    let RemoteBranch {
        remote_name,
        branch_name,
    } = remote;
    let refspec = format!("+refs/heads/{branch_name}:refs/remotes/{remote_name}/{branch_name}");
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
                stall: Some(WORKTREE_BASE_FETCH_STALL),
                on_line,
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
            if let Some(sink) = on_line {
                sink(&format!("{} Retrying once.", e.detail));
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
        let missing = format!("fatal: couldn't find remote ref refs/heads/{branch_name}");
        if result.stderr.lines().any(|l| l.trim_end() == missing) {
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

/// Creates the worktree. The new worktree stays locked by git (`--lock --reason goat-create-…`)
/// until [`release_worktree`], so a concurrent `git worktree prune` or cleanup never removes it
/// while GOAT prepares it. On failure the lock is released; a checkout git already registered is
/// kept and named in the error.
pub async fn create_worktree(
    git: &Git,
    input: &CreateWorktreeInput,
    log: LineSink<'_>,
) -> Result<CreatedWorktree, GitCommandError> {
    let cwd = input.cwd.as_path();
    refuse_option_like_ref(OP, cwd, Some(&input.ref_name))?;
    refuse_option_like_ref(OP, cwd, input.new_branch.as_deref())?;
    let target_branch = input.new_branch.as_deref().unwrap_or(&input.ref_name);
    let (path, directory) = match &input.path {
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
            let base = status.directory.join(&repo_name).join(name);
            let path = available_worktree_path(&base).map_err(|e| {
                GitCommandError::new(
                    OP,
                    cwd,
                    GitFailureReason::Spawn,
                    format!("Could not inspect the worktree destination: {e}"),
                )
            })?;
            (path, Some(status))
        }
    };
    let path_str = path.to_string_lossy().into_owned();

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
    let base = match (&input.new_branch, &input.base_ref_name) {
        (Some(_), Some(b)) => resolve_branch_base(git, cwd, b).await?,
        _ => None,
    };

    let mut args: Vec<String> = vec!["-c".into(), format!("checkout.workers={workers}")];
    if input.new_branch.is_some() {
        args.extend(["-c".into(), "branch.autoSetupMerge=false".into()]);
    }
    args.extend(["worktree".into(), "add".into()]);
    if lock_on_add {
        args.extend(["--lock".into(), "--reason".into(), lock_reason.clone()]);
    }
    if let Some(b) = &input.new_branch {
        args.extend(["-b".into(), b.clone()]);
    }
    args.extend(["--".into(), path_str.clone(), input.ref_name.clone()]);
    let mut env = vec![("GIT_PROGRESS_DELAY".to_string(), "0".to_string())];
    if input.skip_setup_hook {
        env.push(("GOAT_WORKTREE_SETUP".into(), "0".into()));
    }
    let created = CreatedWorktree {
        path: path.clone(),
        branch: input.new_branch.clone(),
        directory,
        lock_reason: Some(lock_reason.clone()),
        submodules: None,
    };
    let added = async {
        git.run(
            OP,
            cwd,
            &args,
            GitOptions {
                env,
                stall: Some(WORKTREE_ADD_STALL),
                on_line: Some(log),
                fallback_detail: Some("git worktree add failed"),
                ..Default::default()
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
        if let Some(branch) = &input.new_branch {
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
        release_worktree(git, cwd, &created).await;
        if error.stderr_mentions_existing_branch() {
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

    let submodules = if path.join(".gitmodules").exists() {
        let mode = input
            .submodules
            .unwrap_or_else(|| project_file_submodules(&path));
        Some(update_submodules(git, &path, mode, log).await)
    } else {
        None
    };

    if let (Some(branch), Some(base)) = (&input.new_branch, &base) {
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

    Ok(CreatedWorktree {
        submodules,
        ..created
    })
}

impl GitCommandError {
    fn stderr_mentions_existing_branch(&self) -> bool {
        self.detail.contains("already exists") && self.detail.contains("branch")
    }
}

/// `GitVcsDriverCore.ts:4198-4315`: `worktree add` leaves submodules empty, which can omit a
/// project's skills, tools or source. A failure is reported, not fatal.
async fn update_submodules(
    git: &Git,
    worktree: &Path,
    mode: SubmoduleMode,
    log: LineSink<'_>,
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
        git.run(
            OP,
            worktree,
            &args,
            GitOptions {
                env: vec![("LANGUAGE".into(), "C".into())],
                stall: Some(WORKTREE_ADD_STALL),
                on_line: Some(log),
                fallback_detail: Some("git submodule update failed"),
                ..Default::default()
            },
        )
        .await
    };
    match run.await {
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

async fn registered_with(git: &Git, cwd: &Path, path: &Path, reason: &str) -> bool {
    let physical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Ok(records) = list_worktrees(git, OP, cwd).await else {
        return false;
    };
    records.iter().any(|r| {
        r.locked.as_deref() == Some(reason)
            && (is_same_worktree_path(&r.path.to_string_lossy(), &path.to_string_lossy())
                || is_same_worktree_path(&r.path.to_string_lossy(), &physical.to_string_lossy()))
    })
}

/// Unlocks the worktree GOAT created, when its lock is still GOAT's (v1 `release`,
/// `GitVcsDriverCore.ts:3946-3980`). Best effort: a failure is logged.
pub async fn release_worktree(git: &Git, cwd: &Path, created: &CreatedWorktree) {
    let Some(reason) = &created.lock_reason else {
        return;
    };
    if !registered_with(git, cwd, &created.path, reason).await {
        return;
    }
    let path = created.path.to_string_lossy().into_owned();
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
