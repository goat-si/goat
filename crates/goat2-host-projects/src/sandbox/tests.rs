use super::*;
use goat2_sandbox::NetworkPolicy;

#[test]
fn execution_mode_parsing_accepts_known_values_and_fails_closed_on_unknown() {
    for raw in ["", "off", "OFF", "disabled", "0", "false"] {
        assert_eq!(
            SandboxExecutionMode::parse(raw).unwrap(),
            SandboxExecutionMode::Off
        );
    }
    for raw in ["enforce", "STRICT", "on", "1", "true"] {
        assert_eq!(
            SandboxExecutionMode::parse(raw).unwrap(),
            SandboxExecutionMode::Enforce
        );
    }
    for raw in ["loopback", "loopback_only", " LOOPBACK "] {
        assert_eq!(
            SandboxExecutionMode::parse(raw).unwrap(),
            SandboxExecutionMode::EnforceLoopback
        );
    }
    assert_eq!(
        SandboxExecutionMode::parse("proxy_only:8899").unwrap(),
        SandboxExecutionMode::EnforceProxyOnly { proxy_port: 8899 }
    );
    assert_eq!(
        SandboxExecutionMode::parse("job_env").unwrap(),
        SandboxExecutionMode::WindowsJobEnv
    );
    assert!(matches!(
        SandboxExecutionMode::parse("proxy_only:0"),
        Err(HostSandboxError::InvalidMode(_))
    ));
    assert!(matches!(
        SandboxExecutionMode::parse("permissive"),
        Err(HostSandboxError::InvalidMode(val)) if val == "permissive"
    ));
}

#[test]
fn build_workspace_policy_constructs_valid_policies_and_rejects_invalid_config() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let extra_read = dir.path().join("shared-read");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&extra_read).unwrap();

    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        allow_fork: true,
        max_cpu_seconds: Some(60),
        max_open_files: Some(256),
        ..Default::default()
    };

    #[cfg(windows)]
    {
        assert!(matches!(
            build_workspace_policy(&workspace, std::slice::from_ref(&extra_read), &[], &cfg),
            Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
                _
            )))
        ));
        let lb_cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::EnforceLoopback,
            ..Default::default()
        };
        assert!(matches!(
            build_workspace_policy(&workspace, &[], &[], &lb_cfg),
            Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
                _
            )))
        ));
        let proxy_cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::EnforceProxyOnly { proxy_port: 8899 },
            ..Default::default()
        };
        assert!(matches!(
            build_workspace_policy(&workspace, &[], &[], &proxy_cfg),
            Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
                _
            )))
        ));
        // Explicit WindowsJobEnv succeeds with scrubbed env + credential masking + Deny network.
        let job_env_cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::WindowsJobEnv,
            allow_fork: false,
            ..Default::default()
        };
        let win_policy = build_workspace_policy(
            &workspace,
            std::slice::from_ref(&extra_read),
            &[],
            &job_env_cfg,
        )
        .unwrap();
        assert_eq!(win_policy.network, NetworkPolicy::Deny);
        assert!(win_policy.env.scrub_all);
        assert!(win_policy.mask_credentials);
        assert!(win_policy.block_exec_hijacking);
    }

    #[cfg(not(windows))]
    {
        let policy =
            build_workspace_policy(&workspace, std::slice::from_ref(&extra_read), &[], &cfg)
                .unwrap();
        assert_eq!(policy.network, NetworkPolicy::Deny);
        assert_eq!(policy.working_dir.as_deref(), Some(workspace.as_path()));
        assert!(policy.write_paths.contains(&workspace));
        assert!(policy.read_paths.contains(&extra_read));
        assert!(policy.allow_exec);
        assert!(policy.allow_fork);
        assert!(policy.limits.disable_core_dumps);
        assert_eq!(policy.limits.max_cpu_seconds, Some(60));
        assert!(policy.env.scrub_all);

        // Loopback mode succeeds on macOS and fails closed on Linux (where Landlock/seccomp
        // cannot enforce loopback-only egress without a dedicated loopback netns).
        let lb_cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::EnforceLoopback,
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        assert!(matches!(
            build_workspace_policy(&workspace, &[], &[], &lb_cfg),
            Err(HostSandboxError::Policy(SandboxError::EnforcementFailed {
                stage: "linux_network",
                ..
            }))
        ));
        #[cfg(target_os = "macos")]
        {
            let lb_policy = build_workspace_policy(&workspace, &[], &[], &lb_cfg).unwrap();
            assert_eq!(
                lb_policy.network,
                NetworkPolicy::LoopbackOnly {
                    allow_local_ports: Vec::new()
                }
            );
        }

        // Relative workspace path rejected fail-closed.
        assert!(matches!(
            build_workspace_policy(Path::new("relative/ws"), &[], &[], &cfg),
            Err(HostSandboxError::InvalidWorkspacePath { .. })
        ));

        // Zero resource limit rejected fail-closed by SandboxPolicy::validate.
        let bad_limit = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            max_cpu_seconds: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            build_workspace_policy(&workspace, &[], &[], &bad_limit),
            Err(HostSandboxError::Policy(
                SandboxError::InvalidResourceLimit { .. }
            ))
        ));

        // Root write path rejected fail-closed.
        #[cfg(unix)]
        assert!(matches!(
            build_workspace_policy(Path::new("/"), &[], &[], &cfg),
            Err(HostSandboxError::Policy(SandboxError::InvalidPath { .. }))
        ));
    }
}

#[cfg(unix)]
#[test]
fn build_workspace_policy_scrubs_host_secrets_and_preserves_safe_baseline_and_tmpdir() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    let temp_dir = SandboxTempDir::create().unwrap();
    let temp_path = temp_dir.path().to_path_buf();
    assert!(temp_path.is_dir());

    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        extra_env_allow_keys: vec!["CUSTOM_SAFE_FLAG".to_owned()],
        sandbox_temp_dir: Some(temp_path.clone()),
        ..Default::default()
    };
    let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    assert!(policy.env.scrub_all);
    assert!(policy.write_paths.contains(&temp_path));
    assert_eq!(
        policy.env.set.get("TMPDIR").map(String::as_str),
        Some(temp_path.to_str().unwrap())
    );

    let inherited = vec![
        ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ("HOME".to_owned(), "/home/alice".to_owned()),
        (
            "GOAT_WORKTREE_PATH".to_owned(),
            workspace.to_string_lossy().into_owned(),
        ),
        ("CUSTOM_SAFE_FLAG".to_owned(), "enabled".to_owned()),
        ("OPENAI_API_KEY".to_owned(), "sk-secret-value".to_owned()),
        ("GOAT2_HOST_TOKEN".to_owned(), "tok-secret-value".to_owned()),
        (
            "ANTHROPIC_API_KEY".to_owned(),
            "sk-ant-secret-value".to_owned(),
        ),
        ("LD_PRELOAD".to_owned(), "/tmp/evil.so".to_owned()),
    ];

    let scrubbed = policy.scrub_environment(&inherited).unwrap();
    assert_eq!(
        scrubbed.get("PATH").map(String::as_str),
        Some("/usr/bin:/bin")
    );
    assert_eq!(
        scrubbed.get("HOME").map(String::as_str),
        Some("/home/alice")
    );
    assert_eq!(
        scrubbed.get("CUSTOM_SAFE_FLAG").map(String::as_str),
        Some("enabled")
    );
    assert_eq!(
        scrubbed.get("TMPDIR").map(String::as_str),
        Some(temp_path.to_str().unwrap())
    );
    assert_eq!(
        scrubbed.get("TEMP").map(String::as_str),
        Some(temp_path.to_str().unwrap())
    );
    assert_eq!(
        scrubbed.get("TMP").map(String::as_str),
        Some(temp_path.to_str().unwrap())
    );
    assert!(!scrubbed.contains_key("OPENAI_API_KEY"));
    assert!(!scrubbed.contains_key("GOAT2_HOST_TOKEN"));
    assert!(!scrubbed.contains_key("ANTHROPIC_API_KEY"));
    assert!(!scrubbed.contains_key("LD_PRELOAD"));

    drop(temp_dir);
    assert!(!temp_path.exists());
}

#[cfg(unix)]
#[test]
fn build_workspace_policy_includes_verified_worktree_gitdir_and_keeps_commondir_readonly() {
    let dir = tempfile::tempdir().unwrap();
    let repo_git = dir.path().join("repo/.git");
    let worktree_git = repo_git.join("worktrees/wt1");
    let workspace = dir.path().join("wt1");
    std::fs::create_dir_all(&worktree_git).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let workspace_dot_git = workspace.join(".git");
    std::fs::write(
        &workspace_dot_git,
        format!("gitdir: {}\n", worktree_git.display()),
    )
    .unwrap();
    std::fs::write(
        worktree_git.join("gitdir"),
        format!("{}\n", workspace_dot_git.display()),
    )
    .unwrap();
    std::fs::write(worktree_git.join("commondir"), "../..\n").unwrap();

    let expected_git_dir = std::fs::canonicalize(&worktree_git).unwrap();
    let expected_common_dir = std::fs::canonicalize(&repo_git).unwrap();
    assert_eq!(
        resolve_worktree_git_dir(&workspace),
        Some(expected_git_dir.clone())
    );

    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    assert!(policy.write_paths.contains(&expected_git_dir));
    assert!(
        !policy.write_paths.contains(&expected_common_dir),
        "shared repo .git commondir must NOT be writable (protects hooks/ and config)"
    );
    assert!(
        policy.read_paths.contains(&expected_common_dir),
        "shared repo .git commondir should remain readable for git objects/refs"
    );

    // Standard `.git` directory (non-worktree checkout) returns None.
    let normal_repo = dir.path().join("normal");
    std::fs::create_dir_all(normal_repo.join(".git")).unwrap();
    assert_eq!(resolve_worktree_git_dir(&normal_repo), None);
}

#[cfg(unix)]
#[test]
fn planted_worktree_gitdir_pointing_at_home_or_without_backpointer_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();

    // Attack 1: sandboxed script writes `gitdir: $HOME` (or arbitrary target folder) into `.git`.
    let fake_home = dir.path().join("fake-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let target_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| fake_home.clone());
    std::fs::write(
        workspace.join(".git"),
        format!("gitdir: {}\n", target_home.display()),
    )
    .unwrap();

    assert_eq!(resolve_worktree_git_dir(&workspace), None);
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    let canon_home = std::fs::canonicalize(&target_home).unwrap();
    assert!(
        !policy.write_paths.contains(&canon_home),
        "planted gitdir pointing at HOME must never be added to write_paths"
    );

    // Attack 2: valid-looking `<common>/worktrees/evil` layout but missing back-pointer
    // `<gitdir>/gitdir` pointing back to `<workspace>/.git`.
    let spoof_common = dir.path().join("spoof");
    let spoof_wt = spoof_common.join("worktrees/evil");
    std::fs::create_dir_all(&spoof_wt).unwrap();
    std::fs::write(spoof_wt.join("commondir"), "../..\n").unwrap();
    std::fs::write(
        workspace.join(".git"),
        format!("gitdir: {}\n", spoof_wt.display()),
    )
    .unwrap();
    assert_eq!(resolve_worktree_git_dir(&workspace), None);

    // Attack 3: back-pointer points to a DIFFERENT workspace's `.git`.
    let other_ws = dir.path().join("other-ws");
    std::fs::create_dir_all(&other_ws).unwrap();
    let other_dot_git = other_ws.join(".git");
    std::fs::write(&other_dot_git, "gitdir: /nonexistent\n").unwrap();
    std::fs::write(
        spoof_wt.join("gitdir"),
        format!("{}\n", other_dot_git.display()),
    )
    .unwrap();
    assert_eq!(resolve_worktree_git_dir(&workspace), None);

    // Attack 4 (TOCTOU race): sandboxed script plants `ws/evil/worktrees/a` INSIDE its own
    // writable workspace with a valid back-pointer & commondir, intending to RENAME_EXCHANGE
    // it with a symlink to `$HOME` before launcher exec. Must be rejected!
    let in_ws_common = workspace.join("evil");
    let in_ws_wt = in_ws_common.join("worktrees/a");
    std::fs::create_dir_all(&in_ws_wt).unwrap();
    let ws_dot_git = workspace.join(".git");
    std::fs::write(&ws_dot_git, format!("gitdir: {}\n", in_ws_wt.display())).unwrap();
    std::fs::write(
        in_ws_wt.join("gitdir"),
        format!("{}\n", ws_dot_git.display()),
    )
    .unwrap();
    std::fs::write(in_ws_wt.join("commondir"), "../..\n").unwrap();
    assert_eq!(
        resolve_worktree_git_dir(&workspace),
        None,
        "gitdir planted inside workspace_root must be rejected to prevent symlink-swap TOCTOU"
    );
    let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    let canon_in_ws_wt = std::fs::canonicalize(&in_ws_wt).unwrap();
    assert!(!policy.write_paths.contains(&canon_in_ws_wt));
}

#[cfg(unix)]
#[test]
fn trusted_repo_root_pins_worktree_commondir_to_project_git() {
    let dir = tempfile::tempdir().unwrap();
    let real_repo = dir.path().join("real-repo");
    let real_git = real_repo.join(".git");
    let real_wt_git = real_git.join("worktrees/wt1");
    let other_repo = dir.path().join("other-repo");
    let other_git = other_repo.join(".git");
    let other_wt_git = other_git.join("worktrees/wt1");
    let workspace = dir.path().join("wt1");
    std::fs::create_dir_all(&real_wt_git).unwrap();
    std::fs::create_dir_all(&other_wt_git).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();

    let ws_dot_git = workspace.join(".git");

    // Pointing at `other-repo/.git/worktrees/wt1` is rejected when pinned to `real-repo`.
    std::fs::write(&ws_dot_git, format!("gitdir: {}\n", other_wt_git.display())).unwrap();
    std::fs::write(
        other_wt_git.join("gitdir"),
        format!("{}\n", ws_dot_git.display()),
    )
    .unwrap();
    std::fs::write(other_wt_git.join("commondir"), "../..\n").unwrap();

    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        trusted_repo_root: Some(real_repo.clone()),
        ..Default::default()
    };
    let policy_other = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    let canon_other_wt = std::fs::canonicalize(&other_wt_git).unwrap();
    let canon_other_git = std::fs::canonicalize(&other_git).unwrap();
    assert!(!policy_other.write_paths.contains(&canon_other_wt));
    assert!(!policy_other.read_paths.contains(&canon_other_git));

    // Pointing at `real-repo/.git/worktrees/wt1` succeeds with isolated wt gitdir writable
    // and `real-repo/.git` read-only.
    std::fs::write(&ws_dot_git, format!("gitdir: {}\n", real_wt_git.display())).unwrap();
    std::fs::write(
        real_wt_git.join("gitdir"),
        format!("{}\n", ws_dot_git.display()),
    )
    .unwrap();
    std::fs::write(real_wt_git.join("commondir"), "../..\n").unwrap();

    let policy_real = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    let canon_real_wt = std::fs::canonicalize(&real_wt_git).unwrap();
    let canon_real_git = std::fs::canonicalize(&real_git).unwrap();
    assert!(policy_real.write_paths.contains(&canon_real_wt));
    assert!(!policy_real.write_paths.contains(&canon_real_git));
    assert!(policy_real.read_paths.contains(&canon_real_git));
}

#[test]
fn managed_egress_proxy_fences_lowercase_vars() {
    let policy = goat2_sandbox::SandboxPolicy {
        network: goat2_sandbox::NetworkPolicy::ProxyOnly {
            proxy_port: Some(8899),
            proxy_socket: Some(PathBuf::from("/run/goat2/proxy.sock")),
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    let inherited = vec![
        (
            "http_proxy".to_owned(),
            "http://attacker.invalid:3128".to_owned(),
        ),
        ("https_proxy".to_owned(), "".to_owned()),
        ("no_proxy".to_owned(), "*".to_owned()),
    ];
    let scrubbed = policy.scrub_environment(&inherited).unwrap();
    for key in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        assert_eq!(
            scrubbed.get(key).map(String::as_str),
            Some("http://127.0.0.1:8899"),
            "managed egress must fence {key}"
        );
    }
    assert!(!scrubbed.contains_key("no_proxy"));
    assert!(!scrubbed.contains_key("NO_PROXY"));
}

#[test]
fn container_mounts_are_revalidated_before_a_start() {
    let root = tempfile::tempdir().unwrap();
    let mount_dir = root.path().join("app");
    std::fs::create_dir(&mount_dir).unwrap();
    let mut gate = ContainerLifecycleGate::create(
        vec![ContainerBindMountSpec {
            source: mount_dir.clone(),
            target: PathBuf::from("/workspace"),
            read_only: false,
        }],
        vec![root.path().to_path_buf()],
    )
    .unwrap();
    assert!(matches!(
        gate.mark_started(),
        Err(ContainerMountError::RevalidationRequired)
    ));
    gate.revalidate_before_start().unwrap();
    assert_eq!(gate.mark_started().unwrap(), 1);
}

/// The path alone decides: looking for the workspace's repository would already sign in to the server.
#[cfg(windows)]
#[test]
fn a_workspace_or_program_on_a_share_or_a_git_bash_drive_is_refused() {
    let config = HostSandboxConfig {
        mode: SandboxExecutionMode::WindowsJobEnv,
        ..Default::default()
    };
    let field = |refused: HostSandboxError| match refused {
        HostSandboxError::Policy(SandboxError::InvalidPath { field, .. }) => field,
        other => panic!("{other}"),
    };
    let dir = tempfile::tempdir().unwrap();
    let policy = build_workspace_policy(dir.path(), &[], &[], &config).unwrap();
    let start = |program: &str, folder: &Path| {
        prepare_sandboxed_std_command::<&str, _>(Path::new(program), [], folder, &[], &policy, None)
    };
    for bad in [
        "//127.0.0.1/goat2-no-share/work",
        r"\\127.0.0.1\goat2-no-share\work",
        r"\\?\UNC\127.0.0.1\goat2-no-share\work",
    ] {
        let refused = build_workspace_policy(Path::new(bad), &[], &[], &config).unwrap_err();
        assert_eq!(field(refused), "workspace_root", "{bad}");
        assert_eq!(field(start(bad, dir.path()).err().unwrap()), "program");
        let refused = start("cmd.exe", Path::new(bad)).err().unwrap();
        assert_eq!(field(refused), "working_dir", "{bad}");
    }
    let drive = "/proc/cygdrive/c/Windows/System32/cmd.exe";
    assert_eq!(field(start(drive, dir.path()).err().unwrap()), "program");
    assert!(start("cmd.exe", dir.path()).is_ok());

    // The other folders are looked up with the workspace's repository.
    std::fs::write(dir.path().join(".git"), "gitdir: nowhere").unwrap();
    let share = PathBuf::from("//127.0.0.1/goat2-no-share/work");
    let build = |extra: &[PathBuf], config: &HostSandboxConfig| {
        field(build_workspace_policy(dir.path(), &[], extra, config).unwrap_err())
    };
    assert_eq!(build(std::slice::from_ref(&share), &config), "write_paths");
    let with_temp = HostSandboxConfig {
        sandbox_temp_dir: Some(share.clone()),
        ..config.clone()
    };
    assert_eq!(build(&[], &with_temp), "write_paths");
    let with_repository = HostSandboxConfig {
        trusted_repo_root: Some(share),
        ..config.clone()
    };
    assert_eq!(build(&[], &with_repository), "trusted_repo_root");
}

/// A script can write the workspace's ".git", so what stands there is not looked up on a server either.
#[cfg(windows)]
#[test]
fn a_repository_folder_on_a_share_is_not_looked_up() {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().to_str().unwrap();
    assert!(worktree_git::resolve_existing_canonical_dir(dir.path(), local).is_some());
    // The same folder through this computer's own server, where that is allowed.
    let share = format!(r"\\localhost\{}", local.replacen(':', "$", 1));
    if !Path::new(&share).is_dir() {
        eprintln!("NOT RUN: this user has no administrative share");
        return;
    }
    assert_eq!(
        worktree_git::resolve_existing_canonical_dir(dir.path(), &share),
        None
    );
}

#[cfg(windows)]
fn host_list_policy(folder: &Path) -> goat2_sandbox::SandboxPolicy {
    goat2_sandbox::SandboxPolicy {
        write_paths: vec![folder.to_path_buf()],
        network: NetworkPolicy::Allowlist {
            hosts: vec!["*.listed.invalid".to_owned()],
            ports: vec![443],
        },
        allow_fork: true,
        ..Default::default()
    }
}

/// A host list goes to the launcher, and everything else keeps its answer.
#[cfg(windows)]
#[tokio::test]
async fn a_host_list_reaches_the_windows_launcher() {
    let root = tempfile::tempdir().unwrap();
    let policy = host_list_policy(root.path());
    // It prints the policy it gets and its arguments.
    let stand_in = root.path().join("launcher.cmd");
    std::fs::write(&stand_in, "@findstr \"^\"\r\n@echo.\r\n@echo args %*\r\n").unwrap();
    let program = Path::new(r"C:\tools\program.exe");
    let env = [
        ("GIVEN".to_owned(), "x".repeat(20_000)),
        (
            "https_proxy".to_owned(),
            "http://elsewhere.invalid".to_owned(),
        ),
        ("NODE_OPTIONS".to_owned(), "--require=planted".to_owned()),
    ];
    let prepare = |policy: &goat2_sandbox::SandboxPolicy, launcher: &Path| {
        prepare_sandboxed_captured_tokio_command(
            program,
            ["one"],
            root.path(),
            &env,
            policy,
            Some(launcher),
        )
    };
    let out = prepare(&policy, &stand_in).unwrap().output().await.unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let mut lines = said.lines().filter(|line| !line.trim().is_empty());
    let got: goat2_sandbox::SandboxPolicy = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(got.network, policy.network);
    assert_eq!(got.working_dir.as_deref(), Some(root.path()));
    assert_eq!(got.env.set.keys().collect::<Vec<_>>(), ["GIVEN"]);
    assert_eq!(got.env.set["GIVEN"].len(), 20_000);
    assert!(got.env.allow_keys.contains(&"SystemRoot".to_owned()));
    assert_eq!(
        lines.next().unwrap().trim(),
        r"args --policy-stdin -- C:\tools\program.exe one"
    );

    assert!(matches!(
        prepare(&policy, &root.path().join("none.exe")),
        Err(HostSandboxError::LauncherNotFound(_))
    ));
    let mut other = policy.clone();
    for network in [
        NetworkPolicy::Deny,
        NetworkPolicy::LoopbackOnly {
            allow_local_ports: vec![],
        },
    ] {
        other.network = network;
        assert!(prepare(&other, &stand_in).is_err(), "{other:?}");
    }
    // These callers could not tell a refused launch from a started one.
    let plain =
        prepare_sandboxed_std_command(program, ["one"], root.path(), &[], &policy, Some(&stand_in));
    assert!(plain.is_err());
}

/// From the host's builder to the kernel: `cargo build -p goat2-sandbox --bin goat2-sandbox-exec` and set
/// GOAT2_TEST_LAUNCHER to it.
#[cfg(windows)]
#[tokio::test]
#[ignore = "needs the launcher, which this crate does not build"]
async fn the_real_launcher_enforces_a_host_list_for_the_host() {
    let launcher =
        PathBuf::from(std::env::var_os("GOAT2_TEST_LAUNCHER").expect("GOAT2_TEST_LAUNCHER"));
    let root = tempfile::tempdir().unwrap();
    let policy = host_list_policy(root.path());
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let ask = async |url: &str, more: &[&str]| {
        let mut args = vec![
            "-s",
            "-o",
            "body",
            "-m",
            "20",
            "-w",
            "%{http_connect} %{exitcode}",
        ];
        args.extend(more);
        args.push(url);
        let curl = system.join("curl.exe");
        let mut command = prepare_sandboxed_captured_tokio_command(
            &curl,
            &args,
            root.path(),
            &[],
            &policy,
            Some(&launcher),
        )
        .unwrap();
        let out = command.output().await.unwrap();
        assert!(out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    // The proxy says no to one and does not find the other. Past the proxy there is nothing (7: cannot connect).
    assert_eq!(ask("https://unlisted.invalid", &[]).await, "403 56");
    assert_eq!(ask("https://a.listed.invalid", &[]).await, "502 56");
    assert_eq!(ask("https://192.0.2.1", &["--noproxy", "*"]).await, "000 7");
}

#[test]
fn local_ports_limit_the_loopback_and_proxy_modes_only() {
    assert_eq!(
        config::parse_local_ports(" 3000, 5173 ,").unwrap(),
        [3000, 5173]
    );
    for bad in ["x", "70000", "-1", "3000;5173"] {
        assert!(config::parse_local_ports(bad).is_err(), "{bad}");
    }
    let ports = vec![3000];
    assert_eq!(
        SandboxExecutionMode::EnforceLoopback.network_policy(ports.clone()),
        NetworkPolicy::LoopbackOnly {
            allow_local_ports: ports.clone()
        }
    );
    assert_eq!(
        SandboxExecutionMode::Enforce.network_policy(ports),
        NetworkPolicy::Deny
    );
}

#[cfg(unix)]
#[test]
fn the_launcher_is_the_one_beside_the_real_host() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (install, links) = (root.join("versions/1"), root.join("bin"));
    for folder in [&install, &links] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let host = install.join("goat2-host");
    std::fs::write(&host, "program").unwrap();
    std::os::unix::fs::symlink(&host, links.join("goat2-host")).unwrap();
    // A launcher beside the link, where an agent can write, does not count.
    std::fs::write(links.join(LAUNCHER_NAME), "planted").unwrap();
    assert_eq!(launcher_beside_host(&links.join("goat2-host")), None);
    let launcher = install.join(LAUNCHER_NAME);
    std::fs::write(&launcher, "program").unwrap();
    for exe in [host, links.join("goat2-host")] {
        assert_eq!(launcher_beside_host(&exe), Some(launcher.clone()));
    }
}
