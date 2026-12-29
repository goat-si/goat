use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::VcsStatusUpdateKind;
use notify::event::{CreateKind, DataChange, ModifyKind, RenameMode};
use notify::{Event, EventKind};
use tokio::sync::watch;

use super::{
    BranchSnapshotState, VcsBranchUpdate, VcsStatusBroadcaster, VcsStatusSubscription,
    VcsStatusUpdate, commit_initial_branch,
};
use crate::forge::git_actions::GitActionError;
use crate::forge::git_actions::isolated_fetch::UpstreamFetchCoordinator;
use crate::forge::vcs_broadcaster_loops::retry_status_read;
use crate::forge::vcs_noisy_policy::{NoisyDirMap, NoisyDirPolicy};
use crate::forge::vcs_watcher::{
    RepoPaths, WatchEventClass, WatcherBundle, classify_status_event, install_status_watches,
    status_watches_need_upgrade,
};
use crate::worktree::git::Git;

pub(super) const LIVE_EVENT_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn run_git(cwd: &Path, args: &[&str]) {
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

pub(super) fn init_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.name", "GOAT Test"]);
    run_git(dir, &["config", "user.email", "goat-test@example.com"]);
    std::fs::create_dir_all(dir.join("src/nested")).unwrap();
    std::fs::write(dir.join("src/nested/file.txt"), "aaa\n").unwrap();
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "initial"]);
}

pub(super) async fn recv_until(
    sub: &mut VcsStatusSubscription,
    timeout: Duration,
    mut pred: impl FnMut(&VcsStatusUpdate) -> bool,
) -> VcsStatusUpdate {
    let mut seen = Vec::new();
    match tokio::time::timeout(timeout, async {
        loop {
            let update = sub.recv().await.expect("subscription remained open");
            if pred(&update) {
                return update;
            }
            seen.push((
                update.revision,
                update.kind,
                update.status.has_working_tree_changes,
                update.status.ref_name.clone(),
                update.status.working_tree.files.len(),
            ));
        }
    })
    .await
    {
        Ok(update) => update,
        Err(elapsed) => panic!(
            "timed out waiting for expected VcsStatusUpdate after {timeout:?} ({elapsed:?}); seen={seen:?}"
        ),
    }
}

// Exercise the worktree-to-status path before the single-shot edits under test. Rewriting the
// probe makes progress even if the watcher starts delivering later than the subscription barrier.
async fn wait_worktree_status_live(sub: &mut VcsStatusSubscription, dir: &Path) -> VcsStatusUpdate {
    let probe = dir.join("goat-live-status-probe.txt");
    tokio::time::timeout(LIVE_EVENT_TIMEOUT, async {
        let mut sequence = 0u64;
        loop {
            std::fs::write(&probe, format!("{sequence}\n")).unwrap();
            sequence += 1;
            if let Ok(update) = tokio::time::timeout(Duration::from_millis(250), sub.recv()).await {
                let update = update.expect("status subscription remained open");
                if update
                    .status
                    .working_tree
                    .files
                    .iter()
                    .any(|file| file.path == "goat-live-status-probe.txt")
                {
                    break;
                }
            }
        }
    })
    .await
    .expect("worktree watcher did not publish the probe");
    std::fs::remove_file(probe).unwrap();
    recv_until(sub, LIVE_EVENT_TIMEOUT, |update| {
        !update.status.has_working_tree_changes
    })
    .await
}

#[test]
fn classify_status_event_ignores_git_objects_logs_and_respects_git_aware_noisy_policies() {
    let root = Path::new("/repo");
    let repo = RepoPaths {
        worktree_root: root.to_path_buf(),
        git_dir: root.join(".git"),
        git_common_dir: root.join(".git"),
    };
    let mut policies: NoisyDirMap = HashMap::new();
    policies.insert(PathBuf::from("target"), NoisyDirPolicy::IgnoreAll);
    policies.insert(PathBuf::from("dist"), NoisyDirPolicy::WatchAll);
    policies.insert(
        PathBuf::from("build"),
        NoisyDirPolicy::TrackedOnly {
            tracked_files: HashSet::from([PathBuf::from("build/keep.txt")]),
            tracked_ancestors: HashSet::from([PathBuf::from("build")]),
        },
    );

    let make = |kind: EventKind, p: &str| Event {
        kind,
        paths: vec![root.join(p)],
        attrs: Default::default(),
    };

    // Ignored: .git/objects (including isolated_fetch quarantine), logs, FETCH_HEAD, git-ignored target.
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Create(CreateKind::File),
                ".git/objects/tmp_objdir-goat-123/pack/pack-abc.idx"
            ),
            root,
            Some(&repo),
            &policies,
        )
        .class,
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
            &policies,
        )
        .class,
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
            &policies,
        )
        .class,
        WatchEventClass::Ignore
    );
    assert_eq!(
        classify_status_event(
            &make(EventKind::Create(CreateKind::File), "target/debug/bin"),
            root,
            Some(&repo),
            &policies,
        )
        .class,
        WatchEventClass::Ignore
    );

    // Git-aware noisy policies: unignored dist -> Local; tracked file inside ignored build -> Local;
    // untracked build noise -> Ignore; uncached node_modules -> queued for policy resolution.
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                "dist/config.json"
            ),
            root,
            Some(&repo),
            &policies,
        )
        .class,
        WatchEventClass::Local
    );
    assert_eq!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                "build/keep.txt"
            ),
            root,
            Some(&repo),
            &policies,
        )
        .class,
        WatchEventClass::Local
    );
    assert_eq!(
        classify_status_event(
            &make(EventKind::Create(CreateKind::File), "build/noise.o"),
            root,
            Some(&repo),
            &policies,
        )
        .class,
        WatchEventClass::Ignore
    );
    let uncached = classify_status_event(
        &make(
            EventKind::Create(CreateKind::File),
            "node_modules/pkg/index.js",
        ),
        root,
        Some(&repo),
        &policies,
    );
    assert_eq!(uncached.class, WatchEventClass::Ignore);
    assert_eq!(
        uncached.unknown_noisy,
        vec![(
            PathBuf::from("node_modules"),
            PathBuf::from("node_modules/pkg/index.js")
        )]
    );

    // .gitignore and .git/index invalidate the noisy policy cache.
    assert!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                ".gitignore"
            ),
            root,
            Some(&repo),
            &policies,
        )
        .invalidate_noisy_cache
    );
    assert!(
        classify_status_event(
            &make(
                EventKind::Modify(ModifyKind::Name(RenameMode::Any)),
                ".git/index.lock"
            ),
            root,
            Some(&repo),
            &policies,
        )
        .invalidate_noisy_cache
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
            &policies,
        )
        .class,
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
            &policies,
        )
        .class,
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
            &policies,
        )
        .class,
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
            &policies,
        )
        .class,
        WatchEventClass::Local
    );
}

#[test]
fn load_initial_branch_does_not_overwrite_newer_debouncer_update() {
    let snapshot = Mutex::new(BranchSnapshotState::default());
    let start_gen = snapshot.lock().unwrap().generation;

    // Simulate run_branch_debouncer observing a checkout while load_initial_branch was reading.
    {
        let mut snap = snapshot.lock().unwrap();
        snap.generation = snap.generation.saturating_add(1).max(1);
        snap.last_branch = Some(VcsBranchUpdate {
            ref_name: Some("feat/new".to_owned()),
            is_repo: true,
        });
    }

    let returned = commit_initial_branch(
        &snapshot,
        start_gen,
        VcsBranchUpdate {
            ref_name: Some("main".to_owned()),
            is_repo: true,
        },
    );
    assert_eq!(returned.ref_name.as_deref(), Some("feat/new"));
    assert_eq!(
        snapshot
            .lock()
            .unwrap()
            .last_branch
            .as_ref()
            .and_then(|b| b.ref_name.as_deref()),
        Some("feat/new")
    );
}

#[tokio::test]
async fn clean_repo_local_replay_emits_no_spurious_status_update() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());

    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::new(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
    );

    let mut sub = broadcaster
        .subscribe_status(dir.path(), false)
        .await
        .expect("subscribe_status");
    let initial = sub.take_initial().expect("initial snapshot");
    assert!(initial.status.is_repo);
    assert!(!initial.status.has_working_tree_changes);

    let initial = wait_worktree_status_live(&mut sub, dir.path()).await;

    // Simulate a delayed local watcher replay (e.g. macOS FSEvents delivering pre-subscribe
    // setup events after `FSEventStreamStart`) while the repository is clean and unchanged.
    broadcaster.notify_mutation(dir.path());
    assert!(
        tokio::time::timeout(Duration::from_millis(400), sub.recv())
            .await
            .is_err(),
        "local replay on an unchanged clean repo must not emit spurious VcsStatusChanged updates"
    );

    // Dirty edits — including same-line-count edits — must still advance revision live.
    std::fs::write(dir.path().join("src/nested/file.txt"), "bbb\n").unwrap();
    let dirty = recv_until(&mut sub, Duration::from_secs(30), |u| {
        u.revision > initial.revision
            && u.kind == VcsStatusUpdateKind::Local
            && u.status.has_working_tree_changes
    })
    .await;

    std::fs::write(dir.path().join("src/nested/file.txt"), "ccc\n").unwrap();
    let same_line_edit = recv_until(&mut sub, Duration::from_secs(30), |u| {
        u.revision > dirty.revision
            && u.kind == VcsStatusUpdateKind::Local
            && u.status.has_working_tree_changes
    })
    .await;
    assert_eq!(same_line_edit.status.working_tree.insertions, 1);
    assert_eq!(same_line_edit.status.working_tree.deletions, 1);

    // Transitioning dirty -> clean via commit must still emit immediately.
    run_git(dir.path(), &["add", "src/nested/file.txt"]);
    run_git(dir.path(), &["commit", "-m", "clean again"]);
    let cleaned = recv_until(&mut sub, Duration::from_secs(30), |u| {
        u.revision > same_line_edit.revision && !u.status.has_working_tree_changes
    })
    .await;
    assert!(!cleaned.status.has_working_tree_changes);

    // A subsequent local replay on the newly clean repo must again emit nothing.
    broadcaster.notify_mutation(dir.path());
    assert!(
        tokio::time::timeout(Duration::from_millis(400), sub.recv())
            .await
            .is_err(),
        "local replay after returning to a clean repo must not emit spurious updates"
    );

    drop(sub);
    assert_eq!(broadcaster.active_status_count(), 0);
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
    let initial = wait_worktree_status_live(&mut sub, dir.path()).await;

    // Edit file in nested subdir: 1 insertion, 1 deletion.
    std::fs::write(dir.path().join("src/nested/file.txt"), "bbb\n").unwrap();
    let first_edit = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > initial.revision
            && u.kind == VcsStatusUpdateKind::Local
            && u.status.has_working_tree_changes
    })
    .await;
    assert_eq!(first_edit.kind, VcsStatusUpdateKind::Local);
    assert_eq!(first_edit.status.working_tree.insertions, 1);
    assert_eq!(first_edit.status.working_tree.deletions, 1);

    // Same-line-count edit ("bbb\n" -> "ccc\n"): counts stay identical (1+/1-), revision MUST bump!
    std::fs::write(dir.path().join("src/nested/file.txt"), "ccc\n").unwrap();
    let second_edit = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > first_edit.revision
            && u.kind == VcsStatusUpdateKind::Local
            && u.status.has_working_tree_changes
    })
    .await;
    assert_eq!(second_edit.kind, VcsStatusUpdateKind::Local);
    assert_eq!(second_edit.status.working_tree.insertions, 1);
    assert_eq!(second_edit.status.working_tree.deletions, 1);

    // Brand-new nested directory created after subscribe (tests dynamic Linux dir watches too).
    // `git status --untracked-files=normal` reports a new untracked directory as `src/brand/`.
    std::fs::create_dir_all(dir.path().join("src/brand/new/deep")).unwrap();
    std::fs::write(dir.path().join("src/brand/new/deep/added.txt"), "hello\n").unwrap();
    let added = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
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
    let staged = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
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
    let nested_edit = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > staged.revision && u.status.working_tree.insertions >= 3
    })
    .await;
    assert!(nested_edit.status.has_working_tree_changes);

    drop(sub);
    assert_eq!(broadcaster.active_status_count(), 0);
}

#[tokio::test]
async fn tracked_files_under_common_build_dir_names_refresh_live_while_ignored_build_dirs_stay_quiet()
 {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    std::fs::write(dir.path().join(".gitignore"), "target/\nbuild/\n").unwrap();
    std::fs::create_dir_all(dir.path().join("dist")).unwrap();
    std::fs::write(dir.path().join("dist/config.json"), "{\"v\":1}\n").unwrap();
    std::fs::create_dir_all(dir.path().join("build/nested")).unwrap();
    std::fs::write(dir.path().join("build/nested/force_tracked.txt"), "v1\n").unwrap();
    std::fs::create_dir_all(dir.path().join("target/debug")).unwrap();
    run_git(dir.path(), &["add", ".gitignore", "dist/config.json"]);
    run_git(dir.path(), &["add", "-f", "build/nested/force_tracked.txt"]);
    run_git(dir.path(), &["commit", "-m", "add tracked dist and build"]);

    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::new(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
    );

    let mut sub = broadcaster
        .subscribe_status(dir.path(), false)
        .await
        .expect("subscribe_status");
    let initial = sub.take_initial().expect("initial snapshot");
    assert!(!initial.status.has_working_tree_changes);
    let initial = wait_worktree_status_live(&mut sub, dir.path()).await;

    // 1. Writes inside git-ignored build outputs produce zero spurious refreshes.
    std::fs::write(dir.path().join("target/debug/noise.bin"), "ignored").unwrap();
    std::fs::write(dir.path().join("build/nested/ignored.o"), "ignored").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(350), sub.recv())
            .await
            .is_err(),
        "git-ignored build output should not trigger spurious VcsStatusChanged updates"
    );

    // 2. Editing a tracked file inside unignored `dist/` refreshes live.
    std::fs::write(dir.path().join("dist/config.json"), "{\"v\":2}\n").unwrap();
    let dist_edit = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > initial.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path == "dist/config.json")
    })
    .await;
    assert_eq!(dist_edit.kind, VcsStatusUpdateKind::Local);

    // 3. Editing a force-tracked file inside `.gitignore`d `build/` refreshes live.
    std::fs::write(dir.path().join("build/nested/force_tracked.txt"), "v2\n").unwrap();
    let build_edit = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > dist_edit.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path == "build/nested/force_tracked.txt")
    })
    .await;
    assert_eq!(build_edit.kind, VcsStatusUpdateKind::Local);

    // 4. Creating an unignored `node_modules/` fixture after subscribe dynamically resolves WatchAll.
    std::fs::create_dir_all(dir.path().join("node_modules")).unwrap();
    std::fs::write(dir.path().join("node_modules/fixture.json"), "{}\n").unwrap();
    let nm_edit = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > build_edit.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path.starts_with("node_modules/"))
    })
    .await;
    assert!(nm_edit.status.has_working_tree_changes);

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
    let _ = wait_worktree_status_live(&mut status_sub, dir.path()).await;

    // Prove the separate branch watcher publishes before relying on a single checkout below.
    run_git(dir.path(), &["branch", "goat-live-branch-probe"]);
    tokio::time::timeout(LIVE_EVENT_TIMEOUT, async {
        loop {
            run_git(dir.path(), &["checkout", "main"]);
            run_git(dir.path(), &["checkout", "goat-live-branch-probe"]);
            if let Ok(update) =
                tokio::time::timeout(Duration::from_millis(250), branch_sub.recv()).await
                && update.expect("branch stream open").ref_name.as_deref()
                    == Some("goat-live-branch-probe")
            {
                break;
            }
        }
    })
    .await
    .expect("branch watcher did not publish the probe checkout");
    run_git(dir.path(), &["checkout", "main"]);
    tokio::time::timeout(LIVE_EVENT_TIMEOUT, async {
        loop {
            if branch_sub
                .recv()
                .await
                .expect("branch stream open")
                .ref_name
                .as_deref()
                == Some("main")
            {
                break;
            }
        }
    })
    .await
    .expect("branch watcher did not publish the restored branch");

    // Modify, stage, and commit via external CLI git.
    std::fs::write(dir.path().join("src/nested/file.txt"), "committed\n").unwrap();
    let dirty = recv_until(&mut status_sub, LIVE_EVENT_TIMEOUT, |u| {
        u.status.has_working_tree_changes
    })
    .await;

    run_git(dir.path(), &["add", "src/nested/file.txt"]);
    run_git(dir.path(), &["commit", "-m", "cli commit"]);
    let clean = recv_until(&mut status_sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > dirty.revision && !u.status.has_working_tree_changes
    })
    .await;
    assert!(!clean.status.has_working_tree_changes);

    // Switch branches via external CLI git -> both status and branch streams update live.
    run_git(dir.path(), &["checkout", "-b", "feat/live-branch"]);
    let switched_status = recv_until(&mut status_sub, LIVE_EVENT_TIMEOUT, |u| {
        u.status.ref_name.as_deref() == Some("feat/live-branch")
    })
    .await;
    assert_eq!(
        switched_status.status.ref_name.as_deref(),
        Some("feat/live-branch")
    );

    let switched_branch = tokio::time::timeout(LIVE_EVENT_TIMEOUT, async {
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

    let behind_1 = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.kind == VcsStatusUpdateKind::Remote && u.status.behind_count == 1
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
    let behind_2 = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.kind == VcsStatusUpdateKind::Remote && u.status.behind_count == 2
    })
    .await;
    assert_eq!(behind_2.kind, VcsStatusUpdateKind::Remote);

    // 4. Re-enabling automatic fetching immediately resumes polling and picks up commit #3.
    std::fs::write(peer.join("README.md"), "v4\n").unwrap();
    run_git(&peer, &["add", "."]);
    run_git(&peer, &["commit", "-m", "v4"]);
    run_git(&peer, &["push", "origin", "main"]);

    interval_tx.send(150).unwrap();
    let behind_3 = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.kind == VcsStatusUpdateKind::Remote && u.status.behind_count == 3
    })
    .await;
    assert_eq!(behind_3.kind, VcsStatusUpdateKind::Remote);
    assert!(broadcaster.auto_fetch_tick_count() > ticks_at_disable);

    // 5. Dropping last subscriber tears down poller and watchers completely.
    drop(sub);
    assert_eq!(broadcaster.active_status_count(), 0);
}

#[tokio::test]
async fn transient_git_failed_status_read_retries_instead_of_dropping_update() {
    let (_tx, mut shutdown_rx) = watch::channel(false);
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts_ref = Arc::clone(&attempts);
    let result = retry_status_read(&mut shutdown_rx, Duration::from_millis(1), move || {
        let n = attempts_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async move {
            if n < 2 {
                Err(GitActionError::GitFailed("transient status error".into()))
            } else {
                Ok("recovered")
            }
        }
    })
    .await;
    assert_eq!(result.unwrap(), "recovered");
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 3);

    // Permanent InvalidRequest fails immediately without retrying.
    let perm_attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let perm_ref = Arc::clone(&perm_attempts);
    let perm_err = retry_status_read(&mut shutdown_rx, Duration::from_millis(1), move || {
        perm_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async { Err::<(), _>(GitActionError::InvalidRequest("bad cwd".into())) }
    })
    .await;
    assert!(matches!(perm_err, Err(GitActionError::InvalidRequest(_))));
    assert_eq!(perm_attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn status_watches_do_not_reupgrade_when_remote_ref_dir_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    run_git(dir.path(), &["remote", "add", "origin", "/nonexistent"]);
    let canonical = std::fs::canonicalize(dir.path()).unwrap();
    let repo = RepoPaths {
        worktree_root: canonical.clone(),
        git_dir: canonical.join(".git"),
        git_common_dir: canonical.join(".git"),
    };
    assert!(!repo.git_common_dir.join("refs/remotes").is_dir());

    let watcher = notify::recommended_watcher(|_| {}).expect("recommended_watcher");
    let mut bundle = WatcherBundle {
        watcher,
        #[cfg(target_os = "linux")]
        watched_dirs: HashSet::new(),
        #[cfg(target_os = "linux")]
        linux_cap_hit: false,
        watching_repo: false,
        watching_refs_heads: false,
        watching_refs_remotes: false,
        watching_reftable: false,
    };
    let health = install_status_watches(&mut bundle, &canonical, Some(&repo), &HashMap::new(), 512);
    assert!(!health.degraded);
    assert!(bundle.watching_repo);
    assert!(bundle.watching_refs_heads);
    assert!(
        !status_watches_need_upgrade(&bundle, Some(&repo), true),
        "absent refs/remotes must not trigger repeated watch upgrades on every status refresh"
    );
    #[cfg(not(target_os = "linux"))]
    {
        assert!(bundle.watching_refs_remotes);
        assert!(bundle.watching_reftable);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn batched_noisy_dir_policy_resolves_many_dirs_in_two_git_spawns_and_debounce_is_bounded() {
    use std::os::unix::fs::PermissionsExt;

    use crate::forge::vcs_broadcaster_loops::LOCAL_DEBOUNCE;
    use crate::forge::vcs_noisy_policy::resolve_noisy_dir_policies_batch;

    assert!(
        (Duration::from_millis(250)..=Duration::from_millis(500)).contains(&LOCAL_DEBOUNCE),
        "LOCAL_DEBOUNCE should stay in 250..=500ms, got {LOCAL_DEBOUNCE:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    std::fs::write(
        dir.path().join(".gitignore"),
        "target/\nnode_modules/\nbuild/\n.turbo/\n",
    )
    .unwrap();
    for rel in [
        "target/debug",
        "node_modules/pkg",
        "build/nested",
        "dist",
        "apps/a/target",
        "apps/b/node_modules",
        ".turbo",
    ] {
        std::fs::create_dir_all(dir.path().join(rel)).unwrap();
    }
    std::fs::write(dir.path().join("build/nested/keep.txt"), "tracked\n").unwrap();
    std::fs::write(dir.path().join("dist/app.js"), "unignored\n").unwrap();
    run_git(dir.path(), &["add", ".gitignore", "dist/app.js"]);
    run_git(dir.path(), &["add", "-f", "build/nested/keep.txt"]);
    run_git(dir.path(), &["commit", "-m", "add noisy dirs"]);

    let log_dir = tempfile::tempdir().unwrap();
    let spawn_log_path = log_dir.path().join("spawns.log");
    let wrapper_path = log_dir.path().join("git-wrapper.sh");
    std::fs::write(
        &wrapper_path,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec git \"$@\"\n",
            spawn_log_path.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let git = Git::new(wrapper_path.to_string_lossy().into_owned());
    let prefixes = vec![
        PathBuf::from("target"),
        PathBuf::from("node_modules"),
        PathBuf::from("build"),
        PathBuf::from("dist"),
        PathBuf::from("apps/a/target"),
        PathBuf::from("apps/b/node_modules"),
        PathBuf::from(".turbo"),
    ];
    let policies = resolve_noisy_dir_policies_batch(&git, dir.path(), &prefixes).await;

    assert_eq!(
        policies.get(Path::new("target")),
        Some(&NoisyDirPolicy::IgnoreAll)
    );
    assert_eq!(
        policies.get(Path::new("node_modules")),
        Some(&NoisyDirPolicy::IgnoreAll)
    );
    assert_eq!(
        policies.get(Path::new("apps/a/target")),
        Some(&NoisyDirPolicy::IgnoreAll)
    );
    assert_eq!(
        policies.get(Path::new("apps/b/node_modules")),
        Some(&NoisyDirPolicy::IgnoreAll)
    );
    assert_eq!(
        policies.get(Path::new(".turbo")),
        Some(&NoisyDirPolicy::IgnoreAll)
    );
    assert_eq!(
        policies.get(Path::new("dist")),
        Some(&NoisyDirPolicy::WatchAll)
    );
    assert_eq!(
        policies.get(Path::new("build")),
        Some(&NoisyDirPolicy::TrackedOnly {
            tracked_files: HashSet::from([PathBuf::from("build/nested/keep.txt")]),
            tracked_ancestors: HashSet::from([
                PathBuf::from("build"),
                PathBuf::from("build/nested")
            ]),
        })
    );

    let spawns: Vec<String> = std::fs::read_to_string(&spawn_log_path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        spawns.len(),
        2,
        "7 noisy dirs should resolve in 1 check-ignore --stdin + 1 batched ls-files, got: {spawns:?}"
    );
    assert!(
        spawns[0].contains("check-ignore") && spawns[0].contains("--stdin"),
        "expected batched check-ignore --stdin, got: {:?}",
        spawns[0]
    );
    assert!(
        spawns[1].contains("ls-files"),
        "expected single batched ls-files, got: {:?}",
        spawns[1]
    );
}
