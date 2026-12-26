use super::*;

pub(super) fn run(cwd: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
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
}

pub(super) fn repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("bare");
    let work = dir.path().join("work");
    std::fs::create_dir(&bare).unwrap();
    std::fs::create_dir(&work).unwrap();
    run(&bare, &["init", "--bare", "--initial-branch=main"]);
    run(&work, &["init", "--initial-branch=main"]);
    run(&work, &["commit", "--allow-empty", "-m", "initial"]);
    run(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run(&work, &["push", "-u", "origin", "main"]);
    run(&work, &["remote", "set-head", "origin", "main"]);
    (dir, bare, work)
}

#[tokio::test]
async fn unpublished_counts_two_commits() {
    let (_dir, _, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "one"]);
    run(&work, &["commit", "--allow-empty", "-m", "two"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert!(!status.has_upstream);
    assert_eq!(status.ahead_count, 2);
}

#[tokio::test]
async fn unpublished_at_base_counts_zero() {
    let (_dir, _, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert!(!status.has_upstream);
    assert_eq!(status.ahead_count, 0);
}

#[tokio::test]
async fn gone_upstream_compares_base() {
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "one"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    run(&bare, &["update-ref", "-d", "refs/heads/feat/x"]);
    run(&work, &["fetch", "--prune", "origin"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert!(!status.has_upstream);
    assert_eq!(status.ahead_count, 1);
}

#[tokio::test]
async fn default_branch_ahead_of_default_is_zero() {
    let (_dir, _, work) = repo();
    run(&work, &["commit", "--allow-empty", "-m", "one"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert_eq!(status.ahead_count, 1);
    assert_eq!(status.ahead_of_default_count, 0);
}

#[tokio::test]
async fn non_origin_remote_is_default_base() {
    let (_dir, _, work) = repo();
    run(&work, &["remote", "rename", "origin", "upstream"]);
    run(&work, &["branch", "-m", "main", "trunk"]);
    run(&work, &["push", "upstream", "trunk"]);
    run(&work, &["remote", "set-head", "upstream", "trunk"]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "one"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert_eq!(status.ahead_count, 1);
    assert_eq!(status.ahead_of_default_count, 1);
}

#[tokio::test]
async fn recorded_remote_base_takes_precedence_over_default() {
    recorded_remote_base_is_used("goat2-merge-base").await;
}

#[tokio::test]
async fn base_recorded_by_an_earlier_build_is_still_used() {
    recorded_remote_base_is_used("t3-merge-base").await;
}

#[tokio::test]
async fn a_ref_from_an_earlier_build_does_not_override_a_new_base() {
    let (_dir, _, work) = repo();
    let set = |key: &str, value: &str| run(&work, &["config", key, value]);
    set("branch.feat/x.goat2-merge-base", "main");
    set("branch.feat/x.t3-merge-base", "old");
    set("branch.feat/x.t3-merge-base-ref", "refs/remotes/origin/old");
    assert_eq!(
        super::upstream::recorded_base(&Git::default(), &work, "feat/x").await,
        (Some("main".into()), None)
    );
}

async fn recorded_remote_base_is_used(key: &str) {
    let (_dir, _, work) = repo();
    run(&work, &["checkout", "-b", "integration"]);
    run(&work, &["commit", "--allow-empty", "-m", "base"]);
    run(&work, &["push", "origin", "integration"]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(
        &work,
        &["config", &format!("branch.feat/x.{key}"), "integration"],
    );
    run(
        &work,
        &[
            "config",
            &format!("branch.feat/x.{key}-ref"),
            "refs/remotes/origin/integration",
        ],
    );
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert_eq!(status.ahead_count, 1);
    assert_eq!(status.ahead_of_default_count, 1);
}

#[tokio::test]
async fn empty_override_clears_earlier_recorded_base_and_handles_regex_branch_names() {
    let (_dir, _, work) = repo();
    let branch = "feat/a+b.c(1)";
    run(&work, &["checkout", "-b", branch]);
    run(
        &work,
        &[
            "config",
            "--add",
            &format!("branch.{branch}.goat2-merge-base"),
            "old-base",
        ],
    );
    run(
        &work,
        &[
            "config",
            "--add",
            &format!("branch.{branch}.goat2-merge-base"),
            "",
        ],
    );
    assert_eq!(
        super::upstream::recorded_base(&Git::default(), &work, branch).await,
        (None, None),
        "later empty value must clear earlier recorded base"
    );
    run(
        &work,
        &[
            "config",
            "--replace-all",
            &format!("branch.{branch}.goat2-merge-base"),
            "main",
        ],
    );
    assert_eq!(
        super::upstream::recorded_base(&Git::default(), &work, branch).await,
        (Some("main".into()), None),
        "regex metacharacters in branch name must match literally"
    );
}
