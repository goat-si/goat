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

    let usage = measure(&root, &big()).unwrap();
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
    let one = measure(&root, &big()).unwrap();
    assert!(one.bytes >= 1024 * 1024, "{one:?}");
    std::fs::hard_link(root.join("a.bin"), root.join("b.bin")).unwrap();
    let two = measure(&root, &big()).unwrap();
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
    assert_eq!(measure(&link, &big()), Err(Incomplete::NotAFolder));
    assert_eq!(
        measure(&dir.path().join("missing"), &big()),
        Err(Incomplete::NotAFolder)
    );
    let few = Limits {
        max_entries: 5,
        deadline: None,
    };
    assert_eq!(measure(&root, &few), Err(Incomplete::TooManyEntries));
}

#[test]
fn remembered_sizes_are_reused_and_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a"), vec![0u8; 8192]).unwrap();
    assert_eq!(cached(&root), None);
    let usage = measure_and_remember(&root, &big()).unwrap();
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
        measure_and_remember(&root, &spent),
        Err(Incomplete::OutOfTime)
    );
    for limits in [big(), Limits::within(2_000_000, Duration::from_secs(60))] {
        assert_eq!(
            measure_and_remember(&root, &limits),
            Err(Incomplete::OutOfTime),
            "a larger budget reuses the remembered result"
        );
    }
    assert_eq!(test_hooks::walks(&root), 1);
    forget(&root);
    assert!(measure_and_remember(&root, &big()).is_ok());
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
        measure_and_remember(&root, &small),
        Err(Incomplete::TooManyEntries)
    );
    assert_eq!(
        measure_and_remember(&root, &big()),
        Err(Incomplete::TooManyEntries),
        "a larger entry limit reuses the remembered result"
    );
    assert_eq!(test_hooks::walks(&root), 1);
    forget(&root);
    assert!(measure_and_remember(&root, &big()).is_ok());
    assert_eq!(test_hooks::walks(&root), 2);
}

#[test]
fn hard_links_in_different_folders_count_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b/c")).unwrap();
    write_synced(&root.join("a/x.bin"), &vec![5u8; 1024 * 1024]);
    let one = measure(&root, &big()).unwrap();
    assert!(one.bytes >= 1024 * 1024, "{one:?}");
    std::fs::hard_link(root.join("a/x.bin"), root.join("b/y.bin")).unwrap();
    std::fs::hard_link(root.join("a/x.bin"), root.join("b/c/z.bin")).unwrap();
    let three = measure(&root, &big()).unwrap();
    // a, b, c, x.bin, y.bin, z.bin: every name is an entry, the bytes count once.
    assert_eq!(three.files, 6, "{three:?}");
    assert!(
        three.bytes >= one.bytes && three.bytes < one.bytes + 512 * 1024,
        "{one:?} {three:?}"
    );
}

#[test]
fn forgetting_a_worktree_forgets_its_measured_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("wt");
    let folder = root.join("node_modules");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("index.js"), b"x").unwrap();
    let usage = measure_and_remember(&folder, &big()).unwrap();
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
        measure_and_remember(&root, &limits),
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
            measure_and_remember(&root, &limits),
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
