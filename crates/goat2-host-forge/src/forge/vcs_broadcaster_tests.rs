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
    BranchSnapshotState, BroadcasterConfig, VcsBranchUpdate, VcsStatusBroadcaster,
    VcsStatusSubscription, VcsStatusUpdate, commit_initial_branch,
};
use crate::forge::git_actions::isolated_fetch::UpstreamFetchCoordinator;
use crate::forge::vcs_noisy_policy::{NoisyDirMap, NoisyDirPolicy};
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
    let dist_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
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
    let build_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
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
    let nm_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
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
async fn watcher_failure_falls_back_to_periodic_local_resync_for_status_and_branch() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    // Seed 70 tracked files (>64 fingerprint batch size) plus a collapsed untracked directory.
    for i in 0..70 {
        std::fs::write(dir.path().join(format!("many_{i:02}.txt")), "v1\n").unwrap();
    }
    run_git(dir.path(), &["add", "."]);
    run_git(dir.path(), &["commit", "-m", "add 70 tracked files"]);
    // Make all 70 files dirty before subscribing so index >64 starts beyond the first 64-file batch.
    for i in 0..70 {
        std::fs::write(dir.path().join(format!("many_{i:02}.txt")), "v2\n").unwrap();
    }
    std::fs::create_dir_all(dir.path().join("untracked_dir/nested")).unwrap();
    std::fs::write(dir.path().join("untracked_dir/nested/note.txt"), "alpha\n").unwrap();

    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::with_config(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
        BroadcasterConfig {
            max_linux_dir_watches: 512,
            degraded_resync_interval: Duration::from_millis(120),
            force_watcher_init_failure: true,
        },
    );

    let mut status_sub = broadcaster
        .subscribe_status(dir.path(), false)
        .await
        .expect("subscribe_status");
    let initial = status_sub.take_initial().expect("initial status");
    assert!(broadcaster.status_fallback_resync_active(dir.path()));
    assert!(
        initial
            .status
            .working_tree
            .files
            .iter()
            .any(|f| f.path == "untracked_dir/"),
        "git status --untracked-files=normal should collapse untracked_dir/"
    );

    let mut branch_sub = broadcaster
        .subscribe_branch(dir.path())
        .await
        .expect("subscribe_branch");
    let initial_branch = branch_sub.take_initial().expect("initial branch");
    assert_eq!(initial_branch.ref_name.as_deref(), Some("main"));
    assert!(broadcaster.branch_fallback_resync_active(dir.path()));

    // No spurious status frames while idle across multiple rotating fallback ticks.
    assert!(
        tokio::time::timeout(Duration::from_millis(350), status_sub.recv())
            .await
            .is_err(),
        "fallback resync must not emit spurious frames when nothing changed"
    );

    // Edit tracked file -> detected by fallback resync.
    std::fs::write(dir.path().join("src/nested/file.txt"), "bbb\n").unwrap();
    let dirty = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.revision > initial.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path == "src/nested/file.txt")
    })
    .await;
    assert_eq!(dirty.kind, VcsStatusUpdateKind::Local);

    // Same-line-count edit on the 70th dirty tracked file (past index 64) -> rotating sweep detects it.
    std::fs::write(dir.path().join("many_69.txt"), "v3\n").unwrap();
    let past_64 = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.revision > dirty.revision
    })
    .await;
    assert_eq!(past_64.kind, VcsStatusUpdateKind::Local);

    // Same-line-count edit inside a collapsed untracked directory -> expanded fingerprint detects it.
    std::fs::write(dir.path().join("untracked_dir/nested/note.txt"), "bravo\n").unwrap();
    let collapsed_edit = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.revision > past_64.revision
    })
    .await;
    assert_eq!(collapsed_edit.kind, VcsStatusUpdateKind::Local);

    // Adding a second nested file inside the already-collapsed untracked directory also bumps revision.
    std::fs::write(dir.path().join("untracked_dir/nested/second.txt"), "two\n").unwrap();
    let collapsed_add = recv_until(&mut status_sub, Duration::from_secs(5), |u| {
        u.revision > collapsed_edit.revision
    })
    .await;
    assert_eq!(collapsed_add.kind, VcsStatusUpdateKind::Local);

    // Branch checkout -> detected by branch fallback resync.
    run_git(dir.path(), &["checkout", "-b", "feat/fallback-branch"]);
    let switched = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let b = branch_sub.recv().await.expect("branch stream open");
            if b.ref_name.as_deref() == Some("feat/fallback-branch") {
                return b;
            }
        }
    })
    .await
    .expect("timed out waiting for fallback branch update");
    assert!(switched.is_repo);

    drop(status_sub);
    drop(branch_sub);
    assert_eq!(broadcaster.active_status_count(), 0);
    assert_eq!(broadcaster.active_branch_count(), 0);
}

#[tokio::test]
async fn degraded_mode_sweeps_over_128_files_in_collapsed_dir_and_over_32_collapsed_dirs() {
    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::with_config(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
        BroadcasterConfig {
            max_linux_dir_watches: 512,
            degraded_resync_interval: Duration::from_millis(80),
            force_watcher_init_failure: true,
        },
    );

    // Part 1: >128 files inside one collapsed untracked dir with include_branch_changes=true.
    let dir1 = tempfile::tempdir().unwrap();
    init_repo(dir1.path());
    let nested = dir1.path().join("untracked_large/nested");
    std::fs::create_dir_all(&nested).unwrap();
    for i in 0..135 {
        std::fs::write(nested.join(format!("f_{i:03}.txt")), "aaa\n").unwrap();
    }
    let mut sub1 = broadcaster
        .subscribe_status(dir1.path(), true)
        .await
        .unwrap();
    let init1 = sub1.take_initial().unwrap();
    assert!(
        init1
            .status
            .working_tree
            .files
            .iter()
            .any(|f| f.path == "untracked_large/")
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(320), sub1.recv())
            .await
            .is_err()
    );

    std::fs::write(nested.join("f_134.txt"), "bbb\n").unwrap();
    let hit1 = recv_until(&mut sub1, Duration::from_secs(5), |u| {
        u.revision > init1.revision
    })
    .await;
    assert_eq!(hit1.kind, VcsStatusUpdateKind::Local);
    drop(sub1);

    // Part 2: >32 collapsed untracked directories (36 dirs) with include_branch_changes=true.
    let dir2 = tempfile::tempdir().unwrap();
    init_repo(dir2.path());
    for i in 0..36 {
        let d = dir2.path().join(format!("udir_{i:02}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("item.txt"), "one\n").unwrap();
    }
    let mut sub2 = broadcaster
        .subscribe_status(dir2.path(), true)
        .await
        .unwrap();
    let init2 = sub2.take_initial().unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(250), sub2.recv())
            .await
            .is_err()
    );

    std::fs::write(dir2.path().join("udir_35/item.txt"), "two\n").unwrap();
    let hit2 = recv_until(&mut sub2, Duration::from_secs(5), |u| {
        u.revision > init2.revision
    })
    .await;
    assert_eq!(hit2.kind, VcsStatusUpdateKind::Local);
    drop(sub2);
    assert_eq!(broadcaster.active_status_count(), 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_dir_cap_overflow_activates_fallback_resync_and_dir_churn_prunes_watches() {
    // Part 1: Directory churn exceeding cap prunes deleted dirs and keeps instant inotify healthy.
    let churn_dir = tempfile::tempdir().unwrap();
    init_repo(churn_dir.path());
    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::with_config(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
        BroadcasterConfig {
            max_linux_dir_watches: 8,
            degraded_resync_interval: Duration::from_millis(120),
            force_watcher_init_failure: false,
        },
    );

    let mut sub = broadcaster
        .subscribe_status(churn_dir.path(), false)
        .await
        .expect("subscribe_status");
    let _ = sub.take_initial().unwrap();
    assert!(!broadcaster.status_fallback_resync_active(churn_dir.path()));

    for i in 0..12 {
        let ephemeral = churn_dir.path().join(format!("churn_{i}"));
        std::fs::create_dir_all(&ephemeral).unwrap();
        std::fs::write(ephemeral.join("tmp.txt"), "x\n").unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        std::fs::remove_dir_all(&ephemeral).unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let final_dir = churn_dir.path().join("final_after_churn");
    std::fs::create_dir_all(&final_dir).unwrap();
    std::fs::write(final_dir.join("kept.txt"), "v1\n").unwrap();
    let seen_final = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.status
            .working_tree
            .files
            .iter()
            .any(|f| f.path.starts_with("final_after_churn/"))
    })
    .await;
    assert!(broadcaster.status_watched_dir_count(churn_dir.path()) <= 8);
    assert!(
        !broadcaster.status_fallback_resync_active(churn_dir.path()),
        "directory churn should prune deleted watches instead of exhausting quota"
    );

    run_git(churn_dir.path(), &["add", "final_after_churn/kept.txt"]);
    let staged = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > seen_final.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path == "final_after_churn/kept.txt")
    })
    .await;
    std::fs::write(final_dir.join("kept.txt"), "v1\nv2\n").unwrap();
    let _ = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > staged.revision && u.status.working_tree.insertions >= 2
    })
    .await;
    drop(sub);

    // Part 2: Simultaneous live directories exceeding cap activate periodic local fallback resync,
    // including >64 dirty files and collapsed untracked dirs inside unwatched directories.
    let large_dir = tempfile::tempdir().unwrap();
    init_repo(large_dir.path());
    for i in 0..70 {
        std::fs::write(large_dir.path().join(format!("aaa_{i:02}.txt")), "v1\n").unwrap();
    }
    for i in 0..16 {
        let sub_dir = large_dir.path().join(format!("pkg_{i:02}"));
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::write(sub_dir.join("mod.rs"), "const V: u32 = 1;\n").unwrap();
    }
    run_git(large_dir.path(), &["add", "."]);
    run_git(
        large_dir.path(),
        &["commit", "-m", "add 70 files and 16 packages"],
    );
    // Dirty all 70 `aaa_*` files so every `pkg_XX/mod.rs` sorts strictly past index 64.
    for i in 0..70 {
        std::fs::write(large_dir.path().join(format!("aaa_{i:02}.txt")), "v2\n").unwrap();
    }

    let mut large_sub = broadcaster
        .subscribe_status(large_dir.path(), false)
        .await
        .expect("subscribe_status");
    let initial_large = large_sub.take_initial().unwrap();
    assert!(
        broadcaster.status_fallback_resync_active(large_dir.path()),
        "exceeding max_linux_dir_watches must activate periodic fallback resync"
    );

    // Deterministically choose a directory beyond the watch cap that has no inotify watch.
    let unwatched_dir = (0..16)
        .map(|i| large_dir.path().join(format!("pkg_{i:02}")))
        .find(|d| !broadcaster.status_is_dir_watched(large_dir.path(), d))
        .expect("at least one directory beyond the cap is unwatched");
    let unwatched_rel = unwatched_dir
        .strip_prefix(large_dir.path())
        .unwrap()
        .join("mod.rs")
        .to_string_lossy()
        .replace('\\', "/");

    std::fs::write(unwatched_dir.join("mod.rs"), "const V: u32 = 2;\n").unwrap();
    let overflow_edit = recv_until(&mut large_sub, Duration::from_secs(5), |u| {
        u.revision > initial_large.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path == unwatched_rel)
    })
    .await;
    assert_eq!(overflow_edit.kind, VcsStatusUpdateKind::Local);

    // Same-line-count edit on the unwatched file (sorted past index 64) still bumps revision.
    std::fs::write(unwatched_dir.join("mod.rs"), "const V: u32 = 3;\n").unwrap();
    let overflow_same_lines = recv_until(&mut large_sub, Duration::from_secs(5), |u| {
        u.revision > overflow_edit.revision
    })
    .await;
    assert_eq!(overflow_same_lines.kind, VcsStatusUpdateKind::Local);

    // Collapsed untracked subdirectory inside the unwatched directory: initial create + in-place edit.
    let unwatched_nested = unwatched_dir.join("untracked_sub/deep");
    std::fs::create_dir_all(&unwatched_nested).unwrap();
    std::fs::write(unwatched_nested.join("draft.txt"), "one\n").unwrap();
    let overflow_untracked = recv_until(&mut large_sub, Duration::from_secs(5), |u| {
        u.revision > overflow_same_lines.revision
            && u.status
                .working_tree
                .files
                .iter()
                .any(|f| f.path.ends_with("untracked_sub/"))
    })
    .await;
    assert_eq!(overflow_untracked.kind, VcsStatusUpdateKind::Local);

    std::fs::write(unwatched_nested.join("draft.txt"), "two\n").unwrap();
    let overflow_untracked_edit = recv_until(&mut large_sub, Duration::from_secs(5), |u| {
        u.revision > overflow_untracked.revision
    })
    .await;
    assert_eq!(overflow_untracked_edit.kind, VcsStatusUpdateKind::Local);

    drop(large_sub);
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
