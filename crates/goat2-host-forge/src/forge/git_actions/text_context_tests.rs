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

#[test]
fn temporary_index_preserves_source_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let destination = dir.path().join("destination");
    std::fs::write(&source, "index").unwrap();
    let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_234_567_890);
    std::fs::File::open(&source)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(timestamp))
        .unwrap();
    copy_index(&source, &destination).unwrap();
    assert_eq!(
        std::fs::metadata(destination).unwrap().modified().unwrap(),
        timestamp
    );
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
    let objects_before = git(cwd, &["count-objects", "-v"]);
    let context = prepare_commit_context(&Git::default(), cwd, Some(&["selected".to_owned()]))
        .await
        .unwrap()
        .unwrap();
    assert!(context.summary.contains("selected"));
    assert!(!context.summary.contains("other"));
    assert!(context.patch.contains("+after"));
    assert_eq!(git(cwd, &["diff", "--cached"]), index_before);
    assert_eq!(git(cwd, &["count-objects", "-v"]), objects_before);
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

#[tokio::test]
async fn commit_context_rejects_unresolved_conflict_markers() {
    let (_dir, cwd) = repo();
    std::fs::write(cwd.join("file"), "base\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-m", "base"]);
    git(&cwd, &["checkout", "-b", "other"]);
    std::fs::write(cwd.join("file"), "other\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-m", "other"]);
    git(&cwd, &["checkout", "main"]);
    std::fs::write(cwd.join("file"), "main\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-m", "main"]);
    let merge = goat2_host_testkit::git()
        .current_dir(&cwd)
        .args(["merge", "other"])
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@goat.local")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@goat.local")
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let index_before = git(&cwd, &["ls-files", "--unmerged"]);
    assert!(
        prepare_commit_context(&Git::default(), &cwd, None)
            .await
            .is_err()
    );
    assert_eq!(git(&cwd, &["ls-files", "--unmerged"]), index_before);
    std::fs::write(cwd.join("file"), "Heading\n=======\n").unwrap();
    assert!(
        prepare_commit_context(&Git::default(), &cwd, None)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(git(&cwd, &["ls-files", "--unmerged"]), index_before);
    std::fs::write(cwd.join("file"), "main\n").unwrap();
    assert!(
        prepare_commit_context(&Git::default(), &cwd, None)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(git(&cwd, &["ls-files", "--unmerged"]), index_before);
}

#[tokio::test]
async fn pr_template_finds_mixed_case_committed_file() {
    let (_dir, cwd) = repo();
    std::fs::create_dir_all(cwd.join(".github")).unwrap();
    std::fs::write(
        cwd.join(".github/Pull_Request_Template.md"),
        "## Mixed Case\n",
    )
    .unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-m", "template"]);
    assert_eq!(
        read_pr_template(&Git::default(), &cwd, "HEAD")
            .await
            .as_deref(),
        Some("## Mixed Case")
    );
}

#[tokio::test]
async fn pr_template_prefers_exact_name_before_mixed_case() {
    let (_dir, cwd) = repo();
    std::fs::create_dir_all(cwd.join(".github")).unwrap();
    std::fs::write(cwd.join(".github/Pull_Request_Template.md"), "mixed").unwrap();
    std::fs::write(cwd.join(".github/pull_request_template.md"), "exact").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-m", "templates"]);
    assert_eq!(
        read_pr_template(&Git::default(), &cwd, "HEAD")
            .await
            .as_deref(),
        Some("exact")
    );
}
