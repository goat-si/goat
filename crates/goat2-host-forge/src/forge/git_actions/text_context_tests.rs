use super::text_context::*;
use crate::worktree::git::Git;
use std::path::Path;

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
        "git failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.git");
    git(
        dir.path(),
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            origin.to_str().unwrap(),
        ],
    );
    git(dir.path(), &["clone", origin.to_str().unwrap(), "work"]);
    let cwd = dir.path().join("work");
    (dir, cwd)
}

#[tokio::test]
async fn selected_commit_context_preserves_real_index() {
    let (_dir, cwd) = repo();
    let cwd = cwd.as_path();
    std::fs::write(cwd.join("selected"), "before\n").unwrap();
    std::fs::write(cwd.join("other"), "before\n").unwrap();
    git(cwd, &["add", "-A"]);
    git(cwd, &["commit", "-m", "initial"]);
    std::fs::write(cwd.join("selected"), "after\n").unwrap();
    std::fs::write(cwd.join("other"), "staged\n").unwrap();
    git(cwd, &["add", "other"]);
    let index_before = git(cwd, &["diff", "--cached"]);
    let context = prepare_commit_context(&Git::default(), cwd, Some(&["selected".to_owned()]))
        .await
        .unwrap()
        .unwrap();
    assert!(context.summary.contains("selected"));
    assert!(!context.summary.contains("other"));
    assert!(context.patch.contains("+after"));
    assert_eq!(git(cwd, &["diff", "--cached"]), index_before);
}

#[tokio::test]
async fn range_context_contains_commits_and_patch() {
    let (_dir, cwd) = repo();
    let cwd = cwd.as_path();
    std::fs::write(cwd.join("file"), "before\n").unwrap();
    git(cwd, &["add", "-A"]);
    git(cwd, &["commit", "-m", "initial"]);
    std::fs::write(cwd.join("file"), "after\n").unwrap();
    git(cwd, &["add", "-A"]);
    git(cwd, &["commit", "-m", "change file"]);
    let context = read_range_context(&Git::default(), cwd, "HEAD^")
        .await
        .unwrap();
    assert!(context.commits.contains("change file"));
    assert!(context.stat.contains("file"));
    assert!(context.patch.contains("+after"));
}

#[tokio::test]
async fn commit_patch_is_bounded_with_v1_marker() {
    let (_dir, cwd) = repo();
    std::fs::write(cwd.join("big"), "a".repeat(60_000)).unwrap();
    let context = prepare_commit_context(&Git::default(), &cwd, None)
        .await
        .unwrap()
        .unwrap();
    assert!(context.patch.len() < 50_000);
    assert!(context.patch.contains("[truncated]"));
}
