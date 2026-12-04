use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::VcsStatusUpdateKind;
use notify::event::{CreateKind, DataChange, ModifyKind, RenameMode};
use notify::{Event, EventKind};
use tokio::sync::watch;

use super::{VcsStatusBroadcaster, VcsStatusSubscription, VcsStatusUpdate};
use crate::forge::git_actions::isolated_fetch::UpstreamFetchCoordinator;
use crate::forge::vcs_watcher::{RepoPaths, WatchEventClass, classify_status_event};
use crate::worktree::git::Git;

fn run_git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "goat-test@example.com")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "goat-test@example.com")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.name", "GOAT Test"]);
    run_git(dir, &["config", "user.email", "goat-test@example.com"]);
    std::fs::create_dir_all(dir.join("src/nested")).unwrap();
    std::fs::write(dir.join("src/nested/file.txt"), "aaa\n").unwrap();
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "initial"]);
}

async fn recv_until(
    sub: &mut VcsStatusSubscription,
    timeout: Duration,
    mut pred: impl FnMut(&VcsStatusUpdate) -> bool,
) -> VcsStatusUpdate {
    tokio::time::timeout(timeout, async {
        loop {
            let update = sub.recv().await.expect("subscription remained open");
            if pred(&update) {
                return update;
            }
        }
    })
    .await
    .expect("timed out waiting for expected VcsStatusUpdate")
}

#[test]
fn classify_status_event_ignores_git_objects_logs_and_build_dirs() {
    let root = Path::new("/repo");
    let repo = RepoPaths {
        worktree_root: root.to_path_buf(),
        git_dir: root.join(".git"),
        git_common_dir: root.join(".git"),
    };
    let make = |kind: EventKind, p: &str| Event {
        kind,
        paths: vec![root.join(p)],
        attrs: Default::default(),
    };

    // Ignored: .git/objects (including isolated_fetch quarantine), logs, FETCH_HEAD, target, node_modules.
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Create(CreateKind::File),
                ".git/objects/tmp_objdir-goat-123/pack/pack-abc.idx"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Ignore
    );
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                ".git/logs/HEAD"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Ignore
    );
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                ".git/FETCH_HEAD"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Ignore
    );
    assert_eq!(
        classify_status_event(
            &make(EventKind::Create(CreateKind::File), "target/debug/bin"),
            root,
            Some(&repo),
        ),
        WatchEventClass::Ignore
    );
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Create(CreateKind::File),
                "node_modules/pkg/index.js"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Ignore
    );

    // Remote ref updates classify as RemoteRef (so unchanged reads don't spuriously emit).
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                ".git/refs/remotes/origin/main"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::RemoteRef
    );

    // Local worktree edits and .git HEAD/index/refs/heads classify as Local.
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                "src/nested/file.txt"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Local
    );
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Name(RenameMode::Any)),
                ".git/HEAD.lock"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Local
    );
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                ".git/refs/heads/feat/live"
            ),
            root,
            Some(&repo),
        ),
        WatchEventClass::Local
    );
}

#[tokio::test]
async fn subdir_edit_same_line_count_edit_and_new_subdir_push_live_revisions() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());

    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::new(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
    );

    let mut sub = broadcaster
        .subscribe_status(dir.path(), true)
        .await
        .expect("subscribe_status");
    let initial = sub.take_initial().expect("initial snapshot");
    assert!(initial.status.is_repo);
    assert!(!initial.status.has_working_tree_changes);
    assert_eq!(broadcaster.active_status_count(), 1);

    // Edit file in nested subdir: 1 insertion, 1 deletion.
    std::fs::write(dir.path().join("src/nested/file.txt"), "bbb\n").unwrap();
    let first_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > initial.revision && u.status.has_working_tree_changes
    })
    .await;
    assert_eq!(first_edit.kind, VcsStatusUpdateKind::Local);
    assert_eq!(first_edit.status.working_tree.insertions, 1);
    assert_eq!(first_edit.status.working_tree.deletions, 1);

    // Same-line-count edit ("bbb\n" -> "ccc\n"): counts stay identical (1+/1-), revision MUST bump!
    std::fs::write(dir.path().join("src/nested/file.txt"), "ccc\n").unwrap();
    let second_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > first_edit.revision
    })
    .await;
    assert_eq!(second_edit.kind, VcsStatusUpdateKind::Local);
    assert_eq!(second_edit.status.working_tree.insertions, 1);
    assert_eq!(second_edit.status.working_tree.deletions, 1);

    // Brand-new nested directory created after subscribe (tests dynamic Linux dir watches too).
    // `git status --untracked-files=normal` reports a new untracked directory as `src/brand/`.
    std::fs::create_dir_all(dir.path().join("src/brand/new/deep")).unwrap();
    std::fs::write(dir.path().join("src/brand/new/deep/added.txt"), "hello\n").unwrap();
    let added = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > second_edit.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path.starts_with("src/brand/"))
    })
    .await;
    assert!(added.status.has_working_tree_changes);

    // Stage the new deep file, then edit it in place to prove watches track nested files inside
    // directories created after subscription start.
    run_git(dir.path(), &["add", "src/brand/new/deep/added.txt"]);
    let staged = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > added.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path == "src/brand/new/deep/added.txt")
    })
    .await;
    std::fs::write(
        dir.path().join("src/brand/new/deep/added.txt"),
        "hello\nworld\n",
    )
    .unwrap();
    let nested_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > staged.revision && u.status.working_tree.insertions >= 3
    })
    .await;
    assert!(nested_edit.status.has_working_tree_changes);

    drop(sub);
    assert_eq!(broadcaster.active_status_count(), 0);
}

#[tokio::test]
async fn cli_git_stage_commit_and_branch_checkout_stream_status_and_branch() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());

    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::new(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
    );

    let mut status_sub = broadcaster
        .subscribe_status(dir.path(), false)
        .await
        .unwrap();
    let initial_status = status_sub.take_initial().unwrap();
    assert_eq!(initial_status.status.ref_name.as_deref(), Some("main"));

    let mut branch_sub = broadcaster.subscribe_branch(dir.path()).await.unwrap();
    let initial_branch = branch_sub.take_initial().unwrap();
    assert_eq!(initial_branch.ref_name.as_deref(), Some("main"));
    assert!(initial_branch.is_repo);

    // Modify, stage, and commit via external CLI git.
    std::fs::write(dir.path().join("src/nested/file.txt"), "committed\n").unwrap();
    let dirty = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.status.has_working_tree_changes
    })
    .await;

    run_git(dir.path(), &["add", "src/nested/file.txt"]);
    run_git(dir.path(), &["commit", "-m", "cli commit"]);
    let clean = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.revision > dirty.revision && !u.status.has_working_tree_changes
    })
    .await;
    assert!(!clean.status.has_working_tree_changes);

    // Switch branches via external CLI git -> both status and branch streams update live.
    run_git(dir.path(), &["checkout", "-b", "feat/live-branch"]);
    let switched_status = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.status.ref_name.as_deref() == Some("feat/live-branch")
    })
    .await;
    assert_eq!(
        switched_status.status.ref_name.as_deref(),
        Some("feat/live-branch")
    );

    let switched_branch = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let b = branch_sub.recv().await.expect("branch stream open");
            if b.ref_name.as_deref() == Some("feat/live-branch") {
                return b;
            }
        }
    })
    .await
    .expect("timed out waiting for VcsBranchUpdate");
    assert!(switched_branch.is_repo);

    drop(status_sub);
    drop(branch_sub);
    assert_eq!(broadcaster.active_status_count(), 0);
    assert_eq!(broadcaster.active_branch_count(), 0);
}

#[tokio::test]
async fn automatic_fetch_interval_lifecycle_enables_disables_and_manual_refreshes() {
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("origin.git");
    let work = tmp.path().join("work");
    let peer = tmp.path().join("peer");
    std::fs::create_dir_all(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "-b", "main"]);

    run_git(
        tmp.path(),
        &["clone", bare.to_str().unwrap(), work.to_str().unwrap()],
    );
    run_git(&work, &["config", "user.name", "GOAT Test"]);
    run_git(&work, &["config", "user.email", "goat-test@example.com"]);
    std::fs::write(work.join("README.md"), "v1\n").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "v1"]);
    run_git(&work, &["push", "-u", "origin", "main"]);

    run_git(
        tmp.path(),
        &["clone", bare.to_str().unwrap(), peer.to_str().unwrap()],
    );
    run_git(&peer, &["config", "user.name", "Peer"]);
    run_git(&peer, &["config", "user.email", "peer@example.com"]);

    let (interval_tx, interval_rx) = watch::channel(150u32);
    let broadcaster = VcsStatusBroadcaster::new(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
    );

    let mut sub = broadcaster.subscribe_status(&work, false).await.unwrap();
    let initial = sub.take_initial().unwrap();
    assert_eq!(initial.status.behind_count, 0);

    // 1. Peer pushes commit #1 -> automatic scheduler fetches and pushes behind_count == 1.
    std::fs::write(peer.join("README.md"), "v2\n").unwrap();
    run_git(&peer, &["add", "."]);
    run_git(&peer, &["commit", "-m", "v2"]);
    run_git(&peer, &["push", "origin", "main"]);

    let behind_1 = recv_until(&mut sub, Duration::from_secs(6), |u| {
        u.status.behind_count == 1
    })
    .await;
    assert_eq!(behind_1.kind, VcsStatusUpdateKind::Remote);

    // 2. Disable automatic fetching (interval = 0): zero additional automatic ticks run.
    interval_tx.send(0).unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    let ticks_at_disable = broadcaster.auto_fetch_tick_count();

    std::fs::write(peer.join("README.md"), "v3\n").unwrap();
    run_git(&peer, &["add", "."]);
    run_git(&peer, &["commit", "-m", "v3"]);
    run_git(&peer, &["push", "origin", "main"]);

    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(
        broadcaster.auto_fetch_tick_count(),
        ticks_at_disable,
        "automatic_git_fetch_interval == 0 must not run automatic fetches"
    );

    // 3. Explicit manual refresh STILL fetches when interval == 0 and broadcasts behind_count == 2.
    let manual = broadcaster
        .refresh_upstream_now(&work, false)
        .await
        .expect("manual refresh_upstream_now");
    assert_eq!(manual.behind_count, 2);
    let behind_2 = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.status.behind_count == 2
    })
    .await;
    assert_eq!(behind_2.kind, VcsStatusUpdateKind::Remote);

    // 4. Re-enabling automatic fetching immediately resumes polling and picks up commit #3.
    std::fs::write(peer.join("README.md"), "v4\n").unwrap();
    run_git(&peer, &["add", "."]);
    run_git(&peer, &["commit", "-m", "v4"]);
    run_git(&peer, &["push", "origin", "main"]);

    interval_tx.send(150).unwrap();
    let behind_3 = recv_until(&mut sub, Duration::from_secs(6), |u| {
        u.status.behind_count == 3
    })
    .await;
    assert_eq!(behind_3.kind, VcsStatusUpdateKind::Remote);
    assert!(broadcaster.auto_fetch_tick_count() > ticks_at_disable);

    // 5. Dropping last subscriber tears down poller and watchers completely.
    drop(sub);
    assert_eq!(broadcaster.active_status_count(), 0);
}
