use std::ffi::OsStr;
use std::path::Path;

use super::*;

fn has_os_window(args: &[OsString], expected: &[&str]) -> bool {
    args.windows(expected.len()).any(|w| {
        w.iter()
            .zip(expected.iter())
            .all(|(a, b)| a == OsStr::new(b))
    })
}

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
        encode_bwrap_args_fd::<OsString>(&[]),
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
    assert!(!has_os_window(&plan.args, &["--ro-bind", "/", "/"]));
    assert!(
        plan.masked_dirs
            .contains(&PathBuf::from("/home/alice/.ssh"))
    );
    assert!(
        plan.masked_dirs
            .contains(&PathBuf::from("/home/alice/.goat2/secrets"))
    );
    assert!(
        plan.masked_dirs
            .contains(&PathBuf::from("/home/alice/.goat2/secret-files"))
    );
    assert!(has_os_window(&plan.args, &["--tmpfs", "/home/alice/.ssh"]));
    assert!(
        plan.masked_files
            .contains(&PathBuf::from("/home/alice/.netrc"))
    );
    assert!(!has_os_window(
        &plan.args,
        &["--tmpfs", "/home/alice/.netrc"]
    ));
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
    assert!(has_os_window(&plan.args, &["--seccomp", "5"]));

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
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes(&uds, SeccompArch::X86_64, &[], false).unwrap();
    assert!(plan.unshare_net);
    assert_eq!(
        plan.proxy_socket_bind,
        Some(PathBuf::from("/run/goat2/egress.sock"))
    );
    assert!(has_os_window(
        &plan.args,
        &["--bind", "/run/goat2/egress.sock", "/run/goat2/egress.sock"]
    ));

    let tcp = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: Some(8080),
            proxy_socket: None,
            allow_local_ports: Vec::new(),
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
    // A mask is recorded at the real path, and the temporary folder of macOS lies behind a link.
    let home = std::fs::canonicalize(tmp.path()).unwrap().join("home_user");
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

#[test]
fn bwrap_fd_pinned_mode_emits_bind_fd_and_ro_bind_fd_with_fallback() {
    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(PathBuf::from("/usr/bin"));
    policy.write_paths.push(PathBuf::from("/tmp/work-fd-test"));
    policy.working_dir = Some(PathBuf::from("/tmp/work-fd-test"));

    let pinned = build_bwrap_plan_for_homes_with_options(
        &policy,
        SeccompArch::X86_64,
        &[],
        false,
        Some(4),
        BwrapBindMode::FdPinned,
    )
    .unwrap();
    assert_eq!(pinned.bind_mode, BwrapBindMode::FdPinned);
    assert!(pinned.fd_bindings.iter().all(|b| b.fd != 4));
    assert!(!has_os_window(
        &pinned.args,
        &["--ro-bind", "/usr/bin", "/usr/bin"]
    ));
    assert!(!has_os_window(
        &pinned.args,
        &["--bind", "/tmp/work-fd-test", "/tmp/work-fd-test"]
    ));

    let ro_binding = pinned
        .fd_bindings
        .iter()
        .find(|b| matches!(&b.kind, BwrapFdKind::BindMount { dest, read_only: true, .. } if dest == Path::new("/usr/bin")))
        .expect("read path must emit ro BindMount fd binding");
    let rw_binding = pinned
        .fd_bindings
        .iter()
        .find(|b| matches!(&b.kind, BwrapFdKind::BindMount { dest, read_only: false, .. } if dest == Path::new("/tmp/work-fd-test")))
        .expect("write path must emit rw BindMount fd binding");
    assert!(has_os_window(
        &pinned.args,
        &["--ro-bind-fd", &ro_binding.fd.to_string(), "/usr/bin"]
    ));
    assert!(has_os_window(
        &pinned.args,
        &["--bind-fd", &rw_binding.fd.to_string(), "/tmp/work-fd-test"]
    ));

    // Safe fallback when bwrap lacks --bind-fd emits path-based --ro-bind / --bind.
    let fallback = build_bwrap_plan_for_homes_with_options(
        &policy,
        SeccompArch::X86_64,
        &[],
        false,
        None,
        BwrapBindMode::PathFallback,
    )
    .unwrap();
    assert_eq!(fallback.bind_mode, BwrapBindMode::PathFallback);
    assert!(has_os_window(
        &fallback.args,
        &["--ro-bind", "/usr/bin", "/usr/bin"]
    ));
    assert!(has_os_window(
        &fallback.args,
        &["--bind", "/tmp/work-fd-test", "/tmp/work-fd-test"]
    ));
    assert!(
        fallback
            .fd_bindings
            .iter()
            .all(|b| !matches!(b.kind, BwrapFdKind::BindMount { .. }))
    );
}

#[test]
fn bwrap_enforces_immutable_safety_gate_directly() {
    let policy = SandboxPolicy {
        mask_credentials: false,
        ..Default::default()
    };
    let err = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &[], false)
        .expect_err("bwrap plan must enforce ImmutableSafetyGate when mask_credentials=false");
    assert!(matches!(err, SandboxError::SafetyGateDenied { .. }));
}

#[test]
fn bwrap_bind_fd_probe_detects_tokens_across_chunks_and_degrades_on_missing_or_unreadable() {
    assert!(bwrap_help_supports_bind_fd(
        "  --bind-fd FD DEST\n  --ro-bind-fd FD DEST\n"
    ));
    assert!(!bwrap_help_supports_bind_fd(
        "  --bind SRC DEST\n  --ro-bind SRC DEST\n"
    ));
    assert!(!bwrap_binary_supports_bind_fd(b"\0--bind-fd\0only-one\0"));
    assert!(bwrap_binary_supports_bind_fd(
        b"ELF\0--bind-fd\0padding\0--ro-bind-fd\0tail"
    ));

    let tmp = tempfile::tempdir().unwrap();
    // Place `--bind-fd` right across the 64 KiB chunk boundary to verify overlap scanning.
    let fake_supported = tmp.path().join("bwrap-new");
    let mut payload = vec![b'A'; 65_532];
    payload.extend_from_slice(b"\0--bind-fd\0");
    payload.extend_from_slice(&vec![b'B'; 4096]);
    payload.extend_from_slice(b"\0--ro-bind-fd\0");
    std::fs::write(&fake_supported, payload).unwrap();
    assert!(probe_bwrap_bind_fd_support(&fake_supported));

    let fake_old = tmp.path().join("bwrap-old");
    std::fs::write(&fake_old, b"ELF\0--bind\0--ro-bind\0--seccomp\0").unwrap();
    assert!(!probe_bwrap_bind_fd_support(&fake_old));
    assert!(!probe_bwrap_bind_fd_support(&tmp.path().join("missing")));
}

#[cfg(unix)]
#[test]
fn bwrap_plan_in_memory_preserves_raw_non_utf8_osstring_paths_and_blocks_ssh_escape() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let read_bytes = b"/tmp/bwrap-mem-read-\xff-dir".to_vec();
    let write_bytes = b"/tmp/bwrap-mem-write-\xfe-dir".to_vec();
    let mask_bytes = b"/tmp/bwrap-mem-write-\xfe-dir/secret-\xfd.env".to_vec();

    let mut policy = SandboxPolicy::default();
    policy
        .read_paths
        .push(PathBuf::from(OsString::from_vec(read_bytes.clone())));
    policy
        .write_paths
        .push(PathBuf::from(OsString::from_vec(write_bytes.clone())));
    policy
        .masked_paths
        .push(PathBuf::from(OsString::from_vec(mask_bytes.clone())));
    policy.working_dir = Some(PathBuf::from(OsString::from_vec(write_bytes.clone())));

    let plan = build_bwrap_plan_for_homes_with_options(
        &policy,
        SeccompArch::X86_64,
        &[],
        false,
        None,
        BwrapBindMode::FdPinned,
    )
    .unwrap();

    assert!(plan.args.iter().any(|a| a.as_bytes() == read_bytes));
    assert!(plan.args.iter().any(|a| a.as_bytes() == write_bytes));
    assert!(plan.args.iter().any(|a| a.as_bytes() == mask_bytes));
    let args_payload = &plan.fd_bindings[0].payload;
    assert!(
        args_payload
            .windows(read_bytes.len())
            .any(|w| w == read_bytes)
    );
    assert!(
        args_payload
            .windows(write_bytes.len())
            .any(|w| w == write_bytes)
    );
    assert!(
        args_payload
            .windows(mask_bytes.len())
            .any(|w| w == mask_bytes)
    );
    assert!(!args_payload.windows(3).any(|w| w == [0xef, 0xbf, 0xbd]));

    // Non-UTF-8 write_path inside `$HOME/.ssh` must fail closed without touching the filesystem.
    let mut bad_policy = SandboxPolicy::default();
    bad_policy
        .write_paths
        .push(PathBuf::from(OsString::from_vec(
            b"/home/alice/.ssh/sub-\xff".to_vec(),
        )));
    assert!(matches!(
        build_bwrap_plan_for_homes(
            &bad_policy,
            SeccompArch::X86_64,
            &["/home/alice".into()],
            false
        ),
        Err(SandboxError::InvalidPath {
            field: "write_paths",
            ..
        })
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn bwrap_preserves_raw_non_utf8_osstring_mount_paths_and_blocks_non_utf8_escapes() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().as_os_str().as_bytes();
    let mut read_bytes = base.to_vec();
    read_bytes.extend_from_slice(b"/read-\xff-dir");
    let mut write_bytes = base.to_vec();
    write_bytes.extend_from_slice(b"/write-\xfe-dir");
    let mut mask_bytes = write_bytes.clone();
    mask_bytes.extend_from_slice(b"/secret-\xfd.env");

    let read_path = PathBuf::from(OsString::from_vec(read_bytes.clone()));
    let write_path = PathBuf::from(OsString::from_vec(write_bytes.clone()));
    let mask_path = PathBuf::from(OsString::from_vec(mask_bytes.clone()));
    std::fs::create_dir(&read_path).unwrap();
    std::fs::create_dir(&write_path).unwrap();
    std::fs::write(&mask_path, b"SECRET").unwrap();

    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(read_path.clone());
    policy.write_paths.push(write_path.clone());
    policy.masked_paths.push(mask_path.clone());
    policy.working_dir = Some(write_path.clone());

    let plan = build_bwrap_plan_for_homes_with_options(
        &policy,
        SeccompArch::X86_64,
        &[],
        true,
        None,
        BwrapBindMode::FdPinned,
    )
    .unwrap();

    // Verify exact raw bytes appear in args and NUL-delimited --args payload without U+FFFD mangling.
    assert!(plan.args.iter().any(|a| a.as_bytes() == read_bytes));
    assert!(plan.args.iter().any(|a| a.as_bytes() == write_bytes));
    assert!(plan.args.iter().any(|a| a.as_bytes() == mask_bytes));
    assert!(plan.masked_files.contains(&mask_path));

    let args_payload = &plan.fd_bindings[0].payload;
    assert!(
        args_payload
            .windows(read_bytes.len())
            .any(|w| w == read_bytes)
    );
    assert!(
        args_payload
            .windows(write_bytes.len())
            .any(|w| w == write_bytes)
    );
    assert!(
        args_payload
            .windows(mask_bytes.len())
            .any(|w| w == mask_bytes)
    );
    // Must never contain UTF-8 replacement character U+FFFD (`\xef\xbf\xbd`).
    assert!(!args_payload.windows(3).any(|w| w == [0xef, 0xbf, 0xbd]));

    // Non-UTF-8 write_path inside `$HOME/.ssh` must fail closed.
    let mut ssh_escape = b"/home/alice/.ssh/sub-\xff".to_vec();
    let mut bad_policy = SandboxPolicy::default();
    bad_policy
        .write_paths
        .push(PathBuf::from(OsString::from_vec(ssh_escape.clone())));
    assert!(matches!(
        build_bwrap_plan_for_homes(
            &bad_policy,
            SeccompArch::X86_64,
            &["/home/alice".into()],
            false
        ),
        Err(SandboxError::InvalidPath {
            field: "write_paths",
            ..
        })
    ));

    // Non-UTF-8 symlink pointing to `/etc` in write_paths must also fail closed.
    ssh_escape.clear();
    let mut link_bytes = base.to_vec();
    link_bytes.extend_from_slice(b"/escape-\xff");
    let link_path = PathBuf::from(OsString::from_vec(link_bytes));
    std::os::unix::fs::symlink("/etc", &link_path).unwrap();
    let mut sym_policy = SandboxPolicy::default();
    sym_policy.write_paths.push(link_path);
    assert!(matches!(
        build_bwrap_plan_for_homes(&sym_policy, SeccompArch::X86_64, &[], false),
        Err(SandboxError::InvalidPath {
            field: "write_paths",
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn bwrap_open_pinned_mount_fd_verifies_ancestors_and_rejects_swap_or_symlink() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let canon_root = std::fs::canonicalize(tmp.path()).unwrap();
    let parent_a = canon_root.join("parent_a");
    let parent_b = canon_root.join("parent_b");
    std::fs::create_dir(&parent_a).unwrap();
    std::fs::create_dir(&parent_b).unwrap();
    let leaf = parent_a.join("workspace");
    std::fs::create_dir(&leaf).unwrap();

    // Clean canonical directory opens and verifies its ancestor chain.
    let (fd, chain) = open_pinned_mount_fd(&leaf).unwrap();
    assert!(fd >= 3);
    assert!(verify_ancestor_chain(&chain).is_ok());
    unsafe { libc::close(fd) };

    // Swap `parent_a` with `parent_b` (different inode at same path) -> verify_ancestor_chain fails closed.
    let moved_a = canon_root.join("parent_a_moved");
    std::fs::rename(&parent_a, &moved_a).unwrap();
    std::fs::rename(&parent_b, &parent_a).unwrap();
    std::fs::create_dir(parent_a.join("workspace")).unwrap();
    assert!(matches!(
        verify_ancestor_chain(&chain),
        Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_fd_bind",
            ..
        })
    ));

    // Symlink in intermediate ancestor fails closed before/during open_pinned_mount_fd.
    let link_parent = canon_root.join("link_parent");
    symlink(&moved_a, &link_parent).unwrap();
    assert!(matches!(
        open_pinned_mount_fd(&link_parent.join("workspace")),
        Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_fd_bind",
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn bwrap_plan_covers_control_files_after_the_write_binds_and_before_explicit_masks() {
    let dir = tempfile::tempdir().unwrap();
    let ws = std::fs::canonicalize(dir.path()).unwrap();
    let git = ws.join(".git");
    for name in ["objects", "refs", "hooks"] {
        std::fs::create_dir_all(git.join(name)).unwrap();
    }
    std::fs::write(git.join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
    std::fs::write(git.join("config"), "").unwrap();
    std::fs::write(ws.join(".env"), "x").unwrap();
    let mut policy = SandboxPolicy {
        write_paths: vec![ws.clone()],
        masked_paths: vec![ws.join(".env")],
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &[], false).unwrap();
    let at = |flag: &str, path: &Path| {
        plan.args
            .windows(3)
            .position(|w| w[0] == flag && (w[1] == path || w[2] == path))
            .unwrap_or_else(|| panic!("no {flag} for {path:?}"))
    };
    let root = at("--bind", &ws);
    let pin = at("--bind", &git);
    let hooks = at("--ro-bind", &git.join("hooks"));
    let config = at("--ro-bind", &git.join("config"));
    let mask = at("--ro-bind-data", &ws.join(".env"));
    assert!(root < pin && pin < hooks && pin < config && hooks < mask && config < mask);
    for name in ["objects", "refs"] {
        assert!(at("--bind", &git.join(name)) > pin);
    }
    // Missing paths, only in a plan made without the launcher.
    let common = at("--ro-bind-data", &git.join("commondir"));
    let fd: i32 = plan.args[common + 1].to_str().unwrap().parse().unwrap();
    let payload = &plan
        .fd_bindings
        .iter()
        .find(|b| b.fd == fd)
        .unwrap()
        .payload;
    assert_eq!(payload, b".\n", "an empty commondir breaks git");
    let claude = ws.join(".claude");
    assert!(at("--tmpfs", &claude) < at("--remount-ro", &claude));

    let pinned = build_bwrap_plan_for_homes_with_options(
        &policy,
        SeccompArch::X86_64,
        &[],
        false,
        None,
        BwrapBindMode::FdPinned,
    )
    .unwrap();
    assert!(pinned.fd_bindings.iter().any(|binding| matches!(
        &binding.kind,
        BwrapFdKind::BindMount { dest, read_only: true, .. } if *dest == git.join("hooks")
    )));

    std::os::unix::fs::symlink("elsewhere", ws.join(".cursor")).unwrap();
    policy.masked_paths.clear();
    assert!(matches!(
        build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &[], false),
        Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_workspace_protect",
            ..
        })
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn bwrap_masks_credentials_of_a_home_that_links_to_a_non_utf8_folder() {
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let real = base.join(OsStr::from_bytes(b"h\xffme"));
    std::fs::create_dir_all(real.join(".ssh")).unwrap();
    let home = base.join("home");
    std::os::unix::fs::symlink(&real, &home).unwrap();
    let policy = SandboxPolicy {
        read_paths: vec![home.clone(), real.clone()],
        ..Default::default()
    };
    let homes = [home.to_str().unwrap().to_owned()];
    let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &homes, false).unwrap();
    for masked in [home.join(".ssh"), real.join(".ssh")] {
        assert!(plan.masked_dirs.contains(&masked), "{masked:?}");
    }
}

#[test]
fn named_ports_and_host_lists_keep_the_private_network_and_wait_for_the_helper() {
    let named = vec![3000, 5173];
    for (network, native) in [
        (
            NetworkPolicy::LoopbackOnly {
                allow_local_ports: named.clone(),
            },
            Some(named.clone()),
        ),
        (
            NetworkPolicy::Allowlist {
                hosts: vec!["api.example.com".into()],
                ports: vec![443],
            },
            Some(vec![crate::linux::EGRESS_PROXY_PORT]),
        ),
        // Without Bubblewrap this one could reach every Unix socket of the user.
        (
            NetworkPolicy::ProxyOnly {
                proxy_port: None,
                proxy_socket: Some(PathBuf::from("/run/goat2/proxy.sock")),
                allow_local_ports: named,
            },
            None,
        ),
    ] {
        let policy = SandboxPolicy {
            network,
            ..Default::default()
        };
        // The launcher's status descriptor is 5 and must not be handed to anything.
        let plan = build_bwrap_plan_for_homes_with_avoid(
            &policy,
            SeccompArch::X86_64,
            &[],
            false,
            Some(5),
        )
        .unwrap();
        assert!(plan.unshare_net && plan.args.iter().any(|arg| arg == "--unshare-net"));
        for (flag, kind) in [
            ("--info-fd", BwrapFdKind::ContainerInfo),
            ("--block-fd", BwrapFdKind::ContainerGate),
        ] {
            let binding = plan.fd_bindings.iter().find(|b| b.kind == kind).unwrap();
            assert_ne!(binding.fd, 5);
            assert!(has_os_window(&plan.args, &[flag, &binding.fd.to_string()]));
        }
        let plan = crate::linux::build_linux_plan(&policy, SeccompArch::X86_64);
        let Some(ports) = native else {
            assert!(plan.is_err());
            continue;
        };
        let plan = plan.unwrap();
        assert!(plan.private_network);
        let opened: Vec<u16> = plan
            .landlock
            .net_port_rules
            .iter()
            .map(|r| r.port)
            .collect();
        assert_eq!(opened, ports);
        assert!(
            plan.landlock
                .net_port_rules
                .iter()
                .all(|r| { r.allowed_access == crate::linux::LANDLOCK_ACCESS_NET_CONNECT_TCP })
        );
    }
}

#[test]
fn every_other_loopback_mode_stays_refused_and_nothing_else_waits() {
    let every_port = SandboxPolicy {
        network: NetworkPolicy::LoopbackOnly {
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    assert!(build_bwrap_plan_for_homes(&every_port, SeccompArch::X86_64, &[], false).is_err());
    assert!(crate::linux::build_linux_plan(&every_port, SeccompArch::X86_64).is_err());
    let plan =
        build_bwrap_plan_for_homes(&SandboxPolicy::default(), SeccompArch::X86_64, &[], false)
            .unwrap();
    assert!(
        !plan
            .args
            .iter()
            .any(|arg| arg == "--info-fd" || arg == "--block-fd")
    );
    let plan =
        crate::linux::build_linux_plan(&SandboxPolicy::default(), SeccompArch::X86_64).unwrap();
    assert!(!plan.private_network);
}

#[test]
fn the_containers_own_devices_and_processes_are_not_covered_by_this_machines() {
    let policy = SandboxPolicy {
        read_paths: [
            "/dev",
            "/dev/null",
            "/dev/urandom",
            "/proc/self",
            "/dev/dri",
        ]
        .map(PathBuf::from)
        .to_vec(),
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &[], false).unwrap();
    let binds = plan.args.iter().filter(|arg| *arg == "--ro-bind").count();
    assert_eq!(binds, 1, "{:?}", plan.args);
    assert!(has_os_window(
        &plan.args,
        &["--ro-bind", "/dev/dri", "/dev/dri"]
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn mask_projects_aliases_and_omits_absent_read_only_children() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let real = root.join("real");
    std::fs::create_dir(&real).unwrap();
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    std::fs::write(real.join("hidden"), "").unwrap();
    let policy = SandboxPolicy {
        read_paths: vec![real.clone(), alias.clone()],
        masked_paths: vec![alias.join("hidden"), alias.join("absent")],
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &[], false).unwrap();
    for path in [alias, real] {
        assert!(plan.masked_files.contains(&path.join("hidden")));
        assert!(!plan.masked_files.contains(&path.join("absent")));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn live_masks_check_the_backing_parent_of_each_alias() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    let alias = dir.path().join("alias");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    std::fs::write(real.join("file"), "").unwrap();
    let policy = SandboxPolicy {
        read_paths: vec![alias.clone(), real.clone()],
        masked_paths: vec![real.join("file")],
        ..Default::default()
    };
    let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &[], true).unwrap();
    assert!(plan.masked_files.contains(&alias.join("file")));
    assert!(
        plan.file_mask_entries
            .iter()
            .any(|e| e.target == real.join("file"))
    );
}
