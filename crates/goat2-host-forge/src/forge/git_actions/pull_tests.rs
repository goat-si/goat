use super::*;
use goat2_contracts::GitPullStatus;
use std::path::{Path, PathBuf};

#[test]
fn ref_lock_recognizes_both_git_quote_styles() {
    assert!(super::pull::pull_ref_lock_failure(
        "fatal: Unable to create \"/repo/refs/remotes/origin/main.lock\": File exists."
    ));
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@goat.local")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@goat.local")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("origin.git");
    let work = dir.path().join("work");
    let other = dir.path().join("other");
    git(
        dir.path(),
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            bare.to_str().unwrap(),
        ],
    );
    git(
        dir.path(),
        &["clone", bare.to_str().unwrap(), work.to_str().unwrap()],
    );
    std::fs::write(work.join("file"), "initial\n").unwrap();
    git(&work, &["add", "file"]);
    git(&work, &["commit", "-m", "initial"]);
    git(&work, &["push", "-u", "origin", "main"]);
    git(
        dir.path(),
        &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
    );
    (dir, work, other)
}

fn remote_change(other: &Path) {
    std::fs::write(other.join("file"), "remote\n").unwrap();
    git(other, &["add", "file"]);
    git(other, &["commit", "-m", "remote"]);
    git(other, &["push"]);
}

#[tokio::test]
async fn behind_is_pulled_and_moves_head() {
    let (_dir, work, other) = fixture();
    let before = git(&work, &["rev-parse", "HEAD"]);
    remote_change(&other);
    let result = pull_current_branch(&Git::default(), &work).await.unwrap();
    assert_eq!(result.status, GitPullStatus::Pulled);
    assert_ne!(git(&work, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(&work, &["rev-parse", "HEAD"]),
        git(&other, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn up_to_date_is_skipped() {
    let (_dir, work, _) = fixture();
    assert_eq!(
        pull_current_branch(&Git::default(), &work)
            .await
            .unwrap()
            .status,
        GitPullStatus::SkippedUpToDate
    );
}

#[tokio::test]
async fn unborn_branch_uses_configured_upstream() {
    let (dir, _work, other) = fixture();
    let unborn = dir.path().join("unborn");
    std::fs::create_dir(&unborn).unwrap();
    git(&unborn, &["init", "--initial-branch=main"]);
    git(
        &unborn,
        &[
            "remote",
            "add",
            "origin",
            dir.path().join("origin.git").to_str().unwrap(),
        ],
    );
    git(&unborn, &["config", "branch.main.remote", "origin"]);
    git(&unborn, &["config", "branch.main.merge", "refs/heads/main"]);
    let result = pull_current_branch(&Git::default(), &unborn).await.unwrap();
    assert_eq!(result.status, GitPullStatus::Pulled);
    assert_eq!(result.upstream_ref.as_deref(), Some("origin/main"));
    assert_eq!(
        git(&unborn, &["rev-parse", "HEAD"]),
        git(&other, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn diverged_refuses_without_moving_head() {
    let (_dir, work, other) = fixture();
    remote_change(&other);
    std::fs::write(work.join("local"), "local").unwrap();
    git(&work, &["add", "local"]);
    git(&work, &["commit", "-m", "local"]);
    let before = git(&work, &["rev-parse", "HEAD"]);
    let error = pull_current_branch(&Git::default(), &work)
        .await
        .unwrap_err();
    // v1 GitVcsDriverCore.ts:2491-2500 + gitRemoteParsing.ts:71-105 @ 064e2b2814d: a refused
    // fast-forward is not one of fetchFailureDetail's cases, so v1 answers "git pull failed".
    assert_eq!(
        error,
        GitActionError::GitFailed("git pull failed".to_owned())
    );
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), before);
}

#[tokio::test]
async fn no_upstream_is_refused() {
    let (_dir, work, _) = fixture();
    git(&work, &["branch", "--unset-upstream"]);
    let error = pull_current_branch(&Git::default(), &work)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Current branch has no upstream configured. Push with upstream first."
    );
}

#[tokio::test]
async fn detached_head_is_refused() {
    let (_dir, work, _) = fixture();
    git(&work, &["checkout", "--detach"]);
    let error = pull_current_branch(&Git::default(), &work)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Cannot pull from detached HEAD.");
}

#[tokio::test]
async fn local_overwrite_is_refused_without_touching_tree() {
    let (_dir, work, other) = fixture();
    remote_change(&other);
    std::fs::write(work.join("file"), "local\n").unwrap();
    let before = git(&work, &["rev-parse", "HEAD"]);
    let error = pull_current_branch(&Git::default(), &work)
        .await
        .unwrap_err();
    // v1 as above: "would be overwritten by merge" also falls through to "git pull failed".
    assert_eq!(
        error,
        GitActionError::GitFailed("git pull failed".to_owned())
    );
    assert_eq!(
        std::fs::read_to_string(work.join("file")).unwrap(),
        "local\n"
    );
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), before);
}

/// Review R1 P1: a failed or stalled pull run (the retry names the configured remote, which can
/// be a URL with credentials) never puts the command, cwd or stderr into the returned error.
#[test]
fn pull_runner_errors_never_carry_the_command_cwd_or_stderr() {
    use crate::worktree::git::{GitCommandError, GitFailureReason};
    let url = "https://user:s3cr3t@example.invalid/repo.git";
    for reason in [
        GitFailureReason::Stalled,
        GitFailureReason::TimedOut,
        GitFailureReason::Spawn,
        GitFailureReason::OutputIncomplete,
        GitFailureReason::NonZeroExit,
    ] {
        let err = GitCommandError {
            operation: "git_actions.pull.pull",
            command: format!("git pull --ff-only --progress -- {url} refs/heads/main"),
            cwd: PathBuf::from("/private/cwd"),
            detail: format!(
                "git pull --ff-only --progress -- {url} refs/heads/main stalled: fatal: {url}"
            ),
            reason,
            exit_code: None,
        };
        let message = super::pull::pull_run_error(err).to_string();
        assert!(
            !message.contains("s3cr3t")
                && !message.contains("example.invalid")
                && !message.contains("/private/cwd"),
            "{reason:?}: {message}"
        );
    }
}

/// Review R1 P2: git ref names may contain non-ASCII whitespace (only ASCII space and control
/// characters are forbidden), so reads drop line breaks only (v1 GitRefName).
#[tokio::test]
async fn branch_names_keep_unicode_whitespace() {
    let (_dir, work, other) = fixture();
    let name = "feat\u{3000}";
    git(&work, &["checkout", "-b", name]);
    git(&work, &["push", "-u", "origin", name]);
    git(&other, &["fetch", "origin"]);
    git(
        &other,
        &["checkout", "-b", name, "--track", &format!("origin/{name}")],
    );
    remote_change(&other);
    let before = git(&work, &["rev-parse", "HEAD"]);
    let result = pull_current_branch(&Git::default(), &work).await.unwrap();
    assert_eq!(result.status, GitPullStatus::Pulled);
    assert_eq!(result.ref_name, name);
    assert_eq!(
        result.upstream_ref.as_deref(),
        Some(format!("origin/{name}").as_str())
    );
    assert_ne!(git(&work, &["rev-parse", "HEAD"]), before);
}
