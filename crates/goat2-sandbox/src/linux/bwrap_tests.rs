use std::path::Path;

use super::*;

#[test]
fn proc_self_fd_path_rejects_stdio_and_negative_fds() {
    for bad in [-1, 0, 1, 2] {
        assert!(matches!(
            proc_self_fd_path(bad),
            Err(SandboxError::InvalidPolicyFd(actual)) if actual == bad
        ));
    }
    assert_eq!(proc_self_fd_path(3).unwrap(), "/proc/self/fd/3");
    assert_eq!(proc_self_fd_path(17).unwrap(), "/proc/self/fd/17");
}

#[test]
fn encode_bwrap_args_fd_uses_nul_delimiters_and_rejects_interior_nul() {
    let encoded =
        encode_bwrap_args_fd(&["--clearenv".to_string(), "--unshare-net".to_string()]).unwrap();
    assert_eq!(encoded, b"--clearenv\0--unshare-net\0");

    assert!(matches!(
        encode_bwrap_args_fd(&["--bind".to_string(), "/a\0--evil".to_string()]),
        Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_args",
            ..
        })
    ));
    assert!(matches!(
        encode_bwrap_args_fd(&[]),
        Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_args",
            ..
        })
    ));
}

#[test]
fn bwrap_plan_masks_dirs_with_tmpfs_files_with_ro_bind_data_and_preserves_worktree() {
    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(PathBuf::from("/usr/bin"));
    policy.read_paths.push(PathBuf::from("/home/alice"));
    policy
        .write_paths
        .push(PathBuf::from("/home/alice/.goat2/worktrees/proj/lane-1"));
    policy.working_dir = Some(PathBuf::from("/home/alice/.goat2/worktrees/proj/lane-1"));

    let homes = vec!["/home/alice".to_string()];
    let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &homes, false).unwrap();

    assert!(plan.unshare_net);
    assert!(!plan.args.windows(3).any(|w| w == ["--ro-bind", "/", "/"]));
    assert!(
        plan.masked_dirs
            .contains(&PathBuf::from("/home/alice/.ssh"))
    );
    assert!(
        plan.masked_dirs
            .contains(&PathBuf::from("/home/alice/.goat2/secrets"))
    );
    assert!(
        plan.args
            .windows(2)
            .any(|w| w == ["--tmpfs", "/home/alice/.ssh"])
    );
    assert!(
        plan.masked_files
            .contains(&PathBuf::from("/home/alice/.netrc"))
    );
    assert!(
        !plan
            .args
            .windows(2)
            .any(|w| w == ["--tmpfs", "/home/alice/.netrc"])
    );
    assert!(plan.fd_bindings.iter().any(|b| {
        b.fd >= 5
            && b.proc_fd_path == format!("/proc/self/fd/{}", b.fd)
            && matches!(&b.kind, BwrapFdKind::MaskedFileData { target } if target == Path::new("/home/alice/.netrc"))
    }));
    assert_eq!(plan.fd_bindings[0].fd, 3);
    assert_eq!(plan.fd_bindings[0].proc_fd_path, "/proc/self/fd/3");
    assert_eq!(plan.fd_bindings[1].fd, 4);
    assert_eq!(plan.fd_bindings[1].proc_fd_path, "/proc/self/fd/4");
    assert!(!plan.fd_bindings[1].payload.is_empty());

    let mask_pos = plan
        .args
        .iter()
        .position(|a| a == "/home/alice/.goat2/secrets")
        .unwrap();
    let wt_pos = plan
        .args
        .iter()
        .position(|a| a == "/home/alice/.goat2/worktrees/proj/lane-1")
        .unwrap();
    assert!(
        wt_pos > mask_pos,
        "worktree bind must follow credential masks"
    );
    assert!(!plan.masked_files.contains(&PathBuf::from(
        "/home/alice/.goat2/secrets/mcp-oauth.sealed"
    )));
}

#[test]
fn bwrap_plan_skips_status_fd_and_emits_explicit_masked_paths_after_worktree_bind() {
    let policy = SandboxPolicy {
        read_paths: vec![PathBuf::from("/home/alice")],
        write_paths: vec![PathBuf::from("/home/alice/.goat2/worktrees/proj/lane-1")],
        masked_paths: vec![PathBuf::from(
            "/home/alice/.goat2/worktrees/proj/lane-1/.env",
        )],
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes_with_avoid(
        &policy,
        SeccompArch::X86_64,
        &["/home/alice".to_string()],
        false,
        Some(4),
    )
    .unwrap();

    assert!(plan.fd_bindings.iter().all(|b| b.fd != 4));
    assert_eq!(plan.fd_bindings[0].fd, 3);
    assert_eq!(plan.fd_bindings[1].fd, 5);
    assert!(plan.args.windows(2).any(|w| w == ["--seccomp", "5"]));

    let wt_pos = plan
        .args
        .iter()
        .position(|a| a == "/home/alice/.goat2/worktrees/proj/lane-1")
        .unwrap();
    let explicit_pos = plan
        .args
        .iter()
        .position(|a| a == "/home/alice/.goat2/worktrees/proj/lane-1/.env")
        .unwrap();
    assert!(
        explicit_pos > wt_pos,
        "explicit masked_paths inside worktree must appear after worktree --bind"
    );
}

#[test]
fn bwrap_plan_supports_proxy_only_uds_and_fails_closed_on_tcp_port() {
    let uds = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: Some(PathBuf::from("/run/goat2/egress.sock")),
        },
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes(&uds, SeccompArch::X86_64, &[], false).unwrap();
    assert!(plan.unshare_net);
    assert_eq!(
        plan.proxy_socket_bind,
        Some(PathBuf::from("/run/goat2/egress.sock"))
    );
    assert!(
        plan.args
            .windows(3)
            .any(|w| w == ["--bind", "/run/goat2/egress.sock", "/run/goat2/egress.sock"])
    );

    let tcp = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: Some(8080),
            proxy_socket: None,
        },
        ..Default::default()
    };
    assert!(matches!(
        build_bwrap_plan_for_homes(&tcp, SeccompArch::X86_64, &[], false),
        Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_network",
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn bwrap_file_mask_cache_verifies_parent_dev_ino_and_evicts_on_parent_swap_or_symlink() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let parent_a = tmp.path().join("dir_a");
    let parent_b = tmp.path().join("dir_b");
    std::fs::create_dir(&parent_a).unwrap();
    std::fs::create_dir(&parent_b).unwrap();

    let masked_file = parent_a.join(".env");
    std::fs::write(&masked_file, "SECRET=1").unwrap();

    let mut cache = BwrapFileMaskCache::new();
    let inserted = cache.insert_or_verify(masked_file.clone()).unwrap();
    assert_eq!(cache.len(), 1);
    assert_eq!(inserted.parent, parent_a);
    assert!(cache.get_verified(&masked_file).unwrap().is_some());
    assert!(cache.verify_all().is_ok());

    // Swap `dir_a` out and replace it with a different directory (different inode at same path).
    let moved_a = tmp.path().join("dir_a_moved");
    std::fs::rename(&parent_a, &moved_a).unwrap();
    std::fs::rename(&parent_b, &parent_a).unwrap();
    std::fs::write(&masked_file, "SWAPPED=1").unwrap();

    let err = cache
        .get_verified(&masked_file)
        .expect_err("parent directory inode swap must fail closed");
    assert!(matches!(
        err,
        SandboxError::EnforcementFailed {
            stage: "linux_bwrap_file_mask",
            ..
        }
    ));
    assert!(
        cache.is_empty(),
        "mismatched file_mask entry must be evicted from cache"
    );

    // Symlinked parent directory must also be refused fail-closed on insert.
    let link_parent = tmp.path().join("link_parent");
    symlink(&moved_a, &link_parent).unwrap();
    let through_symlink = link_parent.join(".env");
    let sym_err = cache
        .insert_or_verify(through_symlink)
        .expect_err("symlinked parent directory must fail closed");
    assert!(matches!(
        sym_err,
        SandboxError::EnforcementFailed {
            stage: "linux_bwrap_file_mask",
            ..
        }
    ));

    // Re-inserting an already-cached target after its parent is replaced by a symlink must evict
    // the stale entry and fail closed.
    let dir_c = tmp.path().join("dir_c");
    std::fs::create_dir(&dir_c).unwrap();
    let file_c = dir_c.join(".env");
    std::fs::write(&file_c, "C=1").unwrap();
    cache.insert_or_verify(file_c.clone()).unwrap();
    assert_eq!(cache.len(), 1);
    std::fs::remove_dir_all(&dir_c).unwrap();
    symlink(&moved_a, &dir_c).unwrap();
    assert!(cache.insert_or_verify(file_c).is_err());
    assert!(
        cache.is_empty(),
        "stale cached entry must be evicted when parent becomes a symlink"
    );
}

#[cfg(unix)]
#[test]
fn bwrap_plan_existing_only_records_and_verifies_parent_dev_ino_for_file_masks() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home_user");
    std::fs::create_dir(&home).unwrap();
    let netrc = home.join(".netrc");
    std::fs::write(&netrc, "machine example.com login a password b").unwrap();

    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(home.clone());

    let plan = build_bwrap_plan_for_homes(
        &policy,
        SeccompArch::X86_64,
        &[home.to_string_lossy().into_owned()],
        true,
    )
    .unwrap();

    assert!(plan.masked_files.contains(&netrc));
    let entry = plan
        .file_mask_entries
        .iter()
        .find(|e| e.target == netrc)
        .expect("existing_only bwrap plan must record parent (dev, ino) for masked file");
    assert!(verify_file_mask_parent_identity(&entry.target, entry.parent_identity).is_ok());
}
