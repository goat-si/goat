//! Disk-usage walk and cache tests (P5-07).
use super::*;

fn big() -> Limits {
    Limits {
        max_entries: 1_000_000,
        deadline: None,
    }
}

/// Writes `bytes` and flushes them, so APFS has allocated the blocks before a test measures
/// them (a write still in delayed allocation reports 0 private bytes).
fn write_synced(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

#[test]
fn counts_real_bytes_and_never_follows_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(root.join("src/deep")).unwrap();
    write_synced(&root.join("src/deep/a.bin"), &vec![7u8; 256 * 1024]);
    write_synced(&root.join("b.txt"), b"hello");
    // A link to a large folder outside, and one to a large file: neither may count.
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    write_synced(&outside.join("huge.bin"), &vec![1u8; 4 * 1024 * 1024]);
    std::os::unix::fs::symlink(&outside, root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(outside.join("huge.bin"), root.join("huge-link")).unwrap();
    // A loop must not hang the walk.
    std::os::unix::fs::symlink(&root, root.join("src/loop")).unwrap();

    let usage = measure(&root, &big(), "test").unwrap();
    assert!(usage.bytes >= 256 * 1024, "{usage:?}");
    assert!(usage.bytes < 4 * 1024 * 1024, "followed a link: {usage:?}");
    // src, deep, a.bin, b.txt, node_modules, huge-link, loop.
    assert_eq!(usage.files, 7, "{usage:?}");
}

#[test]
fn a_hard_linked_file_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    write_synced(&root.join("a.bin"), &vec![3u8; 1024 * 1024]);
    let one = measure(&root, &big(), "test").unwrap();
    assert!(one.bytes >= 1024 * 1024, "{one:?}");
    std::fs::hard_link(root.join("a.bin"), root.join("b.bin")).unwrap();
    let two = measure(&root, &big(), "test").unwrap();
    assert_eq!(two.files, 2, "{two:?}");
    assert!(
        two.bytes >= one.bytes && two.bytes < one.bytes + 512 * 1024,
        "{one:?} {two:?}"
    );
}

#[test]
fn a_link_root_or_a_bound_gives_no_number() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..20 {
        std::fs::write(root.join(format!("f{i}")), b"x").unwrap();
    }
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    assert_eq!(measure(&link, &big(), "test"), Err(Incomplete::NotAFolder));
    assert_eq!(
        measure(&dir.path().join("missing"), &big(), "test"),
        Err(Incomplete::NotAFolder)
    );
    let few = Limits {
        max_entries: 5,
        deadline: None,
    };
    assert_eq!(
        measure(&root, &few, "test"),
        Err(Incomplete::TooManyEntries)
    );
}

#[test]
fn remembered_sizes_are_reused_and_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a"), vec![0u8; 8192]).unwrap();
    assert_eq!(cached(&root), None);
    let usage = measure_and_remember(&root, &big(), "test").unwrap();
    assert_eq!(cached(&root), Some(usage));
    forget(&root);
    assert_eq!(cached(&root), None);
}

fn tree(files: usize) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    for index in 0..files {
        std::fs::write(root.join(format!("f{index}")), b"x").unwrap();
    }
    (dir, root)
}

/// P0-1 regression: a root that ran out of time in one inventory is not walked again by the next
/// one, even when the next one has a larger budget (it used to restart the walk from zero).
#[tokio::test]
async fn two_inventories_walk_a_root_over_budget_once() {
    let (_dir, root) = tree(600);
    test_hooks::force_out_of_time(&root);
    let first = sizes_within(vec![root.clone()], Duration::from_secs(1)).await;
    assert!(first.is_empty(), "{first:?}");
    let second = sizes_within(vec![root.clone()], Duration::from_secs(5)).await;
    assert!(second.is_empty(), "{second:?}");
    assert_eq!(
        test_hooks::walks(&root),
        1,
        "the second inventory walked a root already known to be over budget"
    );
}

#[test]
fn an_out_of_time_result_is_reused_for_any_budget_until_forgotten() {
    let (_dir, root) = tree(600);
    let spent = Limits {
        max_entries: 1_000_000,
        deadline: Some(Instant::now()),
    };
    assert_eq!(
        measure_and_remember(&root, &spent, "test"),
        Err(Incomplete::OutOfTime)
    );
    for limits in [big(), Limits::within(2_000_000, Duration::from_secs(60))] {
        assert_eq!(
            measure_and_remember(&root, &limits, "test"),
            Err(Incomplete::OutOfTime),
            "a larger budget reuses the remembered result"
        );
    }
    assert_eq!(test_hooks::walks(&root), 1);
    forget(&root);
    assert!(measure_and_remember(&root, &big(), "test").is_ok());
    assert_eq!(test_hooks::walks(&root), 2, "forget allows a new walk");
}

#[test]
fn a_too_many_entries_result_is_reused_for_any_limit_until_forgotten() {
    let (_dir, root) = tree(20);
    let small = Limits {
        max_entries: 5,
        deadline: None,
    };
    assert_eq!(
        measure_and_remember(&root, &small, "test"),
        Err(Incomplete::TooManyEntries)
    );
    assert_eq!(
        measure_and_remember(&root, &big(), "test"),
        Err(Incomplete::TooManyEntries),
        "a larger entry limit reuses the remembered result"
    );
    assert_eq!(test_hooks::walks(&root), 1);
    forget(&root);
    assert!(measure_and_remember(&root, &big(), "test").is_ok());
    assert_eq!(test_hooks::walks(&root), 2);
}

#[test]
fn hard_links_in_different_folders_count_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b/c")).unwrap();
    write_synced(&root.join("a/x.bin"), &vec![5u8; 1024 * 1024]);
    let one = measure(&root, &big(), "test").unwrap();
    assert!(one.bytes >= 1024 * 1024, "{one:?}");
    std::fs::hard_link(root.join("a/x.bin"), root.join("b/y.bin")).unwrap();
    std::fs::hard_link(root.join("a/x.bin"), root.join("b/c/z.bin")).unwrap();
    let three = measure(&root, &big(), "test").unwrap();
    // a, b, c, x.bin, y.bin, z.bin: every name is an entry, the bytes count once.
    assert_eq!(three.files, 6, "{three:?}");
    assert!(
        three.bytes >= one.bytes && three.bytes < one.bytes + 512 * 1024,
        "{one:?} {three:?}"
    );
}

/// A file that also has a name outside the tree (a package store, a compiler cache) stays on disk
/// when the tree goes, so its bytes are not what a removal frees.
#[cfg(unix)]
#[test]
fn a_file_with_a_link_outside_the_tree_frees_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    let store = dir.path().join("store");
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(&store).unwrap();
    write_synced(&store.join("shared.bin"), &vec![7u8; 1024 * 1024]);
    std::fs::hard_link(store.join("shared.bin"), root.join("a/one.bin")).unwrap();
    std::fs::hard_link(store.join("shared.bin"), root.join("two.bin")).unwrap();
    let shared = measure(&root, &big(), "test").unwrap();
    // a, one.bin, two.bin: every name is still an entry.
    assert_eq!(shared.files, 3, "{shared:?}");
    assert!(shared.bytes < 512 * 1024, "{shared:?}");
    // Once the outside name is gone, the tree owns the bytes and they count once.
    std::fs::remove_file(store.join("shared.bin")).unwrap();
    let owned = measure(&root, &big(), "test").unwrap();
    assert!(
        owned.bytes >= 1024 * 1024 && owned.bytes < 1024 * 1024 + 512 * 1024,
        "{owned:?}"
    );
}

#[test]
fn forgetting_a_worktree_forgets_its_measured_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    let folder = root.join("node_modules");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("index.js"), b"x").unwrap();
    let usage = measure_and_remember(&folder, &big(), "test").unwrap();
    assert_eq!(cached(&folder), Some(usage));
    forget(&root);
    assert_eq!(
        cached(&folder),
        None,
        "a removed worktree takes its folders along"
    );
}

#[test]
fn disk_usage_cpu_spin_harness_reports_repeat_calls_and_thread_cpu() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    for index in 0..600 {
        std::fs::write(root.join(format!("f{index}")), b"x").unwrap();
    }
    let limits = Limits {
        max_entries: 1_000_000,
        deadline: Some(Instant::now()),
    };
    assert_eq!(
        measure_and_remember(&root, &limits, "test"),
        Err(Incomplete::OutOfTime)
    );

    let started = {
        let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
        // SAFETY: clock_gettime initializes the supplied timespec on success.
        let result =
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) };
        assert_eq!(result, 0);
        let time = unsafe { time.assume_init() };
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    };
    let mut calls = 0;
    for _ in 0..100 {
        assert_eq!(
            measure_and_remember(&root, &limits, "test"),
            Err(Incomplete::OutOfTime)
        );
        calls += 1;
    }
    let ended = {
        let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
        // SAFETY: clock_gettime initializes the supplied timespec on success.
        let result =
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) };
        assert_eq!(result, 0);
        let time = unsafe { time.assume_init() };
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    };
    println!(
        "disk_usage_harness repeat_calls={calls} thread_cpu_us={}",
        (ended - started).as_micros()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_bulk_walk_agrees_with_the_portable_walk() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    write_synced(&root.join("a/b/x.bin"), &vec![9u8; 300 * 1024]);
    std::fs::hard_link(root.join("a/b/x.bin"), root.join("a/y.bin")).unwrap();
    // A name outside the tree: neither walk counts these bytes.
    write_synced(&dir.path().join("outside.bin"), &vec![8u8; 2 * 1024 * 1024]);
    std::fs::hard_link(dir.path().join("outside.bin"), root.join("a/z.bin")).unwrap();
    for index in 0..600 {
        write_synced(&root.join(format!("a/f{index}")), b"x");
    }
    std::os::unix::fs::symlink(&root, root.join("a/loop")).unwrap();
    let device = device_of(&std::fs::symlink_metadata(&root).unwrap());
    let bulk = macos::walk(&root, device, &big())
        .expect("APFS answers getattrlistbulk")
        .result
        .unwrap();
    let portable = portable_walk(&root, device, &big()).result.unwrap();
    // a, b, x.bin, y.bin, z.bin, 600 files and the link.
    assert_eq!(bulk.files, 606, "{bulk:?}");
    assert_eq!(bulk.files, portable.files);
    // What the tree owns: x.bin once for its two names, and a whole block for each of the 600 small files, which
    // alone is more than outside.bin has.
    let own = |path: &str| allocated(&std::fs::symlink_metadata(root.join(path)).unwrap());
    let owned = own("a/b/x.bin") + (0..600).map(|i| own(&format!("a/f{i}"))).sum::<u64>();
    assert!(owned >= 300 * 1024, "{owned}");
    assert!(
        bulk.bytes >= owned && bulk.bytes - owned <= 64 * 1024,
        "{bulk:?}, the tree owns {owned}"
    );
    assert!(
        bulk.bytes.abs_diff(portable.bytes) <= 64 * 1024,
        "{bulk:?} {portable:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_walk_runs_at_background_qos_and_gives_the_thread_its_class_back() {
    fn class_now() -> libc::qos_class_t {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut relative = 0;
        // SAFETY: reads the calling thread's own QoS into two locals.
        let read = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
        };
        assert_eq!(read, 0);
        class
    }
    // SAFETY: changes the QoS class of the calling test thread only.
    let set = unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0)
    };
    assert_eq!(set, 0);
    let background = qos::Background::enter();
    assert!(background.is_some());
    assert!(matches!(
        class_now(),
        libc::qos_class_t::QOS_CLASS_BACKGROUND
    ));
    drop(background);
    assert!(matches!(
        class_now(),
        libc::qos_class_t::QOS_CLASS_USER_INITIATED
    ));

    let (_dir, root) = tree(10);
    measure(&root, &big(), "test").unwrap();
    assert!(matches!(
        class_now(),
        libc::qos_class_t::QOS_CLASS_USER_INITIATED
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn an_apfs_clone_counts_only_the_bytes_it_owns() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    write_synced(&root.join("a.bin"), &vec![4u8; 1024 * 1024]);
    let source = std::ffi::CString::new(root.join("a.bin").as_os_str().as_bytes()).unwrap();
    let clone = std::ffi::CString::new(root.join("b.bin").as_os_str().as_bytes()).unwrap();
    // SAFETY: two NUL-terminated paths.
    let cloned = unsafe { libc::clonefile(source.as_ptr(), clone.as_ptr(), 0) };
    assert_eq!(cloned, 0, "{}", std::io::Error::last_os_error());
    let device = device_of(&std::fs::symlink_metadata(&root).unwrap());
    let bulk = macos::walk(&root, device, &big())
        .expect("APFS answers getattrlistbulk")
        .result
        .unwrap();
    let portable = portable_walk(&root, device, &big()).result.unwrap();
    // Both names share every block: removing either frees nothing on its own.
    assert!(
        bulk.bytes < 512 * 1024,
        "the bulk walk counted shared blocks: {bulk:?}"
    );
    assert_eq!(bulk.files, 2);
    assert!(
        bulk.bytes.abs_diff(portable.bytes) <= 64 * 1024,
        "{bulk:?} {portable:?}"
    );
}

// P0 background CPU (2026-12-22): every cleanup pass walked each worktree again that it only
// planned to remove.
#[tokio::test]
async fn a_planned_worktree_is_walked_once_for_several_reports() {
    let (_dir, root) = tree(10);
    let first = measure_for_preview(root.clone()).await.unwrap();
    assert_eq!(measure_for_preview(root.clone()).await, Some(first));
    assert_eq!(test_hooks::walks(&root), 1);
    // A removal still measures what is there now.
    std::fs::write(root.join("new.bin"), b"x").unwrap();
    let now = measure_for_report(root.clone()).await.unwrap();
    assert_eq!(now.files, first.files + 1);
    assert_eq!(test_hooks::walks(&root), 2);
}

#[tokio::test]
async fn measure_for_report_reuses_complete_cache_until_dir_or_reclaim_changes() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let wt = data_dir.join("worktrees/repo/wt-a");
    let outside = dir.path().join("other-wt");
    std::fs::create_dir_all(wt.join("target")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(wt.join("a.txt"), b"hello").unwrap();
    std::fs::write(wt.join("target/artifact.bin"), vec![1u8; 4096]).unwrap();
    std::fs::write(outside.join("b.txt"), b"world").unwrap();

    let reclaim_file = data_dir.join("build-output-reclaim.json");
    watch_reclaim_file(data_dir.clone(), reclaim_file.clone());

    let first = measure_for_report(wt.clone()).await.unwrap();
    let second = measure_for_report(wt.clone()).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(
        test_hooks::walks(&wt),
        1,
        "unchanged worktree must reuse Complete cache in measure_for_report"
    );

    // Measure an unrelated worktree outside `data_dir` too.
    let outside_first = measure_for_report(outside.clone()).await.unwrap();
    assert_eq!(test_hooks::walks(&outside), 1);

    // Creating a new file in `wt` invalidates its cached Complete entry.
    std::fs::write(wt.join("added.txt"), b"changed").unwrap();
    let after_dir_edit = measure_for_report(wt.clone()).await.unwrap();
    assert_eq!(after_dir_edit.files, first.files + 1);
    assert_eq!(test_hooks::walks(&wt), 2);

    // Updating scoped `build-output-reclaim.json` invalidates worktrees under `data_dir`,
    // without invalidating unrelated worktrees outside that scope.
    std::fs::write(&reclaim_file, b"{\"reclaimed\":1}").unwrap();
    let after_reclaim = measure_for_report(wt.clone()).await.unwrap();
    assert_eq!(after_reclaim, after_dir_edit);
    assert_eq!(
        test_hooks::walks(&wt),
        3,
        "build-output-reclaim.json change must invalidate cached worktrees in its scope"
    );
    assert_eq!(
        measure_for_report(outside.clone()).await.unwrap(),
        outside_first
    );
    assert_eq!(
        test_hooks::walks(&outside),
        1,
        "reclaim file in another scope must not invalidate unrelated worktrees"
    );
}

#[test]
fn heavy_walk_paces_periodically_without_losing_accuracy() {
    let (_dir, root) = tree(2_200);
    let usage = measure(&root, &big(), "test.pace").unwrap();
    assert_eq!(usage.files, 2_200);
    assert!(
        test_hooks::paces(&root) >= 1,
        "heavy walk (>2048 entries) must hit pacing checkpoints"
    );
}
