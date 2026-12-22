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
    let root = crate::forge::test_home()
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
    git(&root, &["branch", "goat2"]);
    let branch = choose_branch(&Git::default(), &root, 7, "topic/fix", true)
        .await
        .unwrap();
    assert_eq!(branch, "goat-pr-7-topic-fix");
}

#[tokio::test]
async fn fork_branch_from_an_earlier_build_is_reused() {
    let root = repo("checkout_branch_legacy");
    git(&root, &["branch", "goat2"]);
    git(&root, &["branch", "t3code/pr-7/topic/fix"]);
    let reused = choose_branch(&Git::default(), &root, 7, "topic/fix", true)
        .await
        .unwrap();
    assert_eq!(reused, "t3code/pr-7/topic/fix");
    let other = choose_branch(&Git::default(), &root, 8, "topic/fix", true)
        .await
        .unwrap();
    assert_eq!(other, "goat-pr-8-topic-fix");
}

#[tokio::test]
async fn fork_checkout_reuses_the_branch_that_carries_its_marker() {
    let root = repo("checkout_branch_marked");
    let info = CheckoutInfo {
        number: NonZeroU32::new(7).unwrap(),
        title: "Fix".into(),
        url: "https://example.test/team/repo/pull/7".into(),
        base_branch: "main".into(),
        head_branch: "topic/fix".into(),
        head_sha: None,
        head_repository_name_with_owner: None,
        is_cross_repository: true,
        head_ref: "refs/pull/7/head".into(),
        head_repository_clone_url: None,
    };
    let mark = |branch: &str, marker: &str| {
        git(&root, &["branch", branch]);
        git(
            &root,
            &[
                "config",
                &format!("branch.{branch}.goatPullRequest"),
                marker,
            ],
        );
    };
    let chosen = async || {
        checkout_branch(&Git::default(), &root, &info)
            .await
            .unwrap()
    };

    // An unmarked fallback branch and another repository's are not this pull request's.
    git(&root, &["branch", "goat-pr-7-topic-fix"]);
    mark("goat-pr-7-topic-fix-2", "example.test/other/repo#7");
    assert_eq!(chosen().await, "goat2/pr-7/topic/fix");
    // The first free number does not end the search.
    mark("goat-pr-7-topic-fix-4", "example.test/team/repo#7");
    assert_eq!(chosen().await, "goat-pr-7-topic-fix-4");
    // An ordinary name wins over a fallback, and the current name over the earlier one.
    mark("t3code/pr-7/topic/fix", "example.test/team/repo#7");
    assert_eq!(chosen().await, "t3code/pr-7/topic/fix");
    mark("goat2/pr-7/topic/fix", "example.test/team/repo#7");
    assert_eq!(chosen().await, "goat2/pr-7/topic/fix");
}

#[tokio::test]
async fn fork_branch_uses_v1_sanitized_head_name() {
    let root = repo("checkout_branch_sanitize");
    let branch = choose_branch(&Git::default(), &root, 7, "Feature/Fix.Bug", true)
        .await
        .unwrap();
    assert_eq!(branch, "goat2/pr-7/feature/fix-bug");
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
    let origin = root.join("origin.git");
    std::fs::create_dir(&fork).unwrap();
    std::fs::create_dir(&origin).unwrap();
    git(&fork, &["init", "--bare", "-q"]);
    git(&origin, &["init", "--bare", "-q"]);
    git(&root, &["checkout", "-qb", "pr-branch"]);
    git(
        &root,
        &["push", "-q", fork.to_str().unwrap(), "HEAD:refs/heads/fix"],
    );
    git(
        &root,
        &[
            "push",
            "-q",
            origin.to_str().unwrap(),
            "HEAD:refs/pull/7/head",
        ],
    );
    git(
        &root,
        &["remote", "add", "origin", "git@example.test:team/repo.git"],
    );
    git(
        &root,
        &[
            "config",
            &format!("url.file://{}.insteadOf", origin.display()),
            "git@example.test:team/repo.git",
        ],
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
    let git_runner = Git::default();
    let heads = stage_heads(&git_runner, &root, &info, None).await.unwrap();
    let mut undo = CheckoutUndo::capture(&git_runner, &root).await.unwrap();
    let applied = transaction::apply_upstream(
        &git_runner,
        &root,
        &info,
        "pr-branch",
        &heads,
        true,
        &mut undo,
    )
    .await;
    transaction::finish(&git_runner, &root, &heads, &mut undo, applied)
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
    let (branch, path, on_head) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &default_dir,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    assert_eq!(branch, "goat2/pr-7/pr-head");
    assert!(on_head);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]).trim(), head);
    assert_eq!(
        git(&path, &["rev-parse", "--abbrev-ref", "@{upstream}"]).trim(),
        "fork/pr-head"
    );
    assert_eq!(git(&root, &["rev-parse", "pr-head"]), original);
    // The new worktree's scratch folder (GOAT_SCRATCH) is under this host's home
    // (~/.cache/goat2/scratch), also on Windows where only USERPROFILE names the home
    // (v1 os.homedir()); without a home it would fall back to a folder beside default_dir.
    let scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&crate::forge::test_home()),
        &default_dir,
        &path,
    )
    .unwrap();
    assert!(scratch.is_dir(), "{}", scratch.display());
    assert!(!crate::worktree::directory::scratch_root(&default_dir).exists());
    let (_, again, on_head) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &default_dir,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    assert_eq!(path, again);
    assert!(on_head);
    let error = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &default_dir,
        std::sync::Arc::new(|_| false),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, ForgeHostError::Precondition(_)),
        "{error:?}"
    );
    std::fs::write(path.join("tracked"), "local commit").unwrap();
    git(&path, &["commit", "-qam", "local"]);
    let local = git(&path, &["rev-parse", "HEAD"]);
    let (_, again, on_head) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &default_dir,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    assert_eq!(again, path);
    assert!(!on_head);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), local);
    git(&root, &["remote", "rename", "origin", "upstream"]);
    let (_, again, on_head) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &default_dir,
        std::sync::Arc::new(|_| true),
    )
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
        &[
            "config",
            "branch.pr-head.goatPullRequest",
            "example.test/team/repo#7",
        ],
    );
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
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ForgeHostError::Precondition(_)), "{err:?}");
    assert_eq!(git(&outside, &["rev-parse", "HEAD"]), before);
}

#[cfg(unix)]
#[tokio::test]
async fn checkout_refuses_an_allocated_path_replaced_by_an_outside_symlink() {
    let (root, info) = unpublished_head("review_checkout_symlink_target");
    git(
        &root,
        &["push", "-q", "origin", "source:refs/heads/pr-head"],
    );
    let managed = root.join("managed");
    std::fs::create_dir(&managed).unwrap();
    let (_, path, _) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    let outside = root.join("outside-worktree");
    std::fs::rename(&path, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    let before = git(&root, &["for-each-ref"]);
    let err = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ForgeHostError::Precondition(_)), "{err:?}");
    assert_eq!(git(&root, &["for-each-ref"]), before);
}

#[cfg(unix)]
#[tokio::test]
async fn checkout_refuses_an_allocated_path_symlinked_to_another_managed_folder() {
    let (root, info) = unpublished_head("review_checkout_symlink_inside");
    git(
        &root,
        &["push", "-q", "origin", "source:refs/heads/pr-head"],
    );
    let managed = root.join("managed");
    std::fs::create_dir(&managed).unwrap();
    let (_, path, _) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    let other = path.parent().unwrap().join("other-worktree");
    std::fs::rename(&path, &other).unwrap();
    std::os::unix::fs::symlink(&other, &path).unwrap();
    let before = git(&root, &["for-each-ref"]);
    let err = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ForgeHostError::Precondition(_)), "{err:?}");
    assert_eq!(git(&root, &["for-each-ref"]), before);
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
    let (local_branch, _) = checkout_local(&Git::default(), &root, &info).await.unwrap();
    assert_ne!(local_branch, "pr-head");
    git(&root, &["switch", "-q", "-"]);
    assert_eq!(git(&root, &["rev-parse", "pr-head"]), before);
    let managed = root.join("managed");
    std::fs::create_dir(&managed).unwrap();
    let (branch, _, _) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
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

fn unpublished_head(name: &str) -> (PathBuf, CheckoutInfo) {
    let root = repo(name);
    let bare = root.join("origin.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q"]);
    git(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&root, &["checkout", "-qb", "source"]);
    std::fs::write(root.join("tracked"), "head").unwrap();
    git(&root, &["commit", "-qam", "head"]);
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
    git(&root, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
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
    (root, info)
}

#[tokio::test]
async fn failed_upstream_fetch_leaves_local_checkout_and_refs_unchanged() {
    let (root, info) = unpublished_head("review_checkout_missing_upstream");
    let before_head = git(&root, &["rev-parse", "HEAD"]);
    let before_branch = git(&root, &["branch", "--show-current"]);
    let before_refs = git(&root, &["for-each-ref"]);
    assert!(checkout_local(&Git::default(), &root, &info).await.is_err());
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(&root, &["branch", "--show-current"]), before_branch);
    assert_eq!(git(&root, &["for-each-ref"]), before_refs);
    assert!(!root.join(".git/FETCH_HEAD").exists());
}

#[tokio::test]
async fn unavailable_pr_fetch_leaves_existing_fetch_head_and_refs_unchanged() {
    let root = repo("review_checkout_unavailable_fetch");
    let bare = root.join("origin.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q"]);
    git(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    std::fs::write(root.join(".git/FETCH_HEAD"), "existing fetch head\n").unwrap();
    let before = git(&root, &["for-each-ref"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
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
    assert!(checkout_local(&Git::default(), &root, &info).await.is_err());
    assert_eq!(git(&root, &["for-each-ref"]), before);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        std::fs::read_to_string(root.join(".git/FETCH_HEAD")).unwrap(),
        "existing fetch head\n"
    );
}

#[tokio::test]
async fn dropped_staged_fetch_cleans_its_temporary_refs() {
    let (root, info) = unpublished_head("review_checkout_cancelled_stage");
    git(
        &root,
        &["push", "-q", "origin", "source:refs/heads/pr-head"],
    );
    let heads = stage_heads(&Git::default(), &root, &info, None)
        .await
        .unwrap();
    assert_eq!(
        git(
            &root,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/goat2/pr-checkout"
            ]
        )
        .lines()
        .count(),
        2
    );
    drop(heads);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if git(
                &root,
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "refs/goat2/pr-checkout",
                ],
            )
            .is_empty()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn temporary_ref_cleanup_preserves_a_ref_changed_by_another_actor() {
    let (root, info) = unpublished_head("review_checkout_temp_ref_race");
    git(
        &root,
        &["push", "-q", "origin", "source:refs/heads/pr-head"],
    );
    let git_runner = Git::default();
    let heads = stage_heads(&git_runner, &root, &info, None).await.unwrap();
    let names = git(
        &root,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat2/pr-checkout",
        ],
    );
    let head_ref = names.lines().find(|name| name.ends_with("/head")).unwrap();
    let replacement = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", head_ref, replacement.trim()]);
    let error = heads.cleanup(&git_runner, &root).await.unwrap_err();
    assert!(matches!(error, ForgeHostError::Partial { .. }), "{error:?}");
    assert_eq!(git(&root, &["rev-parse", head_ref]), replacement);
    git(&root, &["update-ref", head_ref, &heads.target]);
    heads.cleanup(&git_runner, &root).await.unwrap();
}

#[tokio::test]
async fn deleted_fork_branch_does_not_create_remote_or_switch_checkout() {
    let (root, mut info) = unpublished_head("review_checkout_deleted_fork");
    let fork = root.join("fork.git");
    std::fs::create_dir(&fork).unwrap();
    git(&fork, &["init", "--bare", "-q"]);
    git(
        &root,
        &[
            "config",
            &format!("url.file://{}.insteadOf", fork.display()),
            "https://example.test/fork/repo.git",
        ],
    );
    info.is_cross_repository = true;
    info.head_repository_name_with_owner = Some("fork/repo".into());
    let before_head = git(&root, &["rev-parse", "HEAD"]);
    let before_refs = git(&root, &["for-each-ref"]);
    let before_remotes = git(&root, &["remote"]);
    assert!(checkout_local(&Git::default(), &root, &info).await.is_err());
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(&root, &["for-each-ref"]), before_refs);
    assert_eq!(git(&root, &["remote"]), before_remotes);
}

#[tokio::test]
async fn invalid_fork_metadata_leaves_checkout_and_remotes_unchanged() {
    let (root, mut info) = unpublished_head("review_checkout_invalid_fork");
    info.is_cross_repository = true;
    info.head_repository_name_with_owner = Some("../escape".into());
    let before_head = git(&root, &["rev-parse", "HEAD"]);
    let before_refs = git(&root, &["for-each-ref"]);
    let before_remotes = git(&root, &["remote"]);
    assert!(checkout_local(&Git::default(), &root, &info).await.is_err());
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(&root, &["for-each-ref"]), before_refs);
    assert_eq!(git(&root, &["remote"]), before_remotes);
}

#[tokio::test]
async fn lease_race_does_not_leave_a_branch_or_worktree() {
    let (root, info) = unpublished_head("review_checkout_lease_race");
    git(
        &root,
        &["push", "-q", "origin", "source:refs/heads/pr-head"],
    );
    let managed = root.join("managed");
    std::fs::create_dir(&managed).unwrap();
    let common = git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let name = crate::worktree::names::generated_worktree_name("pr-head", common.trim());
    let target = managed.join(root.file_name().unwrap()).join(name);
    let hold = crate::worktree::lease::try_share(&target).unwrap();
    let before = git(&root, &["for-each-ref"]);
    assert!(
        checkout_worktree(
            &Git::default(),
            &root,
            &info,
            &managed,
            std::sync::Arc::new(|_| true)
        )
        .await
        .is_err()
    );
    assert_eq!(git(&root, &["for-each-ref"]), before);
    assert!(!target.exists());
    drop(hold);
}

#[tokio::test]
async fn tracking_ref_failure_rolls_back_created_branch_and_switch() {
    let (root, info) = unpublished_head("review_checkout_tracking_failure");
    git(
        &root,
        &["push", "-q", "origin", "source:refs/heads/pr-head"],
    );
    git(&root, &["update-ref", "-d", "refs/remotes/origin/pr-head"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", "refs/remotes/origin", base.trim()]);
    let before = git(&root, &["for-each-ref"]);
    let error = checkout_local(&Git::default(), &root, &info)
        .await
        .unwrap_err();
    assert!(
        !matches!(error, ForgeHostError::Partial { .. }),
        "rollback should be complete: {error:?}"
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), base);
    assert_eq!(git(&root, &["for-each-ref"]), before);
}

#[tokio::test]
async fn tracking_ref_failure_rolls_back_a_new_fork_remote() {
    let (root, mut info) = unpublished_head("review_checkout_fork_rollback");
    let fork = root.join("fork.git");
    std::fs::create_dir(&fork).unwrap();
    git(&fork, &["init", "--bare", "-q"]);
    git(
        &root,
        &[
            "push",
            "-q",
            fork.to_str().unwrap(),
            "source:refs/heads/pr-head",
        ],
    );
    git(
        &root,
        &[
            "config",
            &format!("url.file://{}.insteadOf", fork.display()),
            "https://example.test/fork/repo.git",
        ],
    );
    info.is_cross_repository = true;
    info.head_repository_name_with_owner = Some("fork/repo".into());
    let base = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", "refs/remotes/fork", base.trim()]);
    let refs = git(&root, &["for-each-ref"]);
    let remotes = git(&root, &["remote"]);
    let error = checkout_local(&Git::default(), &root, &info)
        .await
        .unwrap_err();
    assert!(
        !matches!(error, ForgeHostError::Partial { .. }),
        "rollback should be complete: {error:?}"
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), base);
    assert_eq!(git(&root, &["for-each-ref"]), refs);
    assert_eq!(git(&root, &["remote"]), remotes);
}

#[tokio::test]
async fn rollback_reports_partial_instead_of_deleting_an_advanced_branch() {
    let root = repo("review_checkout_partial");
    let git_runner = Git::default();
    let mut undo = CheckoutUndo::capture(&git_runner, &root).await.unwrap();
    let original = undo.original_head.clone();
    git(&root, &["switch", "-c", "created"]);
    undo.switched_to = Some("created".into());
    undo.created_branch = Some(("created".into(), original));
    std::fs::write(root.join("tracked"), "new work").unwrap();
    git(&root, &["commit", "-qam", "new work"]);
    let advanced = git(&root, &["rev-parse", "created"]);
    let recovery = undo.rollback(&git_runner, &root).await;
    assert!(!recovery.is_empty());
    assert_eq!(git(&root, &["rev-parse", "created"]), advanced);
}

#[tokio::test]
async fn rollback_preserves_ignored_files_created_in_a_new_worktree() {
    let root = repo("review_checkout_rollback_ignored");
    std::fs::write(root.join(".git/info/exclude"), "private\n").unwrap();
    let target = root.join("new-worktree");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "created",
            target.to_str().unwrap(),
        ],
    );
    std::fs::write(target.join("private"), "other actor's data").unwrap();
    let git_runner = Git::default();
    let mut undo = CheckoutUndo::capture(&git_runner, &root).await.unwrap();
    undo.created_worktree = Some(target.clone());
    undo.created_branch = Some((
        "created".into(),
        git(&target, &["rev-parse", "HEAD"]).trim().into(),
    ));
    let recovery = undo.rollback(&git_runner, &root).await;
    assert!(!recovery.is_empty());
    assert_eq!(
        std::fs::read_to_string(target.join("private")).unwrap(),
        "other actor's data"
    );
}

#[tokio::test]
async fn rollback_retains_a_worktree_claimed_by_another_thread() {
    let root = repo("review_checkout_rollback_claimed");
    let target = root.join("new-worktree");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "created",
            target.to_str().unwrap(),
        ],
    );
    let git_runner = Git::default();
    let mut undo = CheckoutUndo::capture(&git_runner, &root).await.unwrap();
    undo.created_worktree = Some(target.clone());
    undo.created_branch = Some((
        "created".into(),
        git(&target, &["rev-parse", "HEAD"]).trim().into(),
    ));
    undo.allowed_worktree = Some(std::sync::Arc::new(|_| false));
    let recovery = undo.rollback(&git_runner, &root).await;
    assert!(!recovery.is_empty());
    assert!(target.join("tracked").exists());
    assert!(branch_exists(&git_runner, &root, "created").await.unwrap());
}

#[path = "pr_checkout_lock_tests.rs"]
mod lock_tests;

fn publish_upstream(root: &Path) {
    git(root, &["push", "-q", "origin", "source:refs/heads/pr-head"]);
}

#[tokio::test]
async fn provenance_unmarked_matching_upstream_local_is_not_reused() {
    let (root, info) = unpublished_head("provenance_local_upstream");
    publish_upstream(&root);
    git(&root, &["branch", "pr-head"]);
    git(&root, &["config", "branch.pr-head.remote", "origin"]);
    git(
        &root,
        &["config", "branch.pr-head.merge", "refs/heads/pr-head"],
    );
    let before = git(&root, &["rev-parse", "pr-head"]);
    let (branch, on_head) = checkout_local(&Git::default(), &root, &info).await.unwrap();
    assert_ne!(branch, "pr-head");
    assert!(on_head);
    assert_eq!(git(&root, &["rev-parse", "pr-head"]), before);
    assert_eq!(
        git(&root, &["config", "branch.pr-head.remote"]).trim(),
        "origin"
    );
    assert_eq!(
        git(
            &root,
            &["config", &format!("branch.{branch}.goatPullRequest")]
        )
        .trim(),
        "example.test/team/repo#7"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn checkout_reuses_allocated_path_through_symlink() {
    let (root, info) = unpublished_head("checkout_symlinked_managed");
    publish_upstream(&root);
    let real = root.join("managed-real");
    let managed = root.join("managed-link");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &managed).unwrap();
    let common = git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let allocated = managed.join(root.file_name().unwrap()).join(
        crate::worktree::names::generated_worktree_name("pr-head", common.trim()),
    );
    let (_, first, _) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    let checked_paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let checked_paths_for_reuse = checked_paths.clone();
    let (_, again, _) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(move |path| {
            checked_paths_for_reuse
                .lock()
                .unwrap()
                .push(path.to_path_buf());
            true
        }),
    )
    .await
    .unwrap();
    let canonical = std::fs::canonicalize(&first).unwrap();
    let checked_paths = checked_paths.lock().unwrap();
    assert!(!checked_paths.is_empty());
    assert!(checked_paths.iter().all(|path| path == &canonical));
    assert_eq!(first, allocated);
    assert_eq!(again, first);
}

#[tokio::test]
async fn provenance_unmarked_matching_upstream_worktree_is_not_reused() {
    let (root, info) = unpublished_head("provenance_unmarked_worktree");
    publish_upstream(&root);
    git(&root, &["branch", "pr-head"]);
    git(&root, &["config", "branch.pr-head.remote", "origin"]);
    git(
        &root,
        &["config", "branch.pr-head.merge", "refs/heads/pr-head"],
    );
    let managed = root.join("managed");
    let common = git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let old_path = managed.join(root.file_name().unwrap()).join(
        crate::worktree::names::generated_worktree_name("pr-head", common.trim()),
    );
    std::fs::create_dir_all(old_path.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            old_path.to_str().unwrap(),
            "pr-head",
        ],
    );
    let before = git(&old_path, &["rev-parse", "HEAD"]);
    let (branch, path, on_head) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    assert_ne!(branch, "pr-head");
    assert_ne!(path, old_path);
    assert!(on_head);
    assert_eq!(git(&old_path, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(
            &root,
            &["config", &format!("branch.{branch}.goatPullRequest")]
        )
        .trim(),
        "example.test/team/repo#7"
    );
    let (again, same_path, _) = checkout_worktree(
        &Git::default(),
        &root,
        &info,
        &managed,
        std::sync::Arc::new(|_| true),
    )
    .await
    .unwrap();
    assert_eq!((again, same_path), (branch, path));
}

#[tokio::test]
async fn provenance_distinguishes_pull_requests_with_the_same_head() {
    let (root, first) = unpublished_head("provenance_shared_head");
    publish_upstream(&root);
    git(&root, &["push", "-q", "origin", "source:refs/pull/8/head"]);
    let mut second = first.clone();
    second.number = NonZeroU32::new(8).unwrap();
    second.url = "https://example.test/team/repo/pull/8".into();
    second.head_ref = "refs/pull/8/head".into();
    let (branch1, _) = checkout_local(&Git::default(), &root, &first)
        .await
        .unwrap();
    let first_head = git(&root, &["rev-parse", &branch1]);
    let (branch2, _) = checkout_local(&Git::default(), &root, &second)
        .await
        .unwrap();
    assert_ne!(branch1, branch2);
    assert_eq!(git(&root, &["rev-parse", &branch1]), first_head);
    assert_eq!(
        git(
            &root,
            &["config", &format!("branch.{branch1}.goatPullRequest")]
        )
        .trim(),
        "example.test/team/repo#7"
    );
    assert_eq!(
        git(
            &root,
            &["config", &format!("branch.{branch2}.goatPullRequest")]
        )
        .trim(),
        "example.test/team/repo#8"
    );
    let (reused, _) = checkout_local(&Git::default(), &root, &first)
        .await
        .unwrap();
    assert_eq!(reused, branch1);
}

#[tokio::test]
async fn orphaned_branch_configuration_is_a_collision_and_survives_later_failure() {
    for key in ["remote", "merge", "goatPullRequest"] {
        for worktree in [false, true] {
            for inject_failure in [false, true] {
                let name = format!("orphan_config_{}_{}_{}", key, worktree, inject_failure);
                let (root, info) = unpublished_head(&name);
                publish_upstream(&root);
                let config_key = format!("branch.pr-head.{key}");
                let value = match key {
                    "remote" => "precious-remote",
                    "merge" => "refs/heads/precious",
                    _ => "other.test/other/repo#99",
                };
                git(&root, &["config", "--add", &config_key, value]);
                let before = git(&root, &["config", "--get-all", &config_key]);
                if inject_failure {
                    git(&root, &["update-ref", "-d", "refs/remotes/origin/pr-head"]);
                    let base = git(&root, &["rev-parse", "HEAD"]);
                    git(&root, &["update-ref", "refs/remotes/origin", base.trim()]);
                }
                let result = if worktree {
                    let managed = root.join("managed");
                    std::fs::create_dir(&managed).unwrap();
                    checkout_worktree(
                        &Git::default(),
                        &root,
                        &info,
                        &managed,
                        std::sync::Arc::new(|_| true),
                    )
                    .await
                    .map(|v| v.0)
                } else {
                    checkout_local(&Git::default(), &root, &info)
                        .await
                        .map(|v| v.0)
                };
                if inject_failure {
                    assert!(result.is_err(), "{name}: {result:?}");
                } else {
                    let branch = result.unwrap_or_else(|error| panic!("{name}: {error:?}"));
                    assert_ne!(branch, "pr-head", "{name}");
                }
                assert_eq!(
                    git(&root, &["config", "--get-all", &config_key]),
                    before,
                    "{name}"
                );
                assert!(
                    !branch_exists(&Git::default(), &root, "pr-head")
                        .await
                        .unwrap(),
                    "{name}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn moving_upstream_between_staged_fetches_refuses_before_mutation() {
    use std::os::unix::fs::PermissionsExt;
    for worktree in [false, true] {
        let (root, mut info) = unpublished_head(&format!("moving_upstream_{worktree}"));
        let fork = root.join("fork.git");
        std::fs::create_dir(&fork).unwrap();
        git(&fork, &["init", "--bare", "-q"]);
        git(
            &root,
            &[
                "push",
                "-q",
                fork.to_str().unwrap(),
                "source:refs/heads/pr-head",
            ],
        );
        git(&root, &["switch", "-q", "source"]);
        std::fs::write(root.join("tracked"), "new head").unwrap();
        git(&root, &["commit", "-qam", "new head"]);
        let new_head = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
        git(
            &root,
            &[
                "push",
                "-q",
                fork.to_str().unwrap(),
                "source:refs/heads/next",
            ],
        );
        git(&root, &["switch", "-q", "-"]);
        info.is_cross_repository = true;
        info.head_repository_name_with_owner = Some("fork/repo".into());
        git(
            &root,
            &[
                "remote",
                "add",
                "fork",
                "https://example.test/fork/repo.git",
            ],
        );
        git(
            &root,
            &[
                "config",
                &format!("url.file://{}.insteadOf", fork.display()),
                "https://example.test/fork/repo.git",
            ],
        );
        let flag = root.join("upstream-fetch-started");
        let wrapper = root.join("upload-pack-wrapper");
        std::fs::write(
            &wrapper,
            format!(
                r#"#!/bin/sh
git --git-dir="$1" update-ref refs/heads/pr-head '{}' || exit 1
: > '{}'
exec git-upload-pack "$@"
"#,
                new_head,
                flag.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(
            &root,
            &[
                "config",
                "remote.fork.uploadpack",
                wrapper.to_str().unwrap(),
            ],
        );
        let refs = git(&root, &["for-each-ref"]);
        let config = git(&root, &["config", "--local", "--list"]);
        let head = git(&root, &["rev-parse", "HEAD"]);
        let result = if worktree {
            let managed = root.join("managed");
            std::fs::create_dir(&managed).unwrap();
            checkout_worktree(
                &Git::default(),
                &root,
                &info,
                &managed,
                std::sync::Arc::new(|_| true),
            )
            .await
            .map(|_| ())
        } else {
            checkout_local(&Git::default(), &root, &info)
                .await
                .map(|_| ())
        };
        assert!(flag.exists(), "upstream fetch must run");
        assert_eq!(
            git(&fork, &["rev-parse", "refs/heads/pr-head"]).trim(),
            new_head
        );
        let error = result.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The pull request head moved while checking out; try again."
        );
        assert_eq!(git(&root, &["for-each-ref"]), refs);
        assert_eq!(git(&root, &["config", "--local", "--list"]), config);
        assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    }
}

#[tokio::test]
async fn provenance_marker_with_extra_empty_value_is_not_an_exact_match() {
    let (root, info) = unpublished_head("provenance_extra_empty_marker");
    publish_upstream(&root);
    git(&root, &["branch", "pr-head"]);
    git(&root, &["config", "branch.pr-head.remote", "origin"]);
    git(
        &root,
        &["config", "branch.pr-head.merge", "refs/heads/pr-head"],
    );
    git(
        &root,
        &[
            "config",
            "--add",
            "branch.pr-head.goatPullRequest",
            "example.test/team/repo#7",
        ],
    );
    git(
        &root,
        &["config", "--add", "branch.pr-head.goatPullRequest", ""],
    );
    let (branch, _) = checkout_local(&Git::default(), &root, &info).await.unwrap();
    assert_ne!(branch, "pr-head");
}
