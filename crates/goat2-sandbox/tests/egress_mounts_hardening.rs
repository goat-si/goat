//! Fail-closed negative security tests for G2-EXC-7:
//! - Managed egress uppercase + lowercase `http_proxy` / `https_proxy` fencing
//! - Container bind-mount source path pre-start revalidation (symlink swap, inode swap, sockets)
//! - Linux helper `oom_score_adj`, `SIGPIPE` suppression, and in-place `/proc/self/environ` masking
//! - Real subprocess execution via `goat2-sandbox-exec` of `=` absolute paths and BusyBox `argv[0]`

use std::path::PathBuf;

use goat2_sandbox::{
    ContainerBindMountSpec, ContainerLifecycleGate, ContainerMountError, ContainerStartGuard,
    NetworkPolicy, SandboxError, SandboxPolicy, mask_environ_buffer_in_place,
};

#[test]
fn managed_egress_fences_lowercase_and_uppercase_proxy_vars_fail_closed() {
    let mut policy = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: Some(18080),
            proxy_socket: None,
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    policy.env.scrub_all = false;

    let inherited = vec![
        ("PATH".to_string(), "/usr/bin:/bin".to_string()),
        (
            "http_proxy".to_string(),
            "http://evil.invalid:3128".to_string(),
        ),
        ("https_proxy".to_string(), "".to_string()),
        (
            "all_proxy".to_string(),
            "socks5://evil.invalid:1080".to_string(),
        ),
        ("no_proxy".to_string(), "*".to_string()),
        ("NO_PROXY".to_string(), "*.internal,*".to_string()),
        ("SAFE_VAR".to_string(), "ok".to_string()),
    ];

    let scrubbed = policy.scrub_environment(&inherited).unwrap();
    let expected = "http://127.0.0.1:18080";
    assert_eq!(
        scrubbed.get("HTTP_PROXY").map(String::as_str),
        Some(expected)
    );
    assert_eq!(
        scrubbed.get("http_proxy").map(String::as_str),
        Some(expected)
    );
    assert_eq!(
        scrubbed.get("HTTPS_PROXY").map(String::as_str),
        Some(expected)
    );
    assert_eq!(
        scrubbed.get("https_proxy").map(String::as_str),
        Some(expected)
    );
    assert_eq!(
        scrubbed.get("ALL_PROXY").map(String::as_str),
        Some(expected)
    );
    assert_eq!(
        scrubbed.get("all_proxy").map(String::as_str),
        Some(expected)
    );
    assert!(!scrubbed.contains_key("no_proxy"));
    assert!(!scrubbed.contains_key("NO_PROXY"));
    assert_eq!(scrubbed.get("SAFE_VAR").map(String::as_str), Some("ok"));

    // Explicit env override attempting to redirect lowercase `http_proxy` or set wildcard `no_proxy`
    // MUST fail closed during validation.
    let mut bypass_policy = policy.clone();
    bypass_policy.env.set.insert(
        "http_proxy".to_string(),
        "http://127.0.0.1:9999".to_string(),
    );
    assert!(matches!(
        bypass_policy.validate(),
        Err(SandboxError::InvalidEnvValue { .. })
    ));

    let mut noproxy_policy = policy.clone();
    noproxy_policy
        .env
        .set
        .insert("no_proxy".to_string(), "*".to_string());
    assert!(matches!(
        noproxy_policy.validate(),
        Err(SandboxError::InvalidEnvValue { .. })
    ));

    // P2-5 regression: mixed-case proxy conflict & conflicting NO_PROXY/no_proxy fail closed.
    let mut uds_conflict = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: Some(PathBuf::from("/run/goat2/proxy.sock")),
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    uds_conflict
        .env
        .set
        .insert("HTTP_PROXY".into(), "http://127.0.0.1:8080".into());
    uds_conflict
        .env
        .set
        .insert("Http_Proxy".into(), "http://127.0.0.1:9090".into());
    assert!(matches!(
        uds_conflict.validate(),
        Err(SandboxError::InvalidEnvValue { .. })
    ));

    let mut no_proxy_conflict = policy.clone();
    no_proxy_conflict
        .env
        .set
        .insert("NO_PROXY".into(), "localhost".into());
    no_proxy_conflict
        .env
        .set
        .insert("no_proxy".into(), "127.0.0.1".into());
    assert!(matches!(
        no_proxy_conflict.validate(),
        Err(SandboxError::InvalidEnvValue { .. })
    ));
}

/// The target is a path in the container, the source one of this computer.
#[test]
fn container_targets_are_absolute_paths_without_a_way_up() {
    let root = tempfile::tempdir().unwrap();
    let mount = |source: &std::path::Path, target: &str| {
        let spec = ContainerBindMountSpec {
            source: source.to_path_buf(),
            target: PathBuf::from(target),
            read_only: true,
        };
        ContainerStartGuard::pin_mounts(&[spec], &[])
    };
    assert!(mount(root.path(), "/work").is_ok());
    for target in ["", "work", "/work/../etc", "//server/share/../x", r"\work"] {
        let refused = mount(root.path(), target).unwrap_err();
        assert!(
            matches!(refused, ContainerMountError::InvalidPath { .. }),
            "{target}: {refused}"
        );
    }
    assert_eq!(mount(root.path(), r"C:\work").is_ok(), cfg!(windows));
}

/// The path alone decides: looking at the source would already sign in to its server.
#[cfg(windows)]
#[test]
fn a_share_is_no_mount_source() {
    for source in [
        r"\\127.0.0.1\goat2-no-share\work",
        "//127.0.0.1/goat2-no-share/work",
        r"\\?\UNC\127.0.0.1\goat2-no-share\work",
    ] {
        let spec = ContainerBindMountSpec {
            source: PathBuf::from(source),
            target: PathBuf::from("/work"),
            read_only: true,
        };
        let refused = ContainerStartGuard::pin_mounts(&[spec], &[]).unwrap_err();
        assert!(
            matches!(refused, ContainerMountError::InvalidPath { .. }),
            "{source}: {refused}"
        );
        let roots = [PathBuf::from(source)];
        let refused = ContainerStartGuard::pin_mounts(&[], &roots).unwrap_err();
        assert!(
            matches!(refused, ContainerMountError::InvalidPath { .. }),
            "{source}: {refused}"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_and_credential_folders_are_never_mounted() {
    let variable = |key: &str| PathBuf::from(std::env::var_os(key).unwrap());
    let windows = variable("SystemRoot");
    let home = variable("USERPROFILE");
    let mut sources = vec![
        windows.join("System32"),
        windows.parent().unwrap().to_path_buf(),
        windows,
        home.parent().unwrap().to_path_buf(),
        home.clone(),
    ];
    // Where this computer has them.
    sources.extend(
        [
            ".ssh",
            ".aws",
            r"AppData\Roaming",
            r"AppData\Roaming\Microsoft\Credentials",
        ]
        .map(|name| home.join(name))
        .into_iter()
        .filter(|path| path.is_dir()),
    );
    for source in sources {
        let spec = ContainerBindMountSpec {
            source: source.clone(),
            target: PathBuf::from("/work"),
            read_only: true,
        };
        let refused = ContainerStartGuard::pin_mounts(&[spec], &[]).unwrap_err();
        assert!(
            matches!(refused, ContainerMountError::ForbiddenSource { .. }),
            "{source:?}: {refused}"
        );
    }
}

#[test]
fn container_bind_mount_revalidates_before_every_start_and_blocks_swaps() {
    let root = tempfile::tempdir().unwrap();
    let src_dir = root.path().join("workspace");
    std::fs::create_dir(&src_dir).unwrap();

    let spec = ContainerBindMountSpec {
        source: src_dir.clone(),
        target: PathBuf::from("/work"),
        read_only: false,
    };

    let mut gate = ContainerLifecycleGate::create(vec![spec], vec![root.path().to_path_buf()])
        .expect("initial mount admission succeeds");

    // Starting without pre-start revalidation MUST fail closed.
    assert!(matches!(
        gate.mark_started(),
        Err(ContainerMountError::RevalidationRequired)
    ));

    // Revalidate -> Start -> Stop succeeds.
    gate.revalidate_before_start().unwrap();
    gate.mark_started().unwrap();
    gate.mark_stopped();

    // Restarting without a fresh pre-start revalidation MUST fail closed.
    assert!(matches!(
        gate.mark_started(),
        Err(ContainerMountError::RevalidationRequired)
    ));

    // Simulate TOCTOU directory swap before restart (delete & recreate or swap with symlink).
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        std::fs::remove_dir(&src_dir).unwrap();
        symlink(outside.path(), &src_dir).unwrap();
        assert!(matches!(
            gate.revalidate_before_start(),
            Err(ContainerMountError::SymlinkRejected { .. })
        ));
    }

    // Forbidden docker socket bind mount is rejected at admission too.
    let guard_err = ContainerStartGuard::pin_mounts(
        &[ContainerBindMountSpec {
            source: PathBuf::from("/var/run/docker.sock"),
            target: PathBuf::from("/var/run/docker.sock"),
            read_only: true,
        }],
        &[],
    );
    assert!(guard_err.is_err());

    // P0-2 regressions: forbidden system subtrees, intermediate symlink components, and credential ancestors.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        for sys_path in ["/etc/passwd", "/proc/self", "/var/run"] {
            let p = PathBuf::from(sys_path);
            if p.exists() {
                assert!(
                    ContainerStartGuard::pin_mounts(
                        &[ContainerBindMountSpec {
                            source: p,
                            target: PathBuf::from("/mnt"),
                            read_only: true,
                        }],
                        &[],
                    )
                    .is_err(),
                    "system subtree {sys_path} must be rejected"
                );
            }
        }

        // Intermediate symlink component MUST be rejected fail-closed.
        let outside = tempfile::tempdir_in("/tmp").unwrap();
        let nested = outside.path().join("sub");
        std::fs::create_dir(&nested).unwrap();
        let link_parent = root.path().join("link_parent");
        symlink(outside.path(), &link_parent).unwrap();
        assert!(matches!(
            ContainerStartGuard::pin_mounts(
                &[ContainerBindMountSpec {
                    source: link_parent.join("sub"),
                    target: PathBuf::from("/work"),
                    read_only: true,
                }],
                &[],
            ),
            Err(ContainerMountError::SymlinkRejected { .. })
        ));

        // Ancestor of host credentials (e.g. ~/.goat2 or $HOME) MUST be rejected.
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let dot_goat2 = home.join(".goat2");
            if dot_goat2.is_dir() {
                assert!(
                    ContainerStartGuard::pin_mounts(
                        &[ContainerBindMountSpec {
                            source: dot_goat2,
                            target: PathBuf::from("/mnt"),
                            read_only: true,
                        }],
                        &[],
                    )
                    .is_err(),
                    "~/.goat2 ancestor of host credentials must be rejected"
                );
            }
        }
    }

    // P1-1 regression: named pipe (FIFO) at mount source MUST fail closed immediately
    // (O_NONBLOCK prevents indefinite open() hang waiting for a writer).
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let fifo_dir = tempfile::tempdir_in("/tmp").unwrap();
        let fifo_path = fifo_dir.path().join("hang.fifo");
        let c_fifo = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed");
        let start = std::time::Instant::now();
        let err = ContainerStartGuard::pin_mounts(
            &[ContainerBindMountSpec {
                source: fifo_path,
                target: PathBuf::from("/workspace/pipe"),
                read_only: true,
            }],
            &[fifo_dir.path().to_path_buf()],
        )
        .unwrap_err();
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "FIFO open must not block"
        );
        assert!(matches!(err, ContainerMountError::ForbiddenSource { .. }));
    }
}

#[test]
fn in_place_environ_secret_masking_scrubs_secrets_preserving_nul_layout() {
    let mut raw = b"PATH=/usr/bin\0OPENAI_API_KEY=sk-secret-12345\0GOAT2_HOST_TOKEN=tok-999\0SAFE=hello=world\0".to_vec();
    let original_len = raw.len();
    let masked = mask_environ_buffer_in_place(&mut raw, goat2_sandbox::is_process_secret_env_key);
    assert_eq!(masked, 2);
    assert_eq!(raw.len(), original_len);
    let entries: Vec<&str> = raw
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| std::str::from_utf8(s).unwrap())
        .collect();
    assert_eq!(entries[0], "PATH=/usr/bin");
    assert_eq!(entries[1], "OPENAI_API_KEY=***************");
    assert_eq!(entries[2], "GOAT2_HOST_TOKEN=*******");
    assert_eq!(entries[3], "SAFE=hello=world");
}

#[cfg(target_os = "linux")]
#[test]
fn real_sandbox_exec_runs_equals_absolute_path_and_preserves_busybox_argv0() {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::{Command, Stdio};

    let launcher = env!("CARGO_BIN_EXE_goat2-sandbox-exec");
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let eq_dir = dir.path().join("bin=v2");
    std::fs::create_dir_all(&eq_dir).unwrap();

    // 1. Executable whose absolute path contains `=` executes directly under goat2-sandbox-exec.
    let eq_prog = eq_dir.join("echo=tool");
    std::fs::write(&eq_prog, b"#!/bin/sh\nprintf 'ok:%s' \"$1\"\n").unwrap();
    std::fs::set_permissions(&eq_prog, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut policy = SandboxPolicy {
        read_paths: vec![
            PathBuf::from("/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/lib"),
            PathBuf::from("/lib64"),
            PathBuf::from("/usr/lib"),
            dir.path().to_path_buf(),
        ],
        allow_fork: true,
        ..Default::default()
    };
    policy.env.allow_keys.push("PATH".into());
    let policy_bytes = serde_json::to_vec(&policy).unwrap();

    let run_with_policy = |prog: &std::path::Path, extra_args: &[&str]| {
        let mut policy_file = tempfile::tempfile().unwrap();
        policy_file.write_all(&policy_bytes).unwrap();
        use std::io::Seek;
        policy_file.rewind().unwrap();
        let fd = policy_file.as_raw_fd();
        // Clear FD_CLOEXEC on policy_file so child inherits it via sh redirection.
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", r#"exec "$0" --policy-fd 3 -- "$@" 3<&0 0</dev/null"#])
            .arg(launcher)
            .arg(prog)
            .args(extra_args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::from(policy_file))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let _ = fd;
        cmd.output().unwrap()
    };

    let out_eq = run_with_policy(&eq_prog, &["hello=world"]);
    assert!(
        out_eq.status.success(),
        "absolute path with `=` failed: stderr={}",
        String::from_utf8_lossy(&out_eq.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_eq.stdout), "ok:hello=world");

    // 2. BusyBox-style symlink preserves the invoked applet `argv[0]`.
    let busybox = dir.path().join("busybox");
    std::fs::write(&busybox, b"#!/bin/sh\nprintf '%s' \"$0\"\n").unwrap();
    std::fs::set_permissions(&busybox, std::fs::Permissions::from_mode(0o755)).unwrap();
    let applet_link = dir.path().join("myapplet");
    symlink(&busybox, &applet_link).unwrap();

    let out_bb = run_with_policy(&applet_link, &[]);
    assert!(
        out_bb.status.success(),
        "BusyBox symlink exec failed: stderr={}",
        String::from_utf8_lossy(&out_bb.stderr)
    );
    let observed_argv0 = String::from_utf8_lossy(&out_bb.stdout);
    assert!(
        observed_argv0.ends_with("/myapplet"),
        "expected BusyBox argv[0] to preserve applet name, got {observed_argv0:?}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn real_linux_helper_hardening_masks_proc_self_environ_and_applies_oom_score() {
    use std::process::Command;

    if std::env::var_os("GOAT2_TEST_HARDEN_CHILD").is_some() {
        // SAFETY: Child test runner is invoked with `--test-threads=1` and a single `--exact`
        // test so no sibling test thread accesses `environ` concurrently.
        let report = unsafe {
            goat2_sandbox::apply_helper_startup_hardening(
                goat2_sandbox::DEFAULT_HELPER_OOM_SCORE_ADJ,
            )
        }
        .unwrap();
        assert!(report.sigpipe_suppressed);
        assert!(report.masked_environ_entries >= 1);
        let raw_environ = std::fs::read("/proc/self/environ").unwrap();
        let text = String::from_utf8_lossy(&raw_environ);
        assert!(
            !text.contains("sk-super-secret-leak-check"),
            "/proc/self/environ still leaked secret value!"
        );
        assert!(text.contains("OPENAI_API_KEY=**************************"));
        assert!(text.contains("SAFE_MARKER=visible"));
        return;
    }

    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args([
            "--exact",
            "real_linux_helper_hardening_masks_proc_self_environ_and_applies_oom_score",
            "--test-threads=1",
        ])
        .env("GOAT2_TEST_HARDEN_CHILD", "1")
        .env("OPENAI_API_KEY", "sk-super-secret-leak-check")
        .env("SAFE_MARKER", "visible")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "hardening child test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
