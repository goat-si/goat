//! Pull current branch. GOAT v1 `GitVcsDriverCore.ts:2348-2515` @ 064e2b2814d.

use std::path::Path;

use goat2_contracts::{GitPullResult, GitPullStatus};

use super::{
    Git, GitActionError, GitOptions, map_git_error, non_interactive_env, read_current_branch,
};
use crate::worktree::git::{GitOutput, QUICK_TIMEOUT, WORKTREE_ADD_STALL};

async fn read(git: &Git, cwd: &Path, args: &[&str]) -> Result<GitOutput, GitActionError> {
    git.run(
        "git_actions.pull.read",
        cwd,
        args,
        GitOptions {
            allow_non_zero_exit: true,
            env: non_interactive_env(),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)
}

async fn config(git: &Git, cwd: &Path, key: &str) -> Result<Option<String>, GitActionError> {
    let result = read(git, cwd, &["config", "--get", key]).await?;
    Ok(result
        .success()
        .then(|| line(&result.stdout).to_owned())
        .filter(|v| !v.is_empty()))
}

/// Fixed text for a pull run that could not finish. The runner's detail repeats the command and
/// stderr, and the single-upstream retry names the configured remote, which can be a URL with
/// credentials, so none of it is returned (v1 runs pull through executeGitWithStableDiagnostics,
/// GitVcsDriverCore.ts:2441-2446 @ 064e2b2814d).
pub(super) fn pull_run_error(err: crate::worktree::git::GitCommandError) -> GitActionError {
    use crate::worktree::git::GitFailureReason;
    match err.reason {
        GitFailureReason::Stalled | GitFailureReason::TimedOut => GitActionError::GitFailed(
            "git pull stopped making progress. Check the server's network and repository, then retry."
                .to_owned(),
        ),
        GitFailureReason::Spawn => {
            GitActionError::Unavailable("Git could not be started on the server.".to_owned())
        }
        _ => GitActionError::GitFailed("git pull failed".to_owned()),
    }
}

/// One line of git output without its line break; never trims other whitespace, which ref names
/// may contain (v1 GitRefName).
fn line(stdout: &str) -> &str {
    stdout.trim_end_matches(['\n', '\r'])
}

async fn run_pull(git: &Git, cwd: &Path, args: &[&str]) -> Result<GitOutput, GitActionError> {
    // v1 GitVcsDriverCore.ts:2434-2448: stall-only, no total deadline during checkout.
    git.run(
        "git_actions.pull.pull",
        cwd,
        args,
        GitOptions {
            allow_non_zero_exit: true,
            env: non_interactive_env(),
            stall: Some(WORKTREE_ADD_STALL),
            ..Default::default()
        },
    )
    .await
    .map_err(pull_run_error)
}

// v1 gitRemoteParsing.ts:108-116 @ 064e2b2814d, limited to pull's retry.
pub(super) fn pull_ref_lock_failure(stderr: &str) -> bool {
    stderr
        .lines()
        .map(|line| line.trim().to_ascii_lowercase())
        .any(|line| {
            line.starts_with("error: cannot lock ref ")
                || line.starts_with("fatal: cannot lock ref ")
                || (line.starts_with("fatal: unable to create ")
                    && (line.contains(".lock':") || line.contains(".lock\":")))
                || (line.starts_with("error: fetching ref ")
                    && (line.ends_with("failed: incorrect old value provided")
                        || line.ends_with("failed: reference already exists")))
        })
}

// v1 gitRemoteParsing.ts:71-105 @ 064e2b2814d; never surface raw remote stderr.
fn pull_failure_detail(stderr: &str) -> &'static str {
    let lower = stderr.to_ascii_lowercase();
    if lower.lines().any(|line| {
        let s = line.trim();
        s.starts_with("fatal: authentication failed")
            || s.starts_with("fatal: could not read username")
            || s.starts_with("fatal: could not read password")
            || (s.contains(": permission denied (publickey") && !s.starts_with("remote:"))
    }) {
        "Git could not authenticate with the remote. Check Git credentials or SSH access on the server, then retry."
    } else if lower.lines().any(|line| {
        let s = line.trim();
        s.starts_with("could not resolve host")
            || s.starts_with("fatal: could not resolve host")
            || s.starts_with("ssh: could not resolve host")
            || (s.starts_with("fatal: unable to access ")
                && (s.contains(": could not resolve host") || s.contains(": failed to connect")))
            || (s.starts_with("ssh: connect to host ")
                && (s.ends_with(": connection timed out")
                    || s.ends_with(": connection refused")
                    || s.ends_with(": network is unreachable")))
    }) {
        "Git could not reach the remote. Check the server's network connection and remote host, then retry."
    } else if lower.lines().any(|line| {
        let s = line.trim();
        s == "remote: repository not found"
            || s == "remote: repository not found."
            || (s.starts_with("fatal: repository ") && s.ends_with(" not found"))
            || (s.starts_with("fatal: ") && s.ends_with(" does not appear to be a git repository"))
    }) {
        "Git could not access the remote repository. Check the remote URL and repository permissions on the server."
    } else if pull_ref_lock_failure(stderr) {
        "Git could not update a local reference. Another Git operation or a stale lock may be blocking the fetch; check the repository on the server, then retry."
    } else if lower
        .lines()
        .any(|line| line.trim().starts_with("fatal: bad object refs/"))
    {
        "Git found a broken local ref. Check the local repository on the server for a damaged or stray ref, then retry."
    } else {
        "git pull failed"
    }
}

/// Pull the current branch without taking repository locks; the host owns serialization.
pub async fn pull_current_branch(git: &Git, cwd: &Path) -> Result<GitPullResult, GitActionError> {
    // v1 GitVcsDriverCore.ts:2352-2397: current branch and upstream, including unborn HEAD.
    let branch = read_current_branch(git, cwd)
        .await?
        .ok_or_else(|| GitActionError::Precondition("Cannot pull from detached HEAD.".into()))?;
    let upstream = read(
        git,
        cwd,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await?;
    let mut upstream_ref = upstream
        .success()
        .then(|| line(&upstream.stdout).to_owned())
        .filter(|v| !v.is_empty());
    let before = read(git, cwd, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    let before_sha = before.ok_stdout().to_owned();
    if upstream_ref.is_none() && !before.success() {
        let remote = config(git, cwd, &format!("branch.{branch}.remote")).await?;
        let merge = config(git, cwd, &format!("branch.{branch}.merge")).await?;
        if let (Some(remote), Some(merge)) = (remote, merge) {
            let merge = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
            if !merge.is_empty() {
                upstream_ref = Some(if remote == "." {
                    merge.to_owned()
                } else {
                    format!("{remote}/{merge}")
                });
            }
        }
    }
    let upstream_ref = upstream_ref.ok_or_else(|| {
        GitActionError::Precondition(
            "Current branch has no upstream configured. Push with upstream first.".into(),
        )
    })?;
    let mut result = run_pull(git, cwd, &["pull", "--ff-only", "--progress"]).await?;
    // v1 GitVcsDriverCore.ts:2450-2490: retry only a single configured upstream if HEAD is unchanged.
    if !result.success() && pull_ref_lock_failure(&result.stderr) {
        let remote = config(git, cwd, &format!("branch.{branch}.remote")).await?;
        let key = format!("branch.{branch}.merge");
        let refs = read(git, cwd, &["config", "--get-all", &key]).await?;
        let merge_refs: Vec<_> = refs
            .stdout
            .lines()
            // v1 trimAsciiWhitespace: ASCII only, so non-ASCII whitespace in a ref stays.
            .map(|v| v.trim_matches(|c: char| c.is_ascii_whitespace()))
            .filter(|v| !v.is_empty())
            .collect();
        let current_branch = read_current_branch(git, cwd).await?;
        let current_sha = read(git, cwd, &["rev-parse", "HEAD"]).await?;
        if let (Some(remote), [merge_ref]) = (remote, merge_refs.as_slice())
            && current_branch.as_deref() == Some(branch.as_str())
            && current_sha.success()
            && current_sha.stdout.trim() == before_sha
        {
            result = run_pull(
                git,
                cwd,
                &["pull", "--ff-only", "--progress", "--", &remote, merge_ref],
            )
            .await?;
        }
    }
    if !result.success() {
        return Err(GitActionError::GitFailed(
            pull_failure_detail(&result.stderr).to_owned(),
        ));
    }
    let after = read(git, cwd, &["rev-parse", "HEAD"]).await?;
    let status = if !before_sha.is_empty() && before_sha == after.ok_stdout() {
        GitPullStatus::SkippedUpToDate
    } else {
        GitPullStatus::Pulled
    };
    Ok(GitPullResult {
        status,
        ref_name: branch,
        upstream_ref: Some(upstream_ref),
    })
}
