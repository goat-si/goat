//! Branches, remotes and fetching the base commit for a new worktree.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use super::*;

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
pub(super) async fn remote_names(git: &Git, cwd: &Path) -> Result<Vec<String>, GitCommandError> {
    let out = git.lenient(OP, cwd, &["remote"]).await?;
    Ok(out
        .lines()
        .map(str::to_string)
        .filter(|n| !n.is_empty())
        .collect())
}

/// Longest first, so `a/b` beats `a` when matching `a/b/main` (v1 sorts before parsing).
pub(super) fn longest_first(remotes: &[String]) -> Vec<String> {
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
pub(super) fn parse_remote_ref(
    reference: &str,
    longest_first: &[String],
) -> Option<(String, String)> {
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
    let (remote_name, branch_name) = match target {
        Some(pair) => pair,
        None => {
            if looks_like_commit_oid(ref_name) {
                return Ok(None);
            }
            ("origin".into(), ref_name.to_string())
        }
    };
    if !is_safe_fetch_branch_name(&branch_name) {
        return Ok(None);
    }
    // v1 `servedRemoteBranch` (`primaryDefaultBranch.ts:29-33`).
    Ok((remotes.contains(&remote_name)).then_some(RemoteBranch {
        remote_name,
        branch_name,
    }))
}

/// Whether `name` is a full SHA-1 (40 hex) or SHA-256 (64 hex) commit OID.
pub fn looks_like_commit_oid(name: &str) -> bool {
    (name.len() == 40 || name.len() == 64) && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Strict branch-name allowlist for constructing fetch refspecs safely: rejects option flags,
/// force markers (`+`), refspec colons (`:`), wildcards (`*`), leading/trailing/empty path
/// segments, and `HEAD`.
pub fn is_safe_fetch_branch_name(name: &str) -> bool {
    !name.is_empty()
        && name != "HEAD"
        && !name.starts_with('-')
        && !name.starts_with('+')
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.contains("//")
        && is_plain_branch_name(name)
}

/// Classify a caller-supplied `base_ref` into a safe remote fetch target (never a raw refspec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SafeFetchTarget {
    /// A full 40- or 64-hex commit OID fetched from `remote_name`.
    CommitOid { remote_name: String, oid: String },
    /// A validated branch name fetched via explicit `+refs/heads/<b>:refs/remotes/<r>/<b>`.
    Branch {
        remote_name: String,
        branch_name: String,
        explicit_remote: bool,
    },
}

pub(crate) fn classify_fetch_target(base_ref: &str, remotes: &[String]) -> Option<SafeFetchTarget> {
    if base_ref.starts_with('-') || base_ref.starts_with('+') || base_ref.contains(':') {
        return None;
    }
    if looks_like_commit_oid(base_ref) {
        return primary_remote(remotes).map(|remote_name| SafeFetchTarget::CommitOid {
            remote_name,
            oid: base_ref.to_owned(),
        });
    }
    let longest = longest_first(remotes);
    if let Some(rest) = base_ref.strip_prefix("refs/remotes/") {
        let (remote_name, branch_name) = parse_remote_ref(rest, &longest)?;
        return is_safe_fetch_branch_name(&branch_name).then_some(SafeFetchTarget::Branch {
            remote_name,
            branch_name,
            explicit_remote: true,
        });
    }
    if let Some(branch_name) = base_ref.strip_prefix("refs/heads/") {
        return (is_safe_fetch_branch_name(branch_name))
            .then(|| primary_remote(remotes))
            .flatten()
            .map(|remote_name| SafeFetchTarget::Branch {
                remote_name,
                branch_name: branch_name.to_owned(),
                explicit_remote: false,
            });
    }
    if base_ref.starts_with("refs/") {
        return None;
    }
    if let Some((remote_name, branch_name)) = parse_remote_ref(base_ref, &longest) {
        return is_safe_fetch_branch_name(&branch_name).then_some(SafeFetchTarget::Branch {
            remote_name,
            branch_name,
            explicit_remote: true,
        });
    }
    if is_safe_fetch_branch_name(base_ref) {
        return primary_remote(remotes).map(|remote_name| SafeFetchTarget::Branch {
            remote_name,
            branch_name: base_ref.to_owned(),
            explicit_remote: false,
        });
    }
    None
}

/// Whether `reference` already resolves locally to a commit object.
pub async fn has_local_commit(
    git: &Git,
    cwd: &Path,
    reference: &str,
) -> Result<bool, GitCommandError> {
    let resolved = git
        .lenient(
            OP,
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
        )
        .await?;
    Ok(!resolved.is_empty())
}

/// Result of resolving (and if needed, auto-fetching) a worktree base ref before `git worktree add`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWorktreeBase {
    pub start_ref: String,
    pub base_ref_name: String,
    pub fetched: bool,
}

/// v1's refusal of `[\x00-\x20\x7f~^:?*[\]\\]|\.\.|@\{` (`GitVcsDriverCore.ts:4579`).
pub(super) fn is_plain_branch_name(name: &str) -> bool {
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

// Keep network waits independent of worktree add/remove. Owners and waiters
// retain the mutex, and the next lookup prunes keys with neither.
type FetchMutex = tokio::sync::Mutex<()>;
static FETCHES: LazyLock<Mutex<HashMap<PathBuf, Weak<FetchMutex>>>> =
    LazyLock::new(Default::default);

fn fetch_mutex(key: PathBuf) -> Arc<FetchMutex> {
    let mut active = FETCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    active.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = active.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(FetchMutex::new(()));
    active.insert(key, Arc::downgrade(&lock));
    lock
}

/// `GitVcsDriverCore.ts:4621-4725`: fetch the base branch from its remote. `Ok(None)` when the
/// remote has no such branch (a stale tracking ref is never used); any other fetch failure, such
/// as no network, is an error. A stalled fetch is retried once after the packs it abandoned are
/// cleared. External tracking-ref races get two brief retries across both attempts.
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
    let mutex = fetch_mutex(crate::worktree::admin::key(git, cwd).await?);
    let mut held = Arc::new(match mutex.clone().try_lock_owned() {
        Ok(guard) => guard,
        Err(_) => {
            if let Some(sink) = on_line {
                sink("Waiting for another worktree fetch in this repository.");
            }
            mutex.clone().lock_owned().await
        }
    });
    let mut backoff = [50, 100].into_iter();
    let mut stalled = false;
    let result = loop {
        let attempt = git
            .run(
                "worktree.fetchBase",
                cwd,
                &args,
                GitOptions {
                    env: NON_INTERACTIVE_ENV
                        .into_iter()
                        .chain([("LANGUAGE", "C")])
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                    allow_non_zero_exit: true,
                    stall: Some(stall),
                    on_line,
                    stderr_watch: Some(&missing),
                    hold_until_exit: Some(held.clone()),
                    ..Default::default()
                },
            )
            .await;
        match attempt {
            Ok(out)
                if !out.success() && !out.stderr_watch_seen && is_ref_lock_failure(&out.stderr) =>
            {
                let Some(ms) = backoff.next() else { break out };
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            Ok(out) => break out,
            Err(mut e) if e.reason == GitFailureReason::Stalled => {
                if stalled {
                    e.detail
                        .push_str(" It had already stalled once and was retried.");
                    return Err(e);
                }
                stalled = true;
                // The exit gate can still own the guard after a kill. Reacquire
                // before inspecting packs or starting another Git process.
                drop(held);
                held = Arc::new(mutex.clone().lock_owned().await);
                let removed = remove_stale_temporary_packs(git, cwd, stall).await;
                tracing::warn!(target: "goat2_host_worktree::worktree::create", cwd = %cwd.display(), removed, "worktree base fetch stalled; retrying once");
                if let Some(sink) = on_line {
                    let packs = match removed {
                        0 => String::new(),
                        1 => " after removing 1 abandoned temporary pack file".into(),
                        n => format!(" after removing {n} abandoned temporary pack files"),
                    };
                    sink(&format!("{} Retrying once{packs}.", e.detail));
                }
            }
            Err(e) => return Err(e),
        }
    };
    if !result.success() {
        if result.stderr_watch_seen {
            return Ok(None);
        }
        let detail = crate::worktree::git::stderr_summary(&result.stderr)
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

/// Total wall-clock ceiling for bounded auto-fetches so continuous progress cannot run forever.
const WORKTREE_BASE_FETCH_TOTAL: Duration = Duration::from_secs(300);

/// Run a bounded `git fetch` under the repository's fetch mutex with ref-lock and stall retries.
async fn run_bounded_fetch(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    on_line: Option<LineSink<'_>>,
    stall: Duration,
) -> Result<crate::worktree::git::GitOutput, GitCommandError> {
    let mutex = fetch_mutex(crate::worktree::admin::key(git, cwd).await?);
    let mut held = Arc::new(match mutex.clone().try_lock_owned() {
        Ok(guard) => guard,
        Err(_) => {
            if let Some(sink) = on_line {
                sink("Waiting for another worktree fetch in this repository.");
            }
            mutex.clone().lock_owned().await
        }
    });
    let mut backoff = [50, 100].into_iter();
    let mut stalled = false;
    loop {
        let attempt = git
            .run(
                "worktree.fetchBase",
                cwd,
                args,
                GitOptions {
                    env: NON_INTERACTIVE_ENV
                        .into_iter()
                        .chain([("LANGUAGE", "C")])
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                    allow_non_zero_exit: true,
                    stall: Some(stall),
                    timeout: Some(WORKTREE_BASE_FETCH_TOTAL),
                    on_line,
                    hold_until_exit: Some(held.clone()),
                    ..Default::default()
                },
            )
            .await;
        match attempt {
            Ok(out) if !out.success() && is_ref_lock_failure(&out.stderr) => {
                let Some(ms) = backoff.next() else {
                    return Ok(out);
                };
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            Ok(out) => return Ok(out),
            Err(mut e) if e.reason == GitFailureReason::Stalled => {
                if stalled {
                    e.detail
                        .push_str(" It had already stalled once and was retried.");
                    return Err(e);
                }
                stalled = true;
                drop(held);
                held = Arc::new(mutex.clone().lock_owned().await);
                let removed = remove_stale_temporary_packs(git, cwd, stall).await;
                tracing::warn!(target: "goat2_host_worktree::worktree::create", cwd = %cwd.display(), removed, "worktree base fetch stalled; retrying once");
                if let Some(sink) = on_line {
                    let packs = match removed {
                        0 => String::new(),
                        1 => " after removing 1 abandoned temporary pack file".into(),
                        n => format!(" after removing {n} abandoned temporary pack files"),
                    };
                    sink(&format!("{} Retrying once{packs}.", e.detail));
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// Ensure `base_ref` resolves to a local commit before `git worktree add`, performing a bounded
/// best-effort fetch from `origin` (or the ref's named / primary remote) when it is not yet local.
///
/// Only validated commit OIDs and safe branch names are fetched; caller-supplied refspecs (`:`,
/// `+`, `*`) are never forwarded to `git fetch`.
pub async fn ensure_worktree_base_commit(
    git: &Git,
    cwd: &Path,
    base_ref: &str,
    on_line: Option<LineSink<'_>>,
) -> Result<Option<ResolvedWorktreeBase>, GitCommandError> {
    refuse_option_like_ref(OP, cwd, Some(base_ref))?;
    if has_local_commit(git, cwd, base_ref).await? {
        return Ok(Some(ResolvedWorktreeBase {
            start_ref: base_ref.to_owned(),
            base_ref_name: base_ref.to_owned(),
            fetched: false,
        }));
    }
    let remotes = remote_names(git, cwd).await?;
    let Some(target) = classify_fetch_target(base_ref, &remotes) else {
        return Ok(None);
    };
    match target {
        SafeFetchTarget::Branch {
            remote_name,
            branch_name,
            explicit_remote,
        } => {
            if !explicit_remote {
                let tracking = format!("refs/remotes/{remote_name}/{branch_name}");
                if has_local_commit(git, cwd, &tracking).await? {
                    return Ok(Some(ResolvedWorktreeBase {
                        start_ref: tracking.clone(),
                        base_ref_name: tracking,
                        fetched: false,
                    }));
                }
            }
            if let Some(sink) = on_line {
                sink(&format!("Fetching {base_ref} from {remote_name}."));
            }
            let remote = RemoteBranch {
                remote_name,
                branch_name,
            };
            Ok(fetch_worktree_base_commit(git, cwd, &remote, on_line)
                .await?
                .map(|fetched| ResolvedWorktreeBase {
                    start_ref: fetched.commit_sha,
                    base_ref_name: format!("refs/remotes/{}", fetched.remote_ref_name),
                    fetched: true,
                }))
        }
        SafeFetchTarget::CommitOid { remote_name, oid } => {
            if let Some(sink) = on_line {
                sink(&format!("Fetching {oid} from {remote_name}."));
            }
            // Only a validated 40/64-char hex OID reaches git fetch here — never an arbitrary refspec.
            let direct = run_bounded_fetch(
                git,
                cwd,
                &[
                    "fetch",
                    "--progress",
                    "--no-tags",
                    "--",
                    remote_name.as_str(),
                    oid.as_str(),
                ],
                on_line,
                WORKTREE_BASE_FETCH_STALL,
            )
            .await?;
            if direct.success() && has_local_commit(git, cwd, &oid).await? {
                return Ok(Some(ResolvedWorktreeBase {
                    start_ref: oid.clone(),
                    base_ref_name: oid,
                    fetched: true,
                }));
            }
            // Fallback when the remote rejects direct SHA fetch (`allowAnySHA1InWant` off).
            if let Some(sink) = on_line {
                sink(&format!(
                    "Fetching updates from {remote_name} to resolve {oid}."
                ));
            }
            let fallback_args = [
                "fetch",
                "--progress",
                "--no-tags",
                "--",
                remote_name.as_str(),
            ];
            let fallback =
                run_bounded_fetch(git, cwd, &fallback_args, on_line, WORKTREE_BASE_FETCH_STALL)
                    .await?;
            if !fallback.success() {
                let detail = crate::worktree::git::stderr_summary(&fallback.stderr)
                    .unwrap_or_else(|| format!("git fetch {remote_name} failed"));
                return Err(GitCommandError {
                    operation: "worktree.fetchBase",
                    command: format!("git {}", fallback_args.join(" ")),
                    cwd: cwd.to_path_buf(),
                    detail,
                    reason: GitFailureReason::NonZeroExit,
                    exit_code: fallback.exit_code,
                });
            }
            if has_local_commit(git, cwd, &oid).await? {
                return Ok(Some(ResolvedWorktreeBase {
                    start_ref: oid.clone(),
                    base_ref_name: oid,
                    fetched: true,
                }));
            }
            Ok(None)
        }
    }
}

pub(super) fn is_ref_lock_failure(stderr: &str) -> bool {
    // v1 gitRemoteParsing.ts:108-117. Remote progress and hook messages
    // prefixed with "remote:" must not turn other failures into retries.
    stderr.lines().any(|line| {
        let line = line.trim().to_ascii_lowercase();
        if line.starts_with("! ") && line.ends_with("(unable to update local ref)") {
            return true;
        }
        let Some(message) = line
            .strip_prefix("error: ")
            .or_else(|| line.strip_prefix("fatal: "))
        else {
            return false;
        };
        message.starts_with("cannot lock ref ")
            || (message.starts_with("unable to create ")
                && (message.contains(".lock': file exists")
                    || message.contains(".lock\": file exists")))
            || (message.starts_with("fetching ref ")
                && (message.ends_with("failed: incorrect old value provided")
                    || message.ends_with("failed: reference already exists")))
            || message.starts_with("unable to update local ref")
    })
}

pub(super) async fn config_value(
    git: &Git,
    cwd: &Path,
    key: &str,
) -> Result<Option<String>, GitCommandError> {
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
    crate::worktree::admin::run(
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

#[cfg(test)]
mod fetch_tests {
    use super::*;

    #[tokio::test]
    async fn fetch_mutex_retains_waiters_and_prunes_idle_repositories() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("one");
        let other = dir.path().join("two");
        let owner = fetch_mutex(key.clone()).try_lock_owned().unwrap();
        let mut waiting = Box::pin(fetch_mutex(key.clone()).lock_owned());
        assert!(futures_util::poll!(&mut waiting).is_pending());
        let independent = fetch_mutex(other.clone()).try_lock_owned().unwrap();
        assert!(fetch_mutex(key.clone()).try_lock_owned().is_err());
        drop(independent);
        drop(owner);
        // The queued waiter is the last strong reference. A new arrival
        // cannot replace its mutex, even before the waiter is polled again.
        assert!(fetch_mutex(key.clone()).try_lock_owned().is_err());
        drop(waiting);
        let next = fetch_mutex(key.clone()).try_lock_owned().unwrap();
        assert!(!FETCHES.lock().unwrap().contains_key(&other));
        drop(next);
        let _other = fetch_mutex(other);
        assert!(!FETCHES.lock().unwrap().contains_key(&key));
    }

    #[test]
    fn only_local_ref_diagnostics_are_retried() {
        for line in [
            "error: fetching ref refs/remotes/origin/main failed: reference already exists",
            "fatal: cannot lock ref 'refs/remotes/origin/main': is at a but expected b",
            " ! a..b main -> origin/main (unable to update local ref)",
            r#"fatal: Unable to create "C:\repo\refs\remotes\origin\main.lock": File exists"#,
        ] {
            assert!(is_ref_lock_failure(line), "{line}");
            assert!(!is_ref_lock_failure(&format!("remote: {line}")), "{line}");
        }
        assert!(!is_ref_lock_failure(
            "fatal: Unable to create 'file.lock': Permission denied"
        ));
        assert!(!is_ref_lock_failure(
            "fatal: Unable to create 'file': File exists"
        ));
    }
}
