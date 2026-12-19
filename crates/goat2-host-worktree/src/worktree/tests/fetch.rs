use super::*;
use crate::worktree::create::RemoteBranch;
use crate::worktree::git::spawn_log;
use crate::worktree::prepare::prepare;

fn advanced_origin(dir: &Path) -> (PathBuf, String) {
    let source = repo(dir, "source");
    sh(dir, &["clone", "-q", "--bare", "source", "origin.git"]);
    sh(dir, &["clone", "-q", "origin.git", "local"]);
    sh(&source, &["commit", "--allow-empty", "-qm", "advance"]);
    sh(&source, &["push", "-q", "../origin.git", "main"]);
    let head = sh(&source, &["rev-parse", "HEAD"]);
    let root = dir.join("local");
    assert_ne!(sh(&root, &["rev-parse", "origin/main"]), head);
    (root, head)
}

fn main_branch() -> RemoteBranch {
    RemoteBranch {
        remote_name: "origin".into(),
        branch_name: "main".into(),
    }
}

fn fetch_count(dir: &Path) -> usize {
    spawn_log::under(dir)
        .iter()
        .filter(|cmd| *cmd == "fetch")
        .count()
}

#[tokio::test]
async fn parallel_fetches_serialize_across_linked_worktrees() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let (root, head) = advanced_origin(dir.path());
    sh(&root, &["worktree", "add", "-q", "--detach", "../linked"]);
    let linked = dir.path().join("linked");
    // Hold the real Git transaction after it locks origin/main. Release it only
    // when the other three calls have queued. Without serialization they race
    // the held ref and fail, even if Git retries internally.
    let fifo = root.join(".git/release");
    let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: NUL-terminated path in this fixture's private directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let mut release = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fifo)
        .unwrap();
    executable(
        &root.join(".git/hooks/reference-transaction"),
        r#"#!/bin/sh
if [ "$1" = prepared ] && grep -q ' refs/remotes/origin/main$'; then
    echo holding-ref >&2
    read -r done < "$(git rev-parse --git-common-dir)/release"
fi
"#,
    );
    let git = Git::default();
    let target = main_branch();
    let ready = tokio::sync::Notify::new();
    let signal = |line: &str| {
        if line == "holding-ref" {
            ready.notify_one();
        }
    };
    let first = fetch_worktree_base_commit(&git, &root, &target, Some(&signal));
    tokio::pin!(first);
    tokio::select! {
        result = &mut first => panic!("Git did not hold the reference: {result:?}"),
        () = ready.notified() => {}
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let queued = |line: &str| {
        if line.starts_with("Waiting for another worktree fetch") {
            tx.send(()).unwrap();
        }
    };
    let others = futures_util::future::try_join_all(
        [&linked, &root, &linked]
            .map(|cwd| fetch_worktree_base_commit(&git, cwd, &target, Some(&queued))),
    );
    tokio::pin!(others);
    tokio::select! {
        result = &mut others => panic!("fetch raced the held transaction: {result:?}"),
        () = async { for _ in 0..3 { rx.recv().await.unwrap(); } } => {}
    }
    assert_eq!(fetch_count(dir.path()), 1);
    writeln!(release, "release").unwrap();
    let (first, others) = tokio::join!(first, others);
    for result in std::iter::once(first.unwrap()).chain(others.unwrap()) {
        assert_eq!(result.unwrap().commit_sha, head);
    }
    assert_eq!(fetch_count(dir.path()), 4);
    assert!(!root.join(".git/refs/remotes/origin/main.lock").exists());
}

#[tokio::test]
async fn fetch_retries_old_value_then_lock_collision_but_not_remote_messages() {
    let dir = tempfile::tempdir().unwrap();
    let (root, head) = advanced_origin(dir.path());
    let wrapper = dir.path().join("git-wrapper");
    executable(
        &wrapper,
        r#"#!/bin/sh
if [ "$1" = fetch ]; then
    if mkdir one 2>/dev/null; then
        echo 'error: fetching ref refs/remotes/origin/main failed: incorrect old value provided' >&2
        exit 1
    elif mkdir two 2>/dev/null; then
        echo "fatal: Unable to create 'refs/remotes/origin/main.lock': File exists" >&2
        exit 1
    fi
fi
exec git "$@"
"#,
    );
    let git = Git::new(&wrapper);
    let fetched = fetch_worktree_base_commit(&git, &root, &main_branch(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched.commit_sha, head);
    assert_eq!(fetch_count(&root), 3);
    executable(
        &wrapper,
        r#"#!/bin/sh
if [ "$1" = fetch ]; then
    echo 'remote: error: cannot lock ref refs/heads/main' >&2
    echo 'fatal: authentication failed' >&2
    exit 128
fi
exec git "$@"
"#,
    );
    let err = fetch_worktree_base_commit(&git, &root, &main_branch(), None)
        .await
        .unwrap_err();
    assert_eq!(err.exit_code, Some(128));
    assert_eq!(fetch_count(&root), 4);
}

#[tokio::test]
async fn fetch_retry_restarts_preparation_after_lock_exhaustion() {
    let dir = tempfile::tempdir().unwrap();
    let (root, head) = advanced_origin(dir.path());
    let git = Git::default();
    let request = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree", "baseRef": "main", "branch": "retry-base", "startFromOrigin": true
        }),
    );
    let lock = root.join(".git/refs/remotes/origin/main.lock");
    std::fs::write(&lock, "other owner").unwrap();
    let failure = prepare(&git, &request).await.unwrap_err();
    assert_eq!(
        failure.reason,
        goat2_contracts::PreparationFailureReason::Fetch
    );
    assert!(failure.can_retry && failure.created.is_none());
    assert_eq!(std::fs::read_to_string(&lock).unwrap(), "other owner");
    assert_eq!(fetch_count(&root), 3);
    assert!(sh(&root, &["branch", "--list", "retry-base"]).is_empty());
    assert_eq!(list_worktrees(&git, "t", &root).await.unwrap().len(), 1);
    std::fs::remove_file(&lock).unwrap();
    let prepared = prepare(&git, &request).await.unwrap();
    assert!(prepared.started_from_origin);
    assert_eq!(sh(&root, &["rev-parse", "retry-base"]), head);
    assert_eq!(fetch_count(&root), 4);
    assert!(!lock.exists());
    let records = list_worktrees(&git, "t", &root).await.unwrap();
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|r| r.locked.is_none()));
}

#[tokio::test]
async fn worktree_strategy_without_base_ref_creates_worktree_from_current_head() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "project");
    sh(&root, &["commit", "--allow-empty", "-qm", "local head"]);
    let head = sh(&root, &["rev-parse", "HEAD"]);
    let git = Git::default();
    let request = prepare_request_for(&root, dir.path(), serde_json::json!({"type": "worktree"}));
    let prepared = prepare(&git, &request).await.unwrap();
    let wt_path = PathBuf::from(prepared.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(sh(&wt_path, &["rev-parse", "HEAD"]), head);
    assert_eq!(prepared.workspace.base_ref.as_deref(), Some("HEAD"));
    assert!(prepared.workspace.managed);
}

#[tokio::test]
async fn prepare_auto_fetches_unfetched_remote_branch_and_commit_sha_base_refs() {
    let dir = tempfile::tempdir().unwrap();
    let source = repo(dir.path(), "source");
    sh(
        dir.path(),
        &["clone", "-q", "--bare", "source", "origin.git"],
    );
    sh(dir.path(), &["clone", "-q", "origin.git", "local"]);
    let root = dir.path().join("local");

    // Push a brand-new PR branch and commit to origin AFTER local cloned (unfetched locally).
    sh(&source, &["checkout", "-qb", "fix/remote-pr"]);
    sh(
        &source,
        &["commit", "--allow-empty", "-qm", "remote pr tip"],
    );
    sh(&source, &["push", "-q", "../origin.git", "fix/remote-pr"]);
    let pr_sha = sh(&source, &["rev-parse", "HEAD"]);

    // Push a second commit on another branch so we can test launching directly by unfetched full SHA.
    sh(&source, &["checkout", "-qb", "fix/sha-target"]);
    sh(
        &source,
        &["commit", "--allow-empty", "-qm", "remote sha target"],
    );
    sh(&source, &["push", "-q", "../origin.git", "fix/sha-target"]);
    let target_sha = sh(&source, &["rev-parse", "HEAD"]);

    // Confirm local does not know either ref or commit yet.
    let git = Git::default();
    assert!(
        git.lenient(
            "test",
            &root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{pr_sha}^{{commit}}")
            ]
        )
        .await
        .unwrap()
        .is_empty()
    );
    assert!(
        git.lenient(
            "test",
            &root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{target_sha}^{{commit}}")
            ]
        )
        .await
        .unwrap()
        .is_empty()
    );

    // 1. Unfetched branch name with startFromOrigin: false must auto-fetch and succeed.
    let branch_req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": "fix/remote-pr",
            "branch": "wt/from-pr-branch",
            "startFromOrigin": false
        }),
    );
    let branch_prepared = prepare(&git, &branch_req).await.unwrap();
    let branch_wt = PathBuf::from(branch_prepared.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(sh(&branch_wt, &["rev-parse", "HEAD"]), pr_sha);

    // 2. Unfetched full commit SHA (with default startFromOrigin) must auto-fetch and succeed.
    let sha_req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": target_sha,
            "branch": "wt/from-remote-sha"
        }),
    );
    let sha_prepared = prepare(&git, &sha_req).await.unwrap();
    let sha_wt = PathBuf::from(sha_prepared.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(sh(&sha_wt, &["rev-parse", "HEAD"]), target_sha);

    // 3. Truly nonexistent ref still fails cleanly with a clear error message.
    let missing_req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": "does-not-exist-anywhere",
            "branch": "wt/missing"
        }),
    );
    let failure = prepare(&git, &missing_req).await.unwrap_err();
    assert_eq!(
        failure.reason,
        goat2_contracts::PreparationFailureReason::Fetch
    );
    assert!(
        failure.error.contains("does-not-exist-anywhere"),
        "{}",
        failure.error
    );
}

#[tokio::test]
async fn prepare_rejects_refspec_injection_without_touching_local_branches() {
    let dir = tempfile::tempdir().unwrap();
    let source = repo(dir.path(), "source");
    sh(
        dir.path(),
        &["clone", "-q", "--bare", "source", "origin.git"],
    );
    sh(dir.path(), &["clone", "-q", "origin.git", "local"]);
    let root = dir.path().join("local");
    let original_main = sh(&root, &["rev-parse", "refs/heads/main"]);

    // Advance source so origin has a distinct commit that a forced refspec would overwrite onto victim.
    sh(&source, &["commit", "--allow-empty", "-qm", "upstream tip"]);
    sh(&source, &["push", "-q", "../origin.git", "main"]);
    let git = Git::default();

    for malicious in [
        "+refs/heads/main:refs/heads/victim",
        "HEAD:refs/heads/victim",
        "+HEAD:refs/heads/main",
        "refs/heads/*:refs/heads/*",
    ] {
        let req = prepare_request_for(
            &root,
            dir.path(),
            serde_json::json!({
                "type": "worktree",
                "baseRef": malicious,
                "branch": "wt/injected",
                "startFromOrigin": false
            }),
        );
        let failure = prepare(&git, &req).await.unwrap_err();
        assert_eq!(
            failure.reason,
            goat2_contracts::PreparationFailureReason::Fetch,
            "{malicious}: {failure:?}"
        );
    }
    assert!(
        sh(&root, &["branch", "--list", "victim"]).is_empty(),
        "malicious baseRef must never create or overwrite refs/heads/victim"
    );
    assert_eq!(
        sh(&root, &["rev-parse", "refs/heads/main"]),
        original_main,
        "malicious baseRef must never overwrite refs/heads/main"
    );
    assert_eq!(
        fetch_count(&root),
        0,
        "refspec inputs must not invoke git fetch"
    );
}

#[tokio::test]
async fn prepare_refuses_stale_tracking_ref_when_remote_branch_was_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let source = repo(dir.path(), "source");
    sh(
        dir.path(),
        &["clone", "-q", "--bare", "source", "origin.git"],
    );
    // Create and push `topic`, fetch it into local (without creating local refs/heads/topic),
    // then delete `topic` on the remote so only stale refs/remotes/origin/topic remains.
    sh(&source, &["checkout", "-qb", "topic"]);
    sh(&source, &["commit", "--allow-empty", "-qm", "stale tip"]);
    sh(&source, &["push", "-q", "../origin.git", "topic"]);
    sh(dir.path(), &["clone", "-q", "origin.git", "local"]);
    let root = dir.path().join("local");
    sh(
        &root,
        &[
            "fetch",
            "-q",
            "origin",
            "+refs/heads/topic:refs/remotes/origin/topic",
        ],
    );
    assert!(sh(&root, &["branch", "--list", "topic"]).is_empty());
    assert!(
        !sh(
            &root,
            &["rev-parse", "--verify", "refs/remotes/origin/topic"]
        )
        .is_empty()
    );

    sh(&source, &["checkout", "-q", "main"]);
    sh(
        &source,
        &["push", "-q", "../origin.git", "--delete", "topic"],
    );

    let git = Git::default();
    let req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": "topic",
            "branch": "wt/from-deleted-remote",
            "startFromOrigin": true
        }),
    );
    let failure = prepare(&git, &req).await.unwrap_err();
    assert_eq!(
        failure.reason,
        goat2_contracts::PreparationFailureReason::Fetch
    );
    assert!(
        failure.error.contains("origin/topic") && failure.error.contains("not found"),
        "{}",
        failure.error
    );
    assert!(sh(&root, &["branch", "--list", "wt/from-deleted-remote"]).is_empty());
}

#[tokio::test]
async fn prepare_refuses_stale_primary_remote_tracking_ref_and_supports_local_tags() {
    let dir = tempfile::tempdir().unwrap();
    let source = repo(dir.path(), "source");
    sh(
        dir.path(),
        &["clone", "-q", "--bare", "source", "upstream.git"],
    );
    sh(&source, &["checkout", "-qb", "topic"]);
    sh(&source, &["commit", "--allow-empty", "-qm", "upstream tip"]);
    sh(&source, &["push", "-q", "../upstream.git", "topic"]);
    sh(
        dir.path(),
        &["clone", "-q", "-o", "upstream", "upstream.git", "local"],
    );
    let root = dir.path().join("local");
    sh(
        &root,
        &[
            "fetch",
            "-q",
            "upstream",
            "+refs/heads/topic:refs/remotes/upstream/topic",
        ],
    );
    sh(&root, &["tag", "v1.0"]);
    let tag_sha = sh(&root, &["rev-parse", "v1.0^{commit}"]);

    // Delete `topic` on the sole non-origin remote `upstream`, leaving stale refs/remotes/upstream/topic.
    sh(&source, &["checkout", "-q", "main"]);
    sh(
        &source,
        &["push", "-q", "../upstream.git", "--delete", "topic"],
    );

    let git = Git::default();
    let stale_req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": "topic",
            "branch": "wt/from-deleted-upstream",
            "startFromOrigin": true
        }),
    );
    let failure = prepare(&git, &stale_req).await.unwrap_err();
    assert_eq!(
        failure.reason,
        goat2_contracts::PreparationFailureReason::Fetch
    );
    assert!(
        failure.error.contains("upstream/topic"),
        "{}",
        failure.error
    );

    // Local tag still succeeds with default startFromOrigin: true even when not a remote branch.
    let tag_req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": "v1.0",
            "branch": "wt/from-local-tag"
        }),
    );
    let prepared = prepare(&git, &tag_req).await.unwrap();
    let wt_path = PathBuf::from(prepared.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(sh(&wt_path, &["rev-parse", "HEAD"]), tag_sha);

    // Qualified refs/remotes/upstream/<branch> resolves to upstream, even when origin also exists.
    sh(&source, &["checkout", "-qb", "upstream-only"]);
    sh(
        &source,
        &["commit", "--allow-empty", "-qm", "upstream only"],
    );
    sh(&source, &["push", "-q", "../upstream.git", "upstream-only"]);
    let upstream_only_sha = sh(&source, &["rev-parse", "HEAD"]);
    sh(
        dir.path(),
        &["clone", "-q", "--bare", "source", "origin.git"],
    );
    sh(&root, &["remote", "add", "origin", "../origin.git"]);
    let qualified_req = prepare_request_for(
        &root,
        dir.path(),
        serde_json::json!({
            "type": "worktree",
            "baseRef": "refs/remotes/upstream/upstream-only",
            "branch": "wt/from-qualified-upstream",
            "startFromOrigin": true
        }),
    );
    let qualified = prepare(&git, &qualified_req).await.unwrap();
    let qualified_wt = PathBuf::from(qualified.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(sh(&qualified_wt, &["rev-parse", "HEAD"]), upstream_only_sha);
}
