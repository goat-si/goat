use super::*;
use std::path::Path;

#[test]
fn rejects_roots_home_wsl_and_system_paths_and_allows_safe_subpaths() {
    let home = Path::new("/home/alice");

    // Filesystem & volume roots.
    for root in [
        "/",
        "///",
        "C:\\",
        "C:/",
        "c:",
        "\\\\?\\C:\\",
        "\\\\server\\share",
        "\\\\?\\UNC\\server\\share",
        "/mnt/c",
        "/mnt/D/",
    ] {
        assert_eq!(
            validate_safe_delete_path_with_home(Path::new(root), Some(home)).unwrap_err(),
            SafeDeleteError::FilesystemRoot,
            "expected FilesystemRoot for {root}"
        );
    }

    // Home / user profile roots (Unix, macOS, Windows, WSL, and ancestors of $HOME).
    for profile in [
        "/home",
        "/home/alice",
        "/home/bob",
        "/Users",
        "/Users/alice",
        "/root",
        "C:\\Users",
        "C:\\Users\\alice",
        "C:/users/Bob/",
        "/mnt/c/Users",
        "/mnt/c/Users/alice",
        "/mnt/C/users/Bob/",
    ] {
        assert_eq!(
            validate_safe_delete_path_with_home(Path::new(profile), Some(home)).unwrap_err(),
            SafeDeleteError::HomeOrUserProfileRoot,
            "expected HomeOrUserProfileRoot for {profile}"
        );
    }

    // Custom $HOME and its ancestor must be rejected too.
    let custom_home = Path::new("/srv/profiles/jdoe");
    assert_eq!(
        validate_safe_delete_path_with_home(Path::new("/srv/profiles/jdoe"), Some(custom_home))
            .unwrap_err(),
        SafeDeleteError::HomeOrUserProfileRoot
    );
    assert_eq!(
        validate_safe_delete_path_with_home(Path::new("/srv/profiles"), Some(custom_home))
            .unwrap_err(),
        SafeDeleteError::HomeOrUserProfileRoot
    );

    // System roots & immutable OS subtrees.
    for sys in [
        "/etc",
        "/etc/nginx",
        "/usr",
        "/usr/local/bin",
        "/System",
        "/System/Library",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/boot",
        "/dev",
        "/proc",
        "/sys",
        "/run",
        "/tmp",
        "/var",
        "/private",
        "/private/etc",
        "/private/etc/hosts",
        "/private/var",
        "/private/tmp",
        "/private/var/folders",
        "/Library",
        "/Applications",
        "/Volumes",
        "/Volumes/Macintosh HD",
        "/mnt",
        "C:\\Windows",
        "C:\\Windows\\System32",
        "C:\\Program Files",
        "C:\\Program Files (x86)",
        "C:\\ProgramData",
        "/mnt/c/Windows",
        "/mnt/c/Windows/System32",
        "/mnt/c/Program Files",
        "/mnt/c/Program Files (x86)",
        "/mnt/c/ProgramData",
        "\\\\.\\C:\\Windows\\System32",
        "\\\\.\\GLOBALROOT\\Device\\HarddiskVolume1",
        "/system",
        "/library",
        "/applications",
        "/volumes/Macintosh HD",
    ] {
        assert_eq!(
            validate_safe_delete_path_with_home(Path::new(sys), Some(home)).unwrap_err(),
            SafeDeleteError::SystemRoot,
            "expected SystemRoot for {sys}"
        );
    }

    // Relative, empty, control char, and parent-traversal paths.
    assert_eq!(
        validate_safe_delete_path_with_home(Path::new(""), Some(home)).unwrap_err(),
        SafeDeleteError::EmptyPath
    );
    assert_eq!(
        validate_safe_delete_path_with_home(Path::new("relative/worktree"), Some(home))
            .unwrap_err(),
        SafeDeleteError::RelativePath
    );
    assert_eq!(
        validate_safe_delete_path_with_home(Path::new("/tmp/a/../b"), Some(home)).unwrap_err(),
        SafeDeleteError::ParentTraversalComponent
    );
    assert_eq!(
        validate_safe_delete_path_with_home(Path::new("/tmp/bad\nname"), Some(home)).unwrap_err(),
        SafeDeleteError::ControlOrNulChar
    );

    // Legitimate nested workspace / temp / volume targets are permitted.
    for ok in [
        "/tmp/goat-worktree-1",
        "/private/tmp/goat-worktree-1",
        "/private/var/folders/aa/bb/T/wt-1",
        "/home/alice/worktrees/wt-1",
        "/Users/alice/worktrees/wt-1",
        "/root/scratch/wt-1",
        "/Volumes/Data/worktrees/wt-1",
        "/mnt/c/Users/alice/worktrees/wt-1",
        "C:\\Users\\alice\\worktrees\\wt-1",
    ] {
        assert!(
            validate_safe_delete_path_with_home(Path::new(ok), Some(home)).is_ok(),
            "expected safe nested path {ok} to be allowed"
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlink_escapes_outside_allowed_root_and_deletes_readonly_and_internal_links_safely() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = tempfile::tempdir().unwrap();
    let allowed_root = tmp.path().join("trash");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&allowed_root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let sentinel = outside.join("keep.txt");
    fs::write(&sentinel, b"do not delete").unwrap();

    // Deleting allowed_root itself is forbidden.
    assert_eq!(
        validate_safe_delete_target(&allowed_root, Some(&allowed_root)).unwrap_err(),
        SafeDeleteError::OutsideAllowedRoot
    );

    // Top-level symlink pointing outside is rejected.
    let top_link = allowed_root.join("escape-link");
    symlink(&outside, &top_link).unwrap();
    assert_eq!(
        validate_safe_delete_target(&top_link, Some(&allowed_root)).unwrap_err(),
        SafeDeleteError::SymlinkEscape
    );

    // Intermediate symlink inside allowed_root escaping to outside is rejected.
    let mid_link = allowed_root.join("mid");
    symlink(&outside, &mid_link).unwrap();
    let nested_outside = outside.join("child");
    fs::create_dir_all(&nested_outside).unwrap();
    let via_mid = mid_link.join("child");
    assert_eq!(
        validate_safe_delete_target(&via_mid, Some(&allowed_root)).unwrap_err(),
        SafeDeleteError::OutsideAllowedRoot
    );

    // Internal intermediate symlink under allowed_root pointing to another subdir INSIDE
    // allowed_root must also be rejected (no deletion through intermediate symlinks).
    let real_inside = allowed_root.join("real-inside");
    let nested_inside = real_inside.join("sub");
    fs::create_dir_all(&nested_inside).unwrap();
    let internal_mid = allowed_root.join("internal-link");
    symlink(&real_inside, &internal_mid).unwrap();
    assert_eq!(
        validate_safe_delete_target(&internal_mid.join("sub"), Some(&allowed_root)).unwrap_err(),
        SafeDeleteError::SymlinkEscape
    );

    // External symlink outside allowed_root pointing INTO allowed_root must be rejected fail-closed.
    let ext_link = tmp.path().join("ext-link-into-trash");
    symlink(&real_inside, &ext_link).unwrap();
    assert_eq!(
        validate_safe_delete_target(&ext_link.join("sub"), Some(&allowed_root)).unwrap_err(),
        SafeDeleteError::SymlinkEscape
    );
    assert!(
        nested_inside.exists(),
        "target inside allowed_root untouched"
    );

    // Legitimate folder containing a read-only file, read-only subdir, and an internal symlink
    // pointing to `outside` deletes cleanly WITHOUT touching `outside/keep.txt`.
    let victim = allowed_root.join("wt-clean");
    let ro_dir = victim.join("pack");
    fs::create_dir_all(&ro_dir).unwrap();
    let ro_file = ro_dir.join("data.pack");
    fs::write(&ro_file, b"pack").unwrap();
    symlink(&outside, victim.join("link-out")).unwrap();
    fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

    safe_remove_dir_all(&victim, Some(&allowed_root)).expect("safe delete succeeds");
    assert!(!victim.exists());
    assert!(
        sentinel.exists(),
        "symlink target outside must not be touched"
    );
}

#[test]
fn rejects_directory_depth_over_200_levels_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let allowed = tmp.path().join("trash");
    let deep = allowed.join("deep-tree");
    fs::create_dir_all(&deep).unwrap();

    // Build 201 nested directories below `deep` (depth 201 > MAX_DELETE_TRAVERSAL_DEPTH = 200).
    let mut cur = deep.clone();
    for _ in 0..=MAX_DELETE_TRAVERSAL_DEPTH {
        cur.push("d");
        fs::create_dir(&cur).unwrap();
    }

    assert_eq!(
        validate_safe_delete_target(&deep, Some(&allowed)).unwrap_err(),
        SafeDeleteError::DepthLimitExceeded {
            max_depth: MAX_DELETE_TRAVERSAL_DEPTH
        }
    );
    assert_eq!(
        safe_remove_dir_all(&deep, Some(&allowed)).unwrap_err(),
        SafeDeleteError::DepthLimitExceeded {
            max_depth: MAX_DELETE_TRAVERSAL_DEPTH
        }
    );
    assert!(deep.exists(), "rejected deep tree must remain untouched");
}
