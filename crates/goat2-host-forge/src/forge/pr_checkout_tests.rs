use super::*;
use crate::forge::checkout_info::CheckoutInfo;
use crate::worktree::git::Git;
use goat2_host_testkit as _;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn repo(name: &str) -> PathBuf {
    let root = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pr_host_methods")
        .join(name);
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(root.join("tracked"), "before").unwrap();
    git(&root, &["add", "tracked"]);
    git(&root, &["commit", "-qm", "initial"]);
    root
}

#[tokio::test]
async fn dirty_checkout_is_refused_without_mutation() {
    let root = repo("checkout_dirty");
    let head = git(&root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("tracked"), "modified").unwrap();
    let status = git(&root, &["status", "--porcelain"]);
    let refs = git(&root, &["for-each-ref"]);
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/team/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "fix".into(),
        head_sha: None,
        head_repository_name_with_owner: None,
        is_cross_repository: false,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    let error = checkout_local(&Git::default(), &root, &info)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "This repository has uncommitted changes. Commit or stash them before checking out pull request #7 here, or check it out in its own folder."
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&root, &["status", "--porcelain"]), status);
    assert_eq!(git(&root, &["for-each-ref"]), refs);
    assert_eq!(
        std::fs::read_to_string(root.join("tracked")).unwrap(),
        "modified"
    );
}

#[tokio::test]
async fn fork_branch_avoids_parent_ref_conflicts() {
    let root = repo("checkout_branch_conflict");
    git(&root, &["branch", "t3code"]);
    let branch = choose_branch(&Git::default(), &root, 7, "topic/fix", true)
        .await
        .unwrap();
    assert_eq!(branch, "goat-pr-7-topic-fix");
}

#[tokio::test]
async fn fork_branch_uses_v1_sanitized_head_name() {
    let root = repo("checkout_branch_sanitize");
    let branch = choose_branch(&Git::default(), &root, 7, "Feature/Fix.Bug", true)
        .await
        .unwrap();
    assert_eq!(branch, "t3code/pr-7/feature/fix-bug");
    assert_eq!(sanitize_branch_fragment("Crème/Æther's"), "creme/aethers");
}

#[tokio::test]
async fn checkout_uses_the_first_remote_when_origin_is_absent() {
    let root = repo("checkout_remote_selection");
    git(
        &root,
        &[
            "remote",
            "add",
            "upstream",
            "https://example.test/team/repo.git",
        ],
    );
    assert_eq!(
        primary_remote(&Git::default(), &root).await.unwrap(),
        "upstream"
    );
}

#[tokio::test]
async fn fork_upstream_follows_ssh_origin_without_credentials_in_remote_url() {
    let root = repo("checkout_ssh_fork");
    let fork = root.join("fork.git");
    std::fs::create_dir(&fork).unwrap();
    git(&fork, &["init", "--bare", "-q"]);
    git(&root, &["checkout", "-qb", "pr-branch"]);
    git(
        &root,
        &["push", "-q", fork.to_str().unwrap(), "HEAD:refs/heads/fix"],
    );
    git(
        &root,
        &["remote", "add", "origin", "git@example.test:team/repo.git"],
    );
    git(
        &root,
        &[
            "config",
            &format!("url.file://{}.insteadOf", fork.display()),
            "git@example.test:fork/repo.git",
        ],
    );
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/team/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "fix".into(),
        head_sha: None,
        head_repository_name_with_owner: Some("fork/repo".into()),
        is_cross_repository: true,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    configure_upstream(&Git::default(), &root, &info, "pr-branch")
        .await
        .unwrap();
    assert_eq!(
        git(&root, &["config", "--get", "remote.fork.url"]).trim(),
        "git@example.test:fork/repo.git"
    );
    assert_eq!(
        git(&root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).trim(),
        "fork/fix"
    );
}

#[test]
fn pull_request_url_must_identify_the_requested_pr() {
    let reference = goat2_contracts::PullRequestRef {
        host: "example.test".into(),
        repository: "group/sub/repo".into(),
        number: NonZeroU32::new(7).unwrap(),
    };
    assert!(url_matches_pr(
        &url::Url::parse("https://example.test/group/sub/repo/-/merge_requests/7").unwrap(),
        &reference
    ));
    assert!(!url_matches_pr(
        &url::Url::parse("https://example.test/group/sub/repo/issues/7").unwrap(),
        &reference
    ));
    assert!(!url_matches_pr(
        &url::Url::parse("https://other.test/group/sub/repo/-/merge_requests/7").unwrap(),
        &reference
    ));
}

#[test]
fn numeric_pull_request_reference_accepts_v1_hash_prefix() {
    assert_eq!(pull_request_number("#123"), NonZeroU32::new(123));
    assert_eq!(pull_request_number("123"), NonZeroU32::new(123));
    assert_eq!(pull_request_number("#0"), None);
    assert_eq!(pull_request_number("##123"), None);
}

#[tokio::test]
async fn local_checkout_fetches_and_tracks_same_repository_head() {
    let root = repo("checkout_local");
    let remote = root.join("remote.git");
    std::fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "--bare", "-q"]);
    git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&root, &["checkout", "-qb", "pr-head"]);
    std::fs::write(root.join("tracked"), "pr").unwrap();
    git(&root, &["commit", "-qam", "PR"]);
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
    git(
        &root,
        &[
            "push",
            "-q",
            "origin",
            "HEAD:refs/pull/7/head",
            "HEAD:refs/heads/pr-head",
        ],
    );
    git(&root, &["checkout", "-q", "-"]);
    git(&root, &["branch", "-D", "pr-head"]);
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/org/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "pr-head".into(),
        head_sha: Some(head.clone()),
        head_repository_name_with_owner: None,
        is_cross_repository: false,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    let (branch, on_head) = checkout_local(&Git::default(), &root, &info).await.unwrap();
    assert_eq!(branch, "pr-head");
    assert!(on_head);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]).trim(), head);
    assert_eq!(
        git(&root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).trim(),
        "origin/pr-head"
    );
}

#[tokio::test]
async fn local_checkout_does_not_overwrite_an_ignored_file() {
    let root = repo("checkout_ignored");
    let remote = root.join("remote.git");
    std::fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "--bare", "-q"]);
    git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    std::fs::write(root.join(".gitignore"), "private\n").unwrap();
    git(&root, &["add", ".gitignore"]);
    git(&root, &["commit", "-qm", "ignore"]);
    git(&root, &["checkout", "-qb", "pr-head"]);
    std::fs::write(root.join("private"), "from pr").unwrap();
    git(&root, &["add", "-f", "private"]);
    git(&root, &["commit", "-qm", "track"]);
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
    git(
        &root,
        &[
            "push",
            "-q",
            "origin",
            "HEAD:refs/pull/7/head",
            "HEAD:refs/heads/pr-head",
        ],
    );
    git(&root, &["checkout", "-q", "-"]);
    git(&root, &["branch", "-D", "pr-head"]);
    std::fs::write(root.join("private"), "local data").unwrap();
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/org/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "pr-head".into(),
        head_sha: Some(head),
        head_repository_name_with_owner: None,
        is_cross_repository: false,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    assert!(checkout_local(&Git::default(), &root, &info).await.is_err());
    assert_eq!(
        std::fs::read_to_string(root.join("private")).unwrap(),
        "local data"
    );
}

#[tokio::test]
async fn fork_worktree_is_reused_and_preserves_same_named_branch() {
    let root = repo("checkout_fork");
    let origin = root.join("origin.git");
    let fork = root.join("fork.git");
    for remote in [&origin, &fork] {
        std::fs::create_dir(remote).unwrap();
        git(remote, &["init", "--bare", "-q"]);
    }
    git(
        &root,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&root, &["branch", "pr-head"]);
    let original = git(&root, &["rev-parse", "pr-head"]);
    git(&root, &["checkout", "-qb", "source"]);
    std::fs::write(root.join("tracked"), "fork change").unwrap();
    git(&root, &["commit", "-qam", "fork change"]);
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
    git(&root, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    git(
        &root,
        &[
            "push",
            "-q",
            fork.to_str().unwrap(),
            "HEAD:refs/heads/pr-head",
        ],
    );
    git(&root, &["checkout", "-q", "-"]);
    let url = format!("file://{}", fork.display());
    git(
        &root,
        &[
            "config",
            &format!("url.{url}.insteadOf"),
            "https://example.test/fork/repo.git",
        ],
    );
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/base/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "pr-head".into(),
        head_sha: Some(head.clone()),
        head_repository_name_with_owner: Some("fork/repo".into()),
        is_cross_repository: true,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    let default_dir = root.join("managed");
    std::fs::create_dir(&default_dir).unwrap();
    let (branch, path, on_head) =
        checkout_worktree(&Git::default(), &root, &info, &default_dir, &|_| true)
            .await
            .unwrap();
    assert_eq!(branch, "t3code/pr-7/pr-head");
    assert!(on_head);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]).trim(), head);
    assert_eq!(
        git(&path, &["rev-parse", "--abbrev-ref", "@{upstream}"]).trim(),
        "fork/pr-head"
    );
    assert_eq!(git(&root, &["rev-parse", "pr-head"]), original);
    let (_, again, on_head) =
        checkout_worktree(&Git::default(), &root, &info, &default_dir, &|_| true)
            .await
            .unwrap();
    assert_eq!(path, again);
    assert!(on_head);
    let error = checkout_worktree(&Git::default(), &root, &info, &default_dir, &|_| false)
        .await
        .unwrap_err();
    assert!(
        matches!(error, ForgeHostError::Precondition(_)),
        "{error:?}"
    );
    std::fs::write(path.join("tracked"), "local commit").unwrap();
    git(&path, &["commit", "-qam", "local"]);
    let local = git(&path, &["rev-parse", "HEAD"]);
    let (_, again, on_head) =
        checkout_worktree(&Git::default(), &root, &info, &default_dir, &|_| true)
            .await
            .unwrap();
    assert_eq!(again, path);
    assert!(!on_head);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), local);
    git(&root, &["remote", "rename", "origin", "upstream"]);
    let (_, again, on_head) =
        checkout_worktree(&Git::default(), &root, &info, &default_dir, &|_| true)
            .await
            .unwrap();
    assert_eq!(again, path);
    assert!(!on_head);
}

#[tokio::test]
async fn checkout_refuses_a_worktree_outside_its_allocated_folder() {
    let root = repo("review_checkout_unmanaged");
    let bare = root.join("origin.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q"]);
    git(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&root, &["branch", "pr-head"]);
    git(&root, &["config", "branch.pr-head.remote", "origin"]);
    git(
        &root,
        &["config", "branch.pr-head.merge", "refs/heads/pr-head"],
    );
    let outside = root.join("outside");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            outside.to_str().unwrap(),
            "pr-head",
        ],
    );
    let before = git(&outside, &["rev-parse", "HEAD"]);
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/team/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "pr-head".into(),
        head_sha: None,
        head_repository_name_with_owner: None,
        is_cross_repository: false,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    let err = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &root.join("managed"),
        &|_| true,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ForgeHostError::Precondition(_)), "{err:?}");
    assert_eq!(git(&outside, &["rev-parse", "HEAD"]), before);
}

#[tokio::test]
async fn unrelated_same_name_branch_is_never_advanced_or_retracked() {
    let root = repo("review_checkout_unrelated");
    let bare = root.join("origin.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q"]);
    git(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&root, &["branch", "pr-head"]);
    let before = git(&root, &["rev-parse", "pr-head"]);
    git(&root, &["checkout", "-qb", "source"]);
    std::fs::write(root.join("tracked"), "upstream").unwrap();
    git(&root, &["commit", "-qam", "upstream"]);
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
    git(
        &root,
        &[
            "push",
            "-q",
            "origin",
            "HEAD:refs/pull/7/head",
            "HEAD:refs/heads/pr-head",
        ],
    );
    git(&root, &["checkout", "-q", "-"]);
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/team/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "pr-head".into(),
        head_sha: Some(head),
        head_repository_name_with_owner: None,
        is_cross_repository: false,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    let local = checkout_local(&Git::default(), &root, &info).await;
    assert!(
        matches!(local, Err(ForgeHostError::Precondition(_))),
        "{local:?}"
    );
    assert_eq!(git(&root, &["rev-parse", "pr-head"]), before);
    let managed = root.join("managed");
    std::fs::create_dir(&managed).unwrap();
    let (branch, _, _) = checkout_worktree(&Git::default(), &root, &info, &managed, &|_| true)
        .await
        .unwrap();
    assert_ne!(branch, "pr-head");
    assert_eq!(git(&root, &["rev-parse", "pr-head"]), before);
    assert!(
        !std::process::Command::new("git")
            .current_dir(&root)
            .args(["config", "--get", "branch.pr-head.remote"])
            .status()
            .unwrap()
            .success()
    );
}
