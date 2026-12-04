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
