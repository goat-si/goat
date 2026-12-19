use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use super::*;
use crate::cua::driver::{
    DAEMON_SOCKET_FILE, UNIX_SUN_PATH_LIMIT, prepare_unix_daemon_endpoint_with_env,
};
use crate::cua::permissions::validate_xdg_runtime_dir;

#[test]
fn verify_ancestor_chain_rejects_symlink_and_writable_non_sticky_and_accepts_sticky_tmp() {
    // Sticky /tmp must be accepted.
    let tmp_child = Path::new("/tmp/goat2-cua-ancestor-check-nonexistent-leaf");
    assert!(
        verify_ancestor_chain(tmp_child).is_ok(),
        "/tmp with sticky bit should be accepted as an ancestor"
    );

    let root = tempfile::tempdir().unwrap();
    let real_parent = root.path().join("real-parent");
    std::fs::create_dir(&real_parent).unwrap();
    std::fs::set_permissions(&real_parent, std::fs::Permissions::from_mode(0o700)).unwrap();

    // Symlink ancestor must be rejected.
    let symlink_parent = root.path().join("sym-parent");
    std::os::unix::fs::symlink(&real_parent, &symlink_parent).unwrap();
    let via_symlink = symlink_parent.join("leaf");
    let err = verify_ancestor_chain(&via_symlink).expect_err("symlink ancestor must be rejected");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert!(
        err.to_string().contains("symlink"),
        "expected symlink error, got: {err}"
    );

    // Group-writable (0770) and world-writable (0777) non-sticky ancestors must be rejected.
    for bad_mode in [0o770, 0o757, 0o777] {
        let unsafe_parent = root.path().join(format!("unsafe-{bad_mode:o}"));
        std::fs::create_dir(&unsafe_parent).unwrap();
        std::fs::set_permissions(&unsafe_parent, std::fs::Permissions::from_mode(bad_mode))
            .unwrap();
        let leaf = unsafe_parent.join("leaf");
        let err = verify_ancestor_chain(&leaf)
            .expect_err("group/world-writable non-sticky ancestor must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            err.to_string().contains("sticky"),
            "expected sticky-bit error for mode {bad_mode:o}, got: {err}"
        );
    }

    // Sticky group/world-writable parent (01777) is accepted.
    let sticky_parent = root.path().join("sticky-parent");
    std::fs::create_dir(&sticky_parent).unwrap();
    std::fs::set_permissions(&sticky_parent, std::fs::Permissions::from_mode(0o1777)).unwrap();
    assert!(verify_ancestor_chain(&sticky_parent.join("leaf")).is_ok());

    // Relative path and parent traversal must be rejected.
    assert_eq!(
        verify_ancestor_chain(Path::new("relative/dir"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        verify_ancestor_chain(&root.path().join("a/../b"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn create_and_verify_private_dir_never_creates_through_symlink_and_enforces_0700() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("real");
    std::fs::create_dir(&target).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    // Creating a leaf through a symlinked ancestor must fail and not create anything inside `target`.
    let through_link = link.join("nested").join("leaf");
    let err = create_and_verify_private_dir(&through_link)
        .expect_err("must not create private dir through symlink");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert!(!target.join("nested").exists());

    // Passing a symlink directly as the leaf must also fail.
    assert!(create_and_verify_private_dir(&link).is_err());

    // Existing dir with loose permissions (0755) is tightened to 0700 via fd.
    let loose = root.path().join("loose");
    std::fs::create_dir(&loose).unwrap();
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
    create_and_verify_private_dir(&loose).expect("tightens own dir to 0700");
    let mode = std::fs::symlink_metadata(&loose).unwrap().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn verify_existing_private_dir_never_mutates_xdg_runtime_dir_and_rejects_bad_mode_or_symlink() {
    let root = tempfile::tempdir().unwrap();
    let loose_rt = root.path().join("xdg-0755");
    std::fs::create_dir(&loose_rt).unwrap();
    std::fs::set_permissions(&loose_rt, std::fs::Permissions::from_mode(0o755)).unwrap();

    let err = verify_existing_private_dir(&loose_rt).expect_err("0755 must be rejected");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    // Must NEVER mutate permissions on an existing runtime dir.
    let mode_after = std::fs::symlink_metadata(&loose_rt).unwrap().mode() & 0o777;
    assert_eq!(mode_after, 0o755, "XDG_RUNTIME_DIR must never be mutated");

    let good_rt = root.path().join("xdg-0700");
    std::fs::create_dir(&good_rt).unwrap();
    std::fs::set_permissions(&good_rt, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(verify_existing_private_dir(&good_rt).is_ok());

    let link_rt = root.path().join("xdg-link");
    std::os::unix::fs::symlink(&good_rt, &link_rt).unwrap();
    assert!(verify_existing_private_dir(&link_rt).is_err());

    // validate_xdg_runtime_dir rejects compromised (symlink or writable non-sticky) ancestors too.
    let sym_parent = root.path().join("sym-parent-xdg");
    std::os::unix::fs::symlink(&good_rt, &sym_parent).unwrap();
    let nested_under_sym = good_rt.join("nested");
    std::fs::create_dir(&nested_under_sym).unwrap();
    std::fs::set_permissions(&nested_under_sym, std::fs::Permissions::from_mode(0o700)).unwrap();
    let issue = validate_xdg_runtime_dir(Some(&sym_parent.join("nested")))
        .expect("symlinked ancestor of XDG_RUNTIME_DIR must be rejected");
    assert!(issue.contains("ancestor"), "{issue}");
}

#[test]
fn acquire_private_dir_flock_enforces_exclusive_lock_and_rejects_symlink_lockfile() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("priv");
    create_and_verify_private_dir(&dir).unwrap();

    let lock = acquire_private_dir_flock(&dir).expect("initial flock succeeds");
    let lock_meta = std::fs::symlink_metadata(dir.join(PRIVATE_DIR_LOCK_FILE)).unwrap();
    assert_eq!(lock_meta.mode() & 0o777, 0o600);

    // Second concurrent non-blocking lock on the same dir returns WouldBlock without deadlocking.
    let contended = acquire_private_dir_flock(&dir).expect_err("contended lock must fail fast");
    assert_eq!(contended.kind(), io::ErrorKind::WouldBlock);

    drop(lock);
    let reacquired = acquire_private_dir_flock(&dir).expect("lock succeeds after release");
    drop(reacquired);

    // Replace lockfile with a symlink -> must be rejected via O_NOFOLLOW.
    let decoy = root.path().join("decoy");
    std::fs::write(&decoy, b"decoy").unwrap();
    std::fs::remove_file(dir.join(PRIVATE_DIR_LOCK_FILE)).unwrap();
    std::os::unix::fs::symlink(&decoy, dir.join(PRIVATE_DIR_LOCK_FILE)).unwrap();
    assert!(
        acquire_private_dir_flock(&dir).is_err(),
        "symlinked .dir.lock must be rejected"
    );
}

#[test]
fn acquire_private_dir_flock_releases_on_drop_even_while_forked_fd_copy_lives() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("priv-fork-copy");
    create_and_verify_private_dir(&dir).unwrap();

    let lock = acquire_private_dir_flock(&dir).expect("initial flock succeeds");
    // Lock descriptor must be O_CLOEXEC so an exec'd child never keeps it.
    let fd_flags = unsafe { libc::fcntl(lock.as_file().as_raw_fd(), libc::F_GETFD) };
    assert!(fd_flags >= 0, "fcntl(F_GETFD) failed");
    assert_ne!(
        fd_flags & libc::FD_CLOEXEC,
        0,
        "lock file descriptor must have FD_CLOEXEC set"
    );

    // Stand in for a parallel thread's forked child holding a copy of the same open file
    // description between fork() and execve().
    let forked_copy = lock.as_file().try_clone().expect("dup lock fd");
    drop(lock);

    // Dropping the lock must explicitly unlock (LOCK_UN) so the next holder acquires immediately
    // without waiting on the transient forked copy.
    let reacquired = acquire_private_dir_flock(&dir)
        .expect("lock must succeed after drop while forked copy lives");
    drop(forked_copy);

    // Closing the old forked copy must NOT release the newly acquired lock on its own open file description.
    let contended = acquire_private_dir_flock(&dir)
        .expect_err("reacquired lock must remain held after old forked copy closes");
    assert_eq!(contended.kind(), io::ErrorKind::WouldBlock);
    drop(reacquired);
}

#[test]
fn prepare_unix_daemon_endpoint_fallback_order_xdg_then_tmpdir_then_tmp() {
    use std::os::unix::ffi::OsStrExt;

    let root = tempfile::tempdir().unwrap();
    let long_state = root
        .path()
        .join("a".repeat(45))
        .join("b".repeat(45))
        .join("c".repeat(45));
    assert!(
        long_state
            .join(DAEMON_SOCKET_FILE)
            .as_os_str()
            .as_bytes()
            .len()
            >= UNIX_SUN_PATH_LIMIT
    );

    // 1. Valid 0700 XDG_RUNTIME_DIR wins over TMPDIR and /tmp.
    let good_xdg = root.path().join("xdg");
    std::fs::create_dir(&good_xdg).unwrap();
    std::fs::set_permissions(&good_xdg, std::fs::Permissions::from_mode(0o700)).unwrap();
    let good_tmp = root.path().join("tmp");
    std::fs::create_dir(&good_tmp).unwrap();
    std::fs::set_permissions(&good_tmp, std::fs::Permissions::from_mode(0o700)).unwrap();

    let ep_xdg =
        prepare_unix_daemon_endpoint_with_env(&long_state, Some(&good_xdg), Some(&good_tmp))
            .expect("valid XDG_RUNTIME_DIR fallback");
    assert!(
        ep_xdg.starts_with(&good_xdg.to_string_lossy().into_owned()),
        "expected XDG_RUNTIME_DIR fallback, got: {ep_xdg}"
    );
    assert!(ep_xdg.len() < UNIX_SUN_PATH_LIMIT);

    // 2. Bad XDG_RUNTIME_DIR (0755 or symlink) is NOT used and NOT mutated; falls back to TMPDIR
    //    creating `<TMPDIR>/goat2-cua-<uid>` with mode 0700 and `.dir.lock`.
    let bad_xdg = root.path().join("xdg-bad");
    std::fs::create_dir(&bad_xdg).unwrap();
    std::fs::set_permissions(&bad_xdg, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ep_tmpdir =
        prepare_unix_daemon_endpoint_with_env(&long_state, Some(&bad_xdg), Some(&good_tmp))
            .expect("TMPDIR fallback after bad XDG_RUNTIME_DIR");
    assert_eq!(
        std::fs::symlink_metadata(&bad_xdg).unwrap().mode() & 0o777,
        0o755,
        "must never mutate bad XDG_RUNTIME_DIR permissions"
    );
    let uid = current_euid();
    let expected_tmpdir_sub = good_tmp.join(format!("goat2-cua-{uid}"));
    assert!(
        ep_tmpdir.starts_with(&expected_tmpdir_sub.to_string_lossy().into_owned()),
        "expected TMPDIR/goat2-cua-<uid> fallback, got: {ep_tmpdir}"
    );
    assert_eq!(
        std::fs::symlink_metadata(&expected_tmpdir_sub)
            .unwrap()
            .mode()
            & 0o777,
        0o700
    );
    assert!(expected_tmpdir_sub.join(PRIVATE_DIR_LOCK_FILE).is_file());

    // 3. Symlinked or world-writable non-sticky TMPDIR is refused (nothing created inside it) and
    //    falls back to `/tmp/goat2-cua-<uid>`.
    let real_decoy_tmp = root.path().join("decoy-tmp");
    std::fs::create_dir(&real_decoy_tmp).unwrap();
    let symlink_tmp = root.path().join("sym-tmp");
    std::os::unix::fs::symlink(&real_decoy_tmp, &symlink_tmp).unwrap();
    let ep_from_sym_tmp =
        prepare_unix_daemon_endpoint_with_env(&long_state, None, Some(&symlink_tmp))
            .expect("falls back to /tmp when TMPDIR is a symlink");
    assert!(
        ep_from_sym_tmp.starts_with("/tmp/goat2-cua-"),
        "expected /tmp fallback, got: {ep_from_sym_tmp}"
    );
    assert!(
        !real_decoy_tmp.join(format!("goat2-cua-{uid}")).exists(),
        "must never create subdir through symlinked TMPDIR"
    );

    let unsafe_tmp = root.path().join("world-writable-tmp");
    std::fs::create_dir(&unsafe_tmp).unwrap();
    std::fs::set_permissions(&unsafe_tmp, std::fs::Permissions::from_mode(0o777)).unwrap();
    let ep_from_unsafe_tmp =
        prepare_unix_daemon_endpoint_with_env(&long_state, None, Some(&unsafe_tmp))
            .expect("falls back to /tmp when TMPDIR is world-writable non-sticky");
    assert!(
        ep_from_unsafe_tmp.starts_with("/tmp/goat2-cua-"),
        "expected /tmp fallback, got: {ep_from_unsafe_tmp}"
    );
    assert!(
        !unsafe_tmp.join(format!("goat2-cua-{uid}")).exists(),
        "must never create subdir under unsafe non-sticky TMPDIR"
    );
}
