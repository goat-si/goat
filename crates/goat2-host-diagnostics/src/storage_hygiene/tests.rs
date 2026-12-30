#[cfg(unix)]
use super::confined::*;
use super::*;

fn set_mtime(path: &Path, when: SystemTime) {
    let f = fs::File::options().write(true).open(path).unwrap();
    f.set_modified(when).unwrap();
}

#[test]
fn audit_is_read_only_and_reclaim_requires_opt_in_and_containment() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    let old_scratch = cache_root.join("scratch").join("stale-lane");
    let fresh_scratch = cache_root.join("scratch").join("fresh-lane");
    let locked_scratch = cache_root.join("scratch").join("locked-lane");
    let old_wt = data_dir.join("worktrees").join("proj").join("wt-old");
    let sims = tmp.path().join("sims");
    let old_sim = sims.join("UDID-OLD");

    for d in [
        &old_scratch,
        &fresh_scratch,
        &locked_scratch,
        &old_wt,
        &old_sim,
    ] {
        fs::create_dir_all(d).unwrap();
    }
    let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
    let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
    let recent = now - Duration::from_secs(5 * 86_400);

    let f_old = old_scratch.join("capture.bin");
    fs::write(&f_old, vec![1u8; 256]).unwrap();
    set_mtime(&f_old, old);

    let f_fresh = fresh_scratch.join("recent.bin");
    fs::write(&f_fresh, vec![2u8; 128]).unwrap();
    set_mtime(&f_fresh, recent);

    let f_locked = locked_scratch.join("run.lock");
    fs::write(&f_locked, b"1").unwrap();
    set_mtime(&f_locked, old);

    let f_wt = old_wt.join("README.md");
    fs::write(&f_wt, b"worktree").unwrap();
    set_mtime(&f_wt, old);

    let f_sim = old_sim.join("device.plist");
    fs::write(
        &f_sim,
        "<key>name</key><string>Old Sim</string><key>state</key><integer>1</integer>",
    )
    .unwrap();
    set_mtime(&f_sim, old);

    let roots = HygieneRoots {
        data_dir: data_dir.clone(),
        cache_root: Some(cache_root.clone()),
        simulators_root: Some(sims),
        avds_root: None,
        home_dir: Some(home),
    };

    // Audit reports stale scratch, stale worktree (report-only), and stale sim (report-only).
    let report = audit_storage_hygiene(&roots, 30, now);
    assert_eq!(report.reclaimable_scratch_bytes, 256);
    assert!(report.items.iter().any(
        |i| i.kind == HygieneItemKind::TempWorktree && i.state == HygieneItemState::ReportOnly
    ));
    assert!(
        report.items.iter().any(
            |i| i.kind == HygieneItemKind::Simulator && i.state == HygieneItemState::ReportOnly
        )
    );

    // Dry-run deletes NOTHING.
    let preview = reclaim_stale_scratch(&roots, 30, false, now).unwrap();
    assert!(preview.dry_run);
    assert_eq!(preview.freed_bytes, 0);
    assert_eq!(preview.entries.len(), 1);
    assert!(old_scratch.exists());

    // Apply removes ONLY stale unlocked owned scratch entry; fresh, locked, worktree, sim, and data_dir stay intact!
    let applied = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
    assert!(!applied.dry_run);
    #[cfg(unix)]
    {
        assert_eq!(applied.freed_bytes, 256);
        assert!(!old_scratch.exists());
    }
    assert!(fresh_scratch.exists());
    assert!(locked_scratch.exists());
    assert!(old_wt.exists());
    assert!(old_sim.exists());
    assert!(data_dir.exists());
}

#[test]
fn truncated_deep_scratch_dir_fails_closed_and_is_not_reclaimed() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    let mut deep = cache_root.join("derived").join("deep-build");
    // Exceed MAX_AUDIT_DEPTH (8) so folder_facts sets truncated = true.
    for i in 0..10 {
        deep = deep.join(format!("d{i}"));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    let leaf = deep.join("active.lock");
    fs::write(&leaf, b"1").unwrap();
    let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
    let roots = HygieneRoots {
        data_dir,
        cache_root: Some(cache_root.clone()),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home),
    };
    let report = audit_storage_hygiene(&roots, 30, now);
    assert_eq!(
        report.reclaimable_scratch_bytes, 0,
        "truncated deep folder must fail closed and never be marked reclaimable"
    );
    let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
    assert_eq!(res.freed_bytes, 0);
    assert!(leaf.exists());
}

#[test]
fn refuses_reclaim_overlapping_live_data_dir_or_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    fs::create_dir_all(data_dir.join("scratch")).unwrap();
    let roots = HygieneRoots {
        data_dir: data_dir.clone(),
        cache_root: Some(data_dir.clone()),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home.clone()),
    };
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 86_400);
    assert!(reclaim_stale_scratch(&roots, 30, true, now).is_err());
    assert!(validate_reclaim_root(&home, &roots).is_err());

    #[cfg(unix)]
    {
        let cache_root = home.join(".cache").join("goat2");
        let scratch = cache_root.join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        let escape_target = tmp.path().join("outside-keep");
        fs::create_dir_all(&escape_target).unwrap();
        fs::write(escape_target.join("keep.txt"), b"important").unwrap();
        std::os::unix::fs::symlink(&escape_target, scratch.join("sneaky")).unwrap();
        let safe_roots = HygieneRoots {
            data_dir,
            cache_root: Some(cache_root),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home),
        };
        let res = reclaim_stale_scratch(&safe_roots, 30, true, now).unwrap();
        assert_eq!(res.freed_bytes, 0);
        assert!(escape_target.join("keep.txt").exists());
    }
}

#[cfg(unix)]
#[test]
fn reclaim_refuses_and_restores_on_nested_symlink_dotlock_flock_and_fifo() {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    let scratch = cache_root.join("scratch");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&scratch).unwrap();

    let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
    let old = SystemTime::now() - Duration::from_secs(10 * 86_400);

    // 1. Stale directory containing a nested symlink to an outside directory.
    let outside = tmp.path().join("outside-target");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("precious.txt"), b"keep").unwrap();
    let dir_with_link = scratch.join("with-nested-symlink");
    fs::create_dir_all(&dir_with_link).unwrap();
    fs::write(dir_with_link.join("data.bin"), vec![1u8; 64]).unwrap();
    set_mtime(&dir_with_link.join("data.bin"), old);
    std::os::unix::fs::symlink(&outside, dir_with_link.join("escape")).unwrap();

    // 2. Stale directory containing a leading-dot `.lock` file.
    let dir_with_dotlock = scratch.join("with-dotlock");
    fs::create_dir_all(&dir_with_dotlock).unwrap();
    fs::write(dir_with_dotlock.join("data.bin"), vec![2u8; 64]).unwrap();
    set_mtime(&dir_with_dotlock.join("data.bin"), old);
    fs::write(dir_with_dotlock.join(".lock"), b"1").unwrap();
    set_mtime(&dir_with_dotlock.join(".lock"), old);

    // 3. Stale directory containing a file held under an active OS flock.
    let dir_with_flock = scratch.join("with-flock");
    fs::create_dir_all(&dir_with_flock).unwrap();
    let locked_file_path = dir_with_flock.join("active.bin");
    fs::write(&locked_file_path, vec![3u8; 64]).unwrap();
    set_mtime(&locked_file_path, old);
    let locked_file = fs::File::open(&locked_file_path).unwrap();
    assert_eq!(
        unsafe { libc::flock(locked_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );

    // 4. Stale directory containing a FIFO special file.
    let dir_with_fifo = scratch.join("with-fifo");
    fs::create_dir_all(&dir_with_fifo).unwrap();
    fs::write(dir_with_fifo.join("data.bin"), vec![4u8; 64]).unwrap();
    set_mtime(&dir_with_fifo.join("data.bin"), old);
    let fifo_path = dir_with_fifo.join("pipe");
    let fifo_c = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);

    let roots = HygieneRoots {
        data_dir,
        cache_root: Some(cache_root),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home),
    };

    let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
    assert_eq!(
        res.freed_bytes, 0,
        "unsafe entries must not be deleted: {res:?}"
    );
    assert!(
        dir_with_link.join("data.bin").exists(),
        "nested-symlink dir must be restored"
    );
    assert!(outside.join("precious.txt").exists());
    assert!(
        dir_with_dotlock.join("data.bin").exists(),
        "dotlock dir must stay intact"
    );
    assert!(
        dir_with_flock.join("active.bin").exists(),
        "flocked dir must stay intact"
    );
    assert!(
        dir_with_fifo.join("data.bin").exists(),
        "fifo dir must be restored"
    );

    // No leftover quarantine entries in scratch/.
    for entry in fs::read_dir(&scratch).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".goat2-reclaim-"),
            "quarantine entry leaked: {name}"
        );
    }

    drop(locked_file);
}

#[cfg(unix)]
struct HookResetGuard;

#[cfg(unix)]
impl Drop for HookResetGuard {
    fn drop(&mut self) {
        TEST_PRE_RENAME_HOOK.with(|cell| *cell.borrow_mut() = None);
        TEST_POST_RENAME_HOOK.with(|cell| *cell.borrow_mut() = None);
    }
}

#[cfg(unix)]
#[test]
fn post_quarantine_toctou_swap_and_concurrent_leaf_recreation_restore_non_destructively() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    let scratch = cache_root.join("scratch");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&scratch).unwrap();

    let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
    let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
    let fresh = now - Duration::from_secs(2 * 86_400);
    let roots = HygieneRoots {
        data_dir: data_dir.clone(),
        cache_root: Some(cache_root.clone()),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home.clone()),
    };

    // Case A: Pre-rename inode swap (entry replaced with a symlink right before renameat).
    let outside = tmp.path().join("outside-keep");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside").unwrap();
    let swap_dir = scratch.join("swap-target");
    fs::create_dir_all(&swap_dir).unwrap();
    fs::write(swap_dir.join("old.bin"), vec![1u8; 32]).unwrap();
    set_mtime(&swap_dir.join("old.bin"), old);

    {
        let _guard = HookResetGuard;
        let outside_clone = outside.clone();
        TEST_PRE_RENAME_HOOK.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(move |sub_root, name| {
                let target = sub_root.join(name);
                let _ = fs::remove_dir_all(&target);
                std::os::unix::fs::symlink(&outside_clone, &target).unwrap();
            }));
        });
        let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
        assert_eq!(res.freed_bytes, 0);
        assert_eq!(res.entries.len(), 1);
        assert_eq!(res.entries[0].outcome, "refused_unsafe");
        assert!(outside.join("keep.txt").exists());
        let meta = fs::symlink_metadata(&swap_dir).unwrap();
        assert!(
            meta.file_type().is_symlink(),
            "quarantined swapped symlink must be restored to original name"
        );
    }
    fs::remove_file(&swap_dir).unwrap();

    // Case B: Post-quarantine freshness mismatch + concurrent sibling recreation at original leaf.
    let raced_dir = scratch.join("raced-dir");
    fs::create_dir_all(&raced_dir).unwrap();
    fs::write(raced_dir.join("stale.bin"), b"original-quarantined").unwrap();
    set_mtime(&raced_dir.join("stale.bin"), old);

    {
        let _guard = HookResetGuard;
        TEST_POST_RENAME_HOOK.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(move |sub_root, name, quarantine| {
                // Mutate quarantined entry so post-quarantine freshness check rejects it.
                let q_file = sub_root.join(quarantine).join("fresh.bin");
                fs::write(&q_file, b"active-now").unwrap();
                set_mtime(&q_file, fresh);
                // Concurrently recreate a brand-new directory at the original leaf name.
                let recreated = sub_root.join(name);
                fs::create_dir_all(&recreated).unwrap();
                fs::write(recreated.join("brand-new.txt"), b"do-not-clobber").unwrap();
            }));
        });
        let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
        assert_eq!(res.freed_bytes, 0);
        assert_eq!(res.entries.len(), 1);
        assert_eq!(res.entries[0].outcome, "refused_unsafe");
    }

    // Newly recreated leaf must remain intact with its new content.
    assert_eq!(
        fs::read(raced_dir.join("brand-new.txt")).unwrap(),
        b"do-not-clobber"
    );
    // Original refused entry must be preserved under `.storage-kept-*` with original content.
    let kept_dirs: Vec<PathBuf> = fs::read_dir(&scratch)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".storage-kept-"))
        })
        .collect();
    assert_eq!(
        kept_dirs.len(),
        1,
        "expected 1 preserved .storage-kept-* dir"
    );
    assert_eq!(
        fs::read(kept_dirs[0].join("stale.bin")).unwrap(),
        b"original-quarantined"
    );

    // Subsequent audit and reclaim must skip `.storage-kept-*` and leave it untouched.
    let future_now = now + Duration::from_secs(120 * 86_400);
    let second = reclaim_stale_scratch(&roots, 30, true, future_now).unwrap();
    assert!(
        !second
            .entries
            .iter()
            .any(|e| e.name.starts_with(".storage-kept-")),
        "preserved .storage-kept-* entry must be skipped: {second:?}"
    );
    assert!(kept_dirs[0].join("stale.bin").exists());
}

#[cfg(unix)]
#[test]
fn verify_node_staleness_respects_renameat_root_ctime_and_rejects_fresh_descendant_ctime() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(200 * 86_400);
    let cutoff = Duration::from_secs(30 * 86_400);
    let stale = now - Duration::from_secs(45 * 86_400);
    let fresh = now - Duration::from_secs(5 * 86_400);
    let future = now + Duration::from_secs(60);

    // Depth 0: POSIX renameat sets `node_ctime = now`, while `node_mtime` and `pre_rename_ctime`
    // remain stale -> MUST PASS so real-time production reclaim works.
    assert!(verify_node_staleness(0, stale, now, stale, cutoff, now).is_ok());
    // Depth 0: fresh pre-rename ctime or future mtime -> MUST FAIL CLOSED.
    assert!(verify_node_staleness(0, stale, now, fresh, cutoff, now).is_err());
    assert!(verify_node_staleness(0, future, now, stale, cutoff, now).is_err());

    // Depth 1 (descendant): `cp -a` preserves old `node_mtime` but sets fresh `node_ctime`
    // -> MUST FAIL CLOSED.
    assert!(verify_node_staleness(1, stale, fresh, stale, cutoff, now).is_err());
    assert!(verify_node_staleness(1, stale, stale, stale, cutoff, now).is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_openat2_errors_fail_closed_without_downgrade_and_restore_quarantined_entries() {
    use crate::storage_breakdown::unix::set_test_openat2_deny;

    struct Openat2Guard;
    impl Drop for Openat2Guard {
        fn drop(&mut self) {
            set_test_openat2_deny(&[], 0);
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let cache_root = home.join(".cache").join("goat2");
    let scratch = cache_root.join("scratch");
    let entry_dir = scratch.join("stale-bind-test");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&entry_dir).unwrap();

    let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
    let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
    let child = entry_dir.join("child.bin");
    fs::write(&child, vec![9u8; 48]).unwrap();
    set_mtime(&child, old);

    let roots = HygieneRoots {
        data_dir,
        cache_root: Some(cache_root),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home),
    };

    for errno in [libc::ENOSYS, libc::EXDEV, libc::EPERM] {
        for deny_name in [b"scratch".as_slice(), b"stale-bind-test", b"child.bin"] {
            let _guard = Openat2Guard;
            set_test_openat2_deny(&[deny_name], errno);
            let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
            assert_eq!(
                res.freed_bytes,
                0,
                "errno={errno} deny={:?} must fail closed: {res:?}",
                String::from_utf8_lossy(deny_name)
            );
            assert!(
                child.exists(),
                "errno={errno} deny={:?} must restore/preserve child",
                String::from_utf8_lossy(deny_name)
            );
            for ent in fs::read_dir(&scratch).unwrap().flatten() {
                let n = ent.file_name().to_string_lossy().into_owned();
                assert!(
                    !n.starts_with(".goat2-reclaim-"),
                    "quarantine leaked for errno={errno}: {n}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn refuses_dangling_cache_root_symlink_symlink_subroot_and_nested_goat2_ancestor() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    fs::create_dir_all(&home).unwrap();

    let now = SystemTime::now() + Duration::from_secs(90 * 86_400);

    // 1. Dangling symlink cache_root fails fast instead of returning Ok.
    let dangling_cache = home.join("dangling-cache");
    std::os::unix::fs::symlink(tmp.path().join("does-not-exist"), &dangling_cache).unwrap();
    let dangling_roots = HygieneRoots {
        data_dir: data_dir.clone(),
        cache_root: Some(dangling_cache),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home.clone()),
    };
    assert!(reclaim_stale_scratch(&dangling_roots, 30, false, now).is_err());

    // 2. Deeply nested path inside a `.goat2*` ancestor is rejected by validate_reclaim_root.
    let nested_goat2 = tmp
        .path()
        .join(".goat2-prod")
        .join("a")
        .join("b")
        .join("scratch");
    fs::create_dir_all(&nested_goat2).unwrap();
    let safe_roots = HygieneRoots {
        data_dir: data_dir.clone(),
        cache_root: None,
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home.clone()),
    };
    assert!(validate_reclaim_root(&nested_goat2, &safe_roots).is_err());

    // 3. Symlink `scratch/` sub-root fails closed.
    let cache_root = home.join(".cache").join("goat2");
    fs::create_dir_all(&cache_root).unwrap();
    let outside = tmp.path().join("outside-scratch");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"precious").unwrap();
    std::os::unix::fs::symlink(&outside, cache_root.join("scratch")).unwrap();
    let sub_roots = HygieneRoots {
        data_dir,
        cache_root: Some(cache_root),
        simulators_root: None,
        avds_root: None,
        home_dir: Some(home),
    };
    let res = reclaim_stale_scratch(&sub_roots, 30, true, now).unwrap();
    assert_eq!(res.freed_bytes, 0);
    assert!(outside.join("keep.txt").exists());
}
