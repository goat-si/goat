use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::time::Duration;

use super::*;

fn write_bytes(root: &Path, rel: &str, len: usize) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, vec![b'x'; len]).unwrap();
}

#[test]
fn disk_usage_breakdown_accounts_all_four_categories_and_per_thread_split_accurately() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");

    // 1. Thread DBs/WAL (root SQLite/WAL + thread logs/state, excluding thread blobs)
    write_bytes(&data_dir, "cards.sqlite", 100);
    write_bytes(&data_dir, "cards.sqlite-wal", 50);
    write_bytes(&data_dir, "search.sqlite-shm", 25);
    write_bytes(&data_dir, "threads/thr_active/goat.jsonl", 300);
    write_bytes(&data_dir, "threads/thr_active/card.json", 40);
    write_bytes(&data_dir, "threads/thr_idle/goat.jsonl", 200);
    write_bytes(&data_dir, "threads/.trash-old/old.jsonl", 15);
    // 2. Attachments/Blobs (shared blobs/assets + per-thread blobs — must NOT double-count in ThreadDbsWal!)
    write_bytes(&data_dir, "blobs/shared.bin", 70);
    write_bytes(&data_dir, "assets/img.png", 80);
    write_bytes(&data_dir, "threads/thr_active/blobs/att1.bin", 90);
    write_bytes(&data_dir, "threads/thr_idle/blobs/nested/att2.bin", 110);
    // 3. Managed worktrees
    write_bytes(&data_dir, "worktrees/proj/wt-1/src.rs", 400);
    write_bytes(&data_dir, "worktrees/proj/wt-1/README.md", 60);
    // 4. Scratch/Caches (both under data_dir and external cache_root)
    write_bytes(&data_dir, "tmp/job1.tmp", 30);
    write_bytes(&data_dir, "cache/meta.json", 45);
    write_bytes(&cache_root, "scratch/run1/out.bin", 120);
    write_bytes(&cache_root, "derived/build/a.o", 130);
    // Uncategorized sibling should NOT be counted in the 4 categories.
    write_bytes(&data_dir, "unowned/ignored.bin", 999);

    let mut active = BTreeSet::new();
    active.insert("thr_active".to_owned());

    let svc = StorageBreakdownService::with_home_dir(
        data_dir.clone(),
        Some(cache_root.clone()),
        Some(home),
    );
    let report = svc.disk_usage_breakdown(TraversalLimits::default(), &active);

    assert_eq!(report.status, BreakdownStatus::Complete);
    assert_eq!(
        report.categories[&DiskUsageCategory::ThreadDbsWal].bytes,
        100 + 50 + 25 + 300 + 40 + 200 + 15
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::ThreadDbsWal].file_count,
        7
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::AttachmentsBlobs].bytes,
        70 + 80 + 90 + 110
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::AttachmentsBlobs].file_count,
        4
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::ManagedWorktrees].bytes,
        460
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::ManagedWorktrees].file_count,
        2
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::ScratchCaches].bytes,
        30 + 45 + 120 + 130
    );
    assert_eq!(
        report.categories[&DiskUsageCategory::ScratchCaches].file_count,
        4
    );

    // Total equals exact sum of the 4 categories (zero double counting).
    let sum: u64 = report.categories.values().map(|c| c.bytes).sum();
    assert_eq!(report.total_bytes, sum);
    assert_eq!(report.total_bytes, 730 + 350 + 460 + 325);
    assert_eq!(report.total_files, 17);

    // Per-thread attribution excludes `.trash-old` and splits DB/WAL vs blobs cleanly.
    assert_eq!(report.threads.len(), 2);
    let t_active = &report.threads["thr_active"];
    assert!(t_active.is_active);
    assert_eq!(t_active.db_wal_bytes, 340);
    assert_eq!(t_active.blob_bytes, 90);
    assert_eq!(t_active.total_bytes, 430);
    assert_eq!(t_active.file_count, 3);

    let t_idle = &report.threads["thr_idle"];
    assert!(!t_idle.is_active);
    assert_eq!(t_idle.db_wal_bytes, 200);
    assert_eq!(t_idle.blob_bytes, 110);
    assert_eq!(t_idle.total_bytes, 310);
    assert_eq!(t_idle.file_count, 2);
}

#[test]
fn disk_usage_breakdown_deduplicates_nested_cache_root_and_skips_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let outside = tmp.path().join("outside");
    write_bytes(&data_dir, "scratch/item.bin", 128);
    write_bytes(&outside, "secret.txt", 5000);

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, data_dir.join("tmp")).unwrap();
        std::os::unix::fs::symlink(
            outside.join("secret.txt"),
            data_dir.join("scratch").join("link.txt"),
        )
        .unwrap();
    }

    // Passing `data_dir` itself as `cache_root` must NOT double-count `data_dir/scratch`.
    let svc = StorageBreakdownService::with_home_dir(
        data_dir.clone(),
        Some(data_dir),
        Some(home.clone()),
    );
    let report = svc.disk_usage_breakdown(TraversalLimits::default(), &BTreeSet::new());
    assert_eq!(
        report.categories[&DiskUsageCategory::ScratchCaches].bytes,
        128
    );
    #[cfg(unix)]
    assert!(
        report.skipped_symlinks >= 2,
        "expected symlink root and file skipped: {report:?}"
    );

    // A symlink configured as cache_root must mark the breakdown Partial and count skipped_symlinks.
    #[cfg(unix)]
    {
        let link_cache = home.join("cache-link");
        std::os::unix::fs::symlink(&outside, &link_cache).unwrap();
        let link_svc = StorageBreakdownService::with_home_dir(
            home.join(".goat2"),
            Some(link_cache),
            Some(home),
        );
        let link_report =
            link_svc.disk_usage_breakdown(TraversalLimits::default(), &BTreeSet::new());
        assert_eq!(link_report.status, BreakdownStatus::Partial);
        assert!(link_report.categories[&DiskUsageCategory::ScratchCaches].truncated);
        assert!(link_report.skipped_symlinks >= 3);
    }
}

#[test]
fn bounded_cleanup_refuses_boundary_escapes_and_non_scratch_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    write_bytes(&data_dir, "threads/thr_1/goat.jsonl", 64);
    write_bytes(&data_dir, "blobs/keep.bin", 64);
    write_bytes(&data_dir, "worktrees/p/wt/a.txt", 64);
    write_bytes(&data_dir, "tmp/ok.txt", 10);
    write_bytes(&cache_root, "scratch/ok.txt", 10);

    let svc = StorageBreakdownService::with_home_dir(
        data_dir.clone(),
        Some(cache_root.clone()),
        Some(home.clone()),
    );
    let policy = CleanupPolicy {
        dry_run: false,
        bounds: CleanupBounds::default(),
        active_thread_ids: BTreeSet::new(),
    };

    let targets = vec![
        CleanupTarget::new(CleanupScope::DataDirScratch, ""),
        CleanupTarget::new(CleanupScope::DataDirScratch, "/etc/passwd"),
        CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/../threads/thr_1"),
        CleanupTarget::new(CleanupScope::DataDirScratch, "tmp"),
        CleanupTarget::new(CleanupScope::DataDirScratch, "threads/thr_1"),
        CleanupTarget::new(CleanupScope::DataDirScratch, "blobs/keep.bin"),
        CleanupTarget::new(CleanupScope::DataDirScratch, "worktrees/p/wt"),
        CleanupTarget::new(CleanupScope::ManagedCacheRoot, "scratch"),
        CleanupTarget::new(CleanupScope::ManagedCacheRoot, "other/file.txt"),
    ];

    let report = svc.bounded_cleanup(&targets, &policy);
    assert_eq!(report.freed_bytes, 0);
    assert_eq!(report.removed_files, 0);
    for item in &report.items {
        assert_eq!(
            item.outcome,
            CleanupOutcome::RefusedOutsideBoundary,
            "expected RefusedOutsideBoundary for {item:?}"
        );
    }
    assert!(data_dir.join("threads/thr_1/goat.jsonl").exists());
    assert!(data_dir.join("blobs/keep.bin").exists());
    assert!(data_dir.join("worktrees/p/wt/a.txt").exists());

    // Cache root overlapping data_dir or HOME must also be refused.
    #[cfg(unix)]
    let expected_overlap_outcome = CleanupOutcome::RefusedOutsideBoundary;
    #[cfg(not(unix))]
    let expected_overlap_outcome = CleanupOutcome::RefusedUnsupportedPlatform;

    let bad_svc = StorageBreakdownService::with_home_dir(
        data_dir.clone(),
        Some(data_dir.clone()),
        Some(home.clone()),
    );
    let overlap_res = bad_svc.bounded_cleanup(
        &[CleanupTarget::new(
            CleanupScope::ManagedCacheRoot,
            "scratch/ok.txt",
        )],
        &policy,
    );
    assert_eq!(overlap_res.items[0].outcome, expected_overlap_outcome);

    let home_svc = StorageBreakdownService::with_home_dir(data_dir, Some(home.clone()), Some(home));
    let home_res = home_svc.bounded_cleanup(
        &[CleanupTarget::new(
            CleanupScope::ManagedCacheRoot,
            "scratch/ok.txt",
        )],
        &policy,
    );
    assert_eq!(home_res.items[0].outcome, expected_overlap_outcome);
}

#[cfg(unix)]
#[test]
fn bounded_cleanup_refuses_symlinks_at_every_level_without_deleting_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    let outside = tmp.path().join("outside-precious");
    write_bytes(&outside, "keep.txt", 256);
    fs::create_dir_all(data_dir.join("tmp/nested-with-link")).unwrap();
    write_bytes(&data_dir, "tmp/nested-with-link/normal.txt", 32);
    fs::create_dir_all(cache_root.join("scratch")).unwrap();

    // 1. Direct symlink leaf under tmp/
    std::os::unix::fs::symlink(outside.join("keep.txt"), data_dir.join("tmp/leaf-link")).unwrap();
    // 2. Intermediate symlink dir under tmp/
    std::os::unix::fs::symlink(&outside, data_dir.join("tmp/dir-link")).unwrap();
    // 3. Nested symlink inside an ordinary directory target (must refuse & restore original dir!)
    std::os::unix::fs::symlink(
        outside.join("keep.txt"),
        data_dir.join("tmp/nested-with-link/inner-link"),
    )
    .unwrap();

    let svc =
        StorageBreakdownService::with_home_dir(data_dir.clone(), Some(cache_root), Some(home));
    let policy = CleanupPolicy {
        dry_run: false,
        bounds: CleanupBounds::default(),
        active_thread_ids: BTreeSet::new(),
    };
    let report = svc.bounded_cleanup(
        &[
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/leaf-link"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/dir-link/keep.txt"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/nested-with-link"),
        ],
        &policy,
    );
    assert_eq!(report.freed_bytes, 0);
    for item in &report.items {
        assert_eq!(
            item.outcome,
            CleanupOutcome::RefusedSymlinkOrReparse,
            "expected RefusedSymlinkOrReparse for {item:?}"
        );
    }
    assert!(outside.join("keep.txt").exists());
    // Original nested directory and its normal file were restored intact!
    assert!(data_dir.join("tmp/nested-with-link/normal.txt").exists());
}

#[cfg(unix)]
#[test]
fn bounded_cleanup_protects_active_threads_protected_names_and_live_flock() {
    use std::os::fd::AsRawFd;

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");

    write_bytes(&data_dir, "tmp/thr_live/work.bin", 64);
    write_bytes(&data_dir, "tmp/with-lock/sub/active.lock", 8);
    write_bytes(&data_dir, "tmp/with-wal/CARDS.SQLITE-WAL", 32);
    write_bytes(&data_dir, "tmp/with-jsonl/goat.jsonl", 32);
    write_bytes(&data_dir, "tmp/flocked-dir/busy.dat", 64);
    write_bytes(&cache_root, "scratch/stale-ok/dump.bin", 120);

    // Hold a live exclusive OS flock on `tmp/flocked-dir/busy.dat`.
    let locked_file = fs::File::open(data_dir.join("tmp/flocked-dir/busy.dat")).unwrap();
    let lock_rc = unsafe { libc::flock(locked_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    assert_eq!(lock_rc, 0, "failed to acquire test flock");

    let mut active = BTreeSet::new();
    active.insert("thr_live".to_owned());
    // Empty/whitespace entries in active_thread_ids must be ignored (never match everything).
    active.insert("   ".to_owned());

    let svc = StorageBreakdownService::with_home_dir(
        data_dir.clone(),
        Some(cache_root.clone()),
        Some(home),
    );
    let policy = CleanupPolicy {
        dry_run: false,
        bounds: CleanupBounds::default(),
        active_thread_ids: active,
    };

    let report = svc.bounded_cleanup(
        &[
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/thr_live"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/with-lock"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/with-wal"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/with-jsonl"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/flocked-dir"),
            CleanupTarget::new(CleanupScope::ManagedCacheRoot, "scratch/stale-ok"),
        ],
        &policy,
    );

    // First 5 targets MUST be refused and remain intact on disk.
    for idx in 0..5 {
        assert_eq!(
            report.items[idx].outcome,
            CleanupOutcome::RefusedActiveOrLocked,
            "item {idx} should be RefusedActiveOrLocked: {:?}",
            report.items[idx]
        );
    }
    assert!(data_dir.join("tmp/thr_live/work.bin").exists());
    assert!(data_dir.join("tmp/with-lock/sub/active.lock").exists());
    assert!(data_dir.join("tmp/with-wal/CARDS.SQLITE-WAL").exists());
    assert!(data_dir.join("tmp/with-jsonl/goat.jsonl").exists());
    assert!(data_dir.join("tmp/flocked-dir/busy.dat").exists());

    // 6th target (clean stale scratch) was removed cleanly!
    assert_eq!(report.items[5].outcome, CleanupOutcome::Removed);
    assert_eq!(report.freed_bytes, 120);
    assert_eq!(report.removed_files, 1);
    assert_eq!(report.removed_dirs, 1);
    assert!(!cache_root.join("scratch/stale-ok").exists());

    drop(locked_file);
}

#[cfg(unix)]
#[test]
fn bounded_cleanup_enforces_dry_run_cumulative_bounds_and_deduplication() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    write_bytes(&data_dir, "tmp/a/f1.bin", 60);
    write_bytes(&data_dir, "tmp/b/f2.bin", 60);

    let svc = StorageBreakdownService::with_home_dir(data_dir.clone(), None, Some(home));

    // Default policy is dry_run: true -> previews without deleting.
    let dry = svc.bounded_cleanup(
        &[
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/a"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/a/f1.bin"),
        ],
        &CleanupPolicy::default(),
    );
    assert!(dry.dry_run);
    assert_eq!(dry.freed_bytes, 0);
    assert_eq!(dry.items[0].outcome, CleanupOutcome::Previewed);
    assert_eq!(dry.items[0].bytes, 60);
    assert_eq!(dry.items[1].outcome, CleanupOutcome::SkippedDuplicate);
    assert!(data_dir.join("tmp/a/f1.bin").exists());

    // Cumulative max_bytes = 100 removes tmp/a (60 B) and refuses tmp/b (would exceed remaining 40 B).
    let bounded_policy = CleanupPolicy {
        dry_run: false,
        bounds: CleanupBounds {
            max_entries: 100,
            max_files: 10,
            max_bytes: 100,
            max_depth: 8,
        },
        active_thread_ids: BTreeSet::new(),
    };
    let res = svc.bounded_cleanup(
        &[
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/a"),
            CleanupTarget::new(CleanupScope::DataDirScratch, "tmp/b"),
        ],
        &bounded_policy,
    );
    assert_eq!(res.items[0].outcome, CleanupOutcome::Removed);
    assert_eq!(res.items[1].outcome, CleanupOutcome::SkippedBudgetExceeded);
    assert_eq!(res.freed_bytes, 60);
    assert!(!data_dir.join("tmp/a").exists());
    // tmp/b was restored intact because it exceeded cumulative budget!
    assert!(data_dir.join("tmp/b/f2.bin").exists());
}

#[cfg(unix)]
#[test]
fn non_destructive_rollback_never_overwrites_newly_created_sibling() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // Regular file case: leaf recreated while original is quarantined.
    fs::write(dir.join("q-file"), b"old-quarantined").unwrap();
    fs::write(dir.join("target-file"), b"new-sibling").unwrap();
    let kept_file = unix_cleanup::test_restore_non_destructive(dir, "q-file", "target-file", false);
    assert!(
        kept_file
            .as_deref()
            .is_some_and(|n| n.starts_with(".storage-kept-")),
        "expected preserved .storage-kept-* name, got {kept_file:?}"
    );
    assert_eq!(fs::read(dir.join("target-file")).unwrap(), b"new-sibling");
    assert_eq!(
        fs::read(dir.join(kept_file.unwrap())).unwrap(),
        b"old-quarantined"
    );

    // Directory case: leaf dir recreated while original dir is quarantined.
    fs::create_dir(dir.join("q-dir")).unwrap();
    fs::write(dir.join("q-dir/old.txt"), b"old").unwrap();
    fs::create_dir(dir.join("target-dir")).unwrap();
    fs::write(dir.join("target-dir/new.txt"), b"new").unwrap();
    let kept_dir = unix_cleanup::test_restore_non_destructive(dir, "q-dir", "target-dir", true);
    assert!(
        kept_dir
            .as_deref()
            .is_some_and(|n| n.starts_with(".storage-kept-")),
        "expected preserved .storage-kept-* dir name, got {kept_dir:?}"
    );
    assert_eq!(fs::read(dir.join("target-dir/new.txt")).unwrap(), b"new");
    assert_eq!(
        fs::read(dir.join(kept_dir.unwrap()).join("old.txt")).unwrap(),
        b"old"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_openat2_enosys_and_exdev_fail_closed_without_openat_downgrade() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    write_bytes(&data_dir, "tmp/item.bin", 64);

    let svc = StorageBreakdownService::with_home_dir(data_dir.clone(), None, Some(home));
    let policy = CleanupPolicy {
        dry_run: false,
        bounds: CleanupBounds::default(),
        active_thread_ids: BTreeSet::new(),
    };

    for errno in [libc::ENOSYS, libc::EXDEV, libc::EPERM] {
        unix::set_test_openat2_deny(&[b"tmp"], errno);
        let cleanup = svc.bounded_cleanup(
            &[CleanupTarget::new(
                CleanupScope::DataDirScratch,
                "tmp/item.bin",
            )],
            &policy,
        );
        let breakdown = svc.disk_usage_breakdown(
            TraversalLimits {
                max_entries: 1000,
                max_depth: 16,
                max_duration: Duration::from_secs(5),
            },
            &BTreeSet::new(),
        );
        unix::set_test_openat2_deny(&[], 0);

        assert_eq!(
            cleanup.items[0].outcome,
            CleanupOutcome::RefusedCrossDeviceOrMount,
            "errno {errno} must fail closed in cleanup: {:?}",
            cleanup.items[0]
        );
        assert!(data_dir.join("tmp/item.bin").exists());
        assert_eq!(
            breakdown.status,
            BreakdownStatus::Partial,
            "errno {errno} must mark breakdown Partial"
        );
    }
}
