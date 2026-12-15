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
