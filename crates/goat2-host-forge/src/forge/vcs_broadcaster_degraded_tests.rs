use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::VcsStatusUpdateKind;
use tokio::sync::watch;

use super::tests::{init_repo, recv_until, run_git};
use super::{BroadcasterConfig, VcsStatusBroadcaster};
use crate::forge::git_actions::isolated_fetch::UpstreamFetchCoordinator;
use crate::forge::vcs_noisy_policy::{
    DEFAULT_MAX_STAT_BASELINE_BUCKETS, DirtyFingerprintBatch, DirtyFingerprintCache,
};
use crate::worktree::git::Git;

#[test]
fn dirty_fingerprint_cache_invalidates_first_visit_to_bucket_64_beyond_4096_cap() {
    let mut cache = DirtyFingerprintCache::default();
    let num_buckets = DEFAULT_MAX_STAT_BASELINE_BUCKETS + 1; // 65 buckets -> >4096 files
    let extra_stats: Vec<(usize, u64)> = (1..DEFAULT_MAX_STAT_BASELINE_BUCKETS)
        .map(|b| (b, 1000 + b as u64))
        .collect();

    // Initial baseline covers bucket 0 (content+stat) and buckets 1..64 (stat); bucket 64 is uncovered.
    assert!(!cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xAAAA,
        total_paths: 4100,
        bucket_idx: 0,
        num_buckets,
        content_digest: 111,
        stat_digest: 1000,
        extra_stat_buckets: extra_stats.clone(),
    }));

    // Visiting a stat-baselined bucket with identical stat emits nothing (no spurious frames).
    assert!(!cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xAAAA,
        total_paths: 4100,
        bucket_idx: 1,
        num_buckets,
        content_digest: 222,
        stat_digest: 1001,
        extra_stat_buckets: Vec::new(),
    }));

    // First visit to uncovered bucket 64 (file 4097+) MUST return true rather than silently
    // absorbing an immediate post-subscribe edit.
    assert!(cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xAAAA,
        total_paths: 4100,
        bucket_idx: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
        num_buckets,
        content_digest: 999,
        stat_digest: 888,
        extra_stat_buckets: Vec::new(),
    }));

    // Once bucket 64 has its content baseline, an unchanged revisit returns false.
    assert!(!cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xAAAA,
        total_paths: 4100,
        bucket_idx: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
        num_buckets,
        content_digest: 999,
        stat_digest: 888,
        extra_stat_buckets: Vec::new(),
    }));

    // Subsequent content edit in bucket 64 returns true.
    assert!(cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xAAAA,
        total_paths: 4100,
        bucket_idx: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
        num_buckets,
        content_digest: 1000,
        stat_digest: 888,
        extra_stat_buckets: Vec::new(),
    }));

    // Path-set reset clears bucket 64; its first post-reset visit again invalidates rather than
    // silently absorbing an immediate post-reset edit.
    assert!(cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xBBBB,
        total_paths: 4101,
        bucket_idx: 0,
        num_buckets,
        content_digest: 111,
        stat_digest: 1000,
        extra_stat_buckets: extra_stats,
    }));
    assert!(cache.apply_batch(DirtyFingerprintBatch {
        all_paths_digest: 0xBBBB,
        total_paths: 4101,
        bucket_idx: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
        num_buckets,
        content_digest: 777,
        stat_digest: 666,
        extra_stat_buckets: Vec::new(),
    }));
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
            max_stat_baseline_buckets: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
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
            max_stat_baseline_buckets: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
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

#[tokio::test]
async fn uncovered_bucket_beyond_stat_baseline_cap_never_silently_absorbs_immediate_edit() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let nested = dir.path().join("untracked_huge/nested");
    std::fs::create_dir_all(&nested).unwrap();
    // 135 files = 3 buckets (0..64, 64..128, 128..135). With `max_stat_baseline_buckets: 1`,
    // buckets 1 and 2 start uncovered (identical code path to bucket 64+ / file 4097+ in prod).
    for i in 0..135 {
        std::fs::write(nested.join(format!("f_{i:03}.txt")), "aaa\n").unwrap();
    }

    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::with_config(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
        BroadcasterConfig {
            max_linux_dir_watches: 512,
            degraded_resync_interval: Duration::from_millis(60),
            max_stat_baseline_buckets: 1,
            force_watcher_init_failure: true,
        },
    );

    let mut sub = broadcaster
        .subscribe_status(dir.path(), true)
        .await
        .unwrap();
    let init = sub.take_initial().unwrap();

    // Immediately edit file #134 (in uncovered bucket 2) right after subscribe, before any tick.
    std::fs::write(nested.join("f_134.txt"), "bbb\n").unwrap();
    // Both uncovered buckets (1 and 2) invalidate once as their content baselines are established,
    // ensuring the immediate edit to `f_134.txt` is never silently absorbed.
    let first_inv = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > init.revision
    })
    .await;
    let second_inv = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > first_inv.revision
    })
    .await;
    assert_eq!(second_inv.kind, VcsStatusUpdateKind::Local);

    // Once all 3 buckets have content baselines, steady-state idle ticks emit zero spurious frames.
    assert!(
        tokio::time::timeout(Duration::from_millis(260), sub.recv())
            .await
            .is_err(),
        "covered buckets must not emit spurious idle frames"
    );

    // Subsequent same-line-count edit in bucket 2 still triggers cleanly via content digest.
    std::fs::write(nested.join("f_134.txt"), "ccc\n").unwrap();
    let steady_edit = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > second_inv.revision
    })
    .await;
    assert_eq!(steady_edit.kind, VcsStatusUpdateKind::Local);

    // Path-set reset (add f_135.txt) followed immediately by editing f_134.txt also invalidates
    // uncovered bucket 2 after the reset.
    std::fs::write(nested.join("f_135.txt"), "new\n").unwrap();
    let reset_rev = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > steady_edit.revision
    })
    .await;
    std::fs::write(nested.join("f_134.txt"), "ddd\n").unwrap();
    let post_reset = recv_until(&mut sub, Duration::from_secs(5), |u| {
        u.revision > reset_rev.revision
    })
    .await;
    assert_eq!(post_reset.kind, VcsStatusUpdateKind::Local);

    drop(sub);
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
            max_stat_baseline_buckets: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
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
