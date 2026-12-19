use super::*;

#[test]
fn maps_network_capabilities_fail_closed() {
    let deny = build_windows_plan(&SandboxPolicy::default()).unwrap();
    assert!(deny.app_container.capabilities.is_empty());

    let loopback = SandboxPolicy {
        network: NetworkPolicy::LoopbackOnly,
        ..Default::default()
    };
    assert!(matches!(
        build_windows_plan(&loopback),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_network",
            ..
        })
    ));

    let allowlist = SandboxPolicy {
        network: NetworkPolicy::Allowlist {
            hosts: vec!["api.example.com".to_string()],
            ports: vec![443],
        },
        ..Default::default()
    };
    assert!(matches!(
        build_windows_plan(&allowlist),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_network",
            ..
        })
    ));

    let proxy_only = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: Some(8080),
            proxy_socket: None,
        },
        ..Default::default()
    };
    assert!(matches!(
        build_windows_plan(&proxy_only),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_network",
            ..
        })
    ));
}

#[test]
fn windows_env_isolation_strips_profilers_credentials_and_builds_sorted_utf16_block() {
    let mut policy = SandboxPolicy::default();
    policy.env.allow_keys.push("SystemRoot".to_string());
    policy.env.allow_keys.push("PATH".to_string());
    policy
        .env
        .set
        .insert("GOAT_ISOLATED".to_string(), "1".to_string());

    let inherited = vec![
        ("systemroot".to_string(), r"C:\Windows".to_string()),
        ("Path".to_string(), r"C:\Windows\System32".to_string()),
        ("OPENAI_API_KEY".to_string(), "sk-secret".to_string()),
        ("GOAT2_HOST_TOKEN".to_string(), "tok-secret".to_string()),
        (
            "DOTNET_STARTUP_HOOKS".to_string(),
            r"C:\evil.dll".to_string(),
        ),
        ("COR_ENABLE_PROFILING".to_string(), "1".to_string()),
        ("NODE_OPTIONS".to_string(), "--require evil.js".to_string()),
    ];

    let plan = scrub_windows_environment(&policy, &inherited).unwrap();
    assert_eq!(
        plan.effective_env.get("systemroot").map(String::as_str),
        Some(r"C:\Windows")
    );
    assert_eq!(
        plan.effective_env.get("Path").map(String::as_str),
        Some(r"C:\Windows\System32")
    );
    assert_eq!(
        plan.effective_env.get("GOAT_ISOLATED").map(String::as_str),
        Some("1")
    );
    assert!(!plan.effective_env.contains_key("OPENAI_API_KEY"));
    assert!(!plan.effective_env.contains_key("GOAT2_HOST_TOKEN"));
    assert!(!plan.effective_env.contains_key("DOTNET_STARTUP_HOOKS"));
    assert!(!plan.effective_env.contains_key("COR_ENABLE_PROFILING"));
    assert!(!plan.effective_env.contains_key("NODE_OPTIONS"));

    assert_eq!(build_windows_env_block(&BTreeMap::new()), vec![0u16, 0u16]);
    let block = build_windows_env_block(&plan.effective_env);
    assert!(block.ends_with(&[0u16, 0u16]));

    let profile = Path::new(r"C:\Users\alice");
    let win_plan = build_windows_plan_for_profile(&policy, Some(profile)).unwrap();
    assert!(win_plan.credential_masks.contains(&profile.join(".ssh")));
    assert!(
        win_plan
            .credential_masks
            .contains(&profile.join(r".goat2\secrets\mcp-oauth.sealed"))
    );
}

#[test]
fn maps_acls_and_job_object_limits() {
    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(PathBuf::from(r"C:\read_only"));
    policy.read_paths.push(PathBuf::from(r"C:\shared"));
    policy.write_paths.push(PathBuf::from(r"C:\shared"));
    policy.write_paths.push(PathBuf::from(r"C:\output"));
    policy.limits.max_cpu_seconds = Some(30);
    policy.limits.max_memory_bytes = Some(256 * 1024 * 1024);
    policy.allow_fork = false;

    let plan = build_windows_plan(&policy).unwrap();

    assert_eq!(plan.app_container.path_acls.len(), 3);
    assert_eq!(
        plan.app_container.path_acls[0],
        PathAclEntry {
            path: PathBuf::from(r"C:\read_only"),
            access: PathAccessMask::ReadOnly,
        }
    );
    assert_eq!(
        plan.app_container.path_acls[1],
        PathAclEntry {
            path: PathBuf::from(r"C:\shared"),
            access: PathAccessMask::ReadWrite,
        }
    );
    assert_eq!(
        plan.app_container.path_acls[2],
        PathAclEntry {
            path: PathBuf::from(r"C:\output"),
            access: PathAccessMask::ReadWrite,
        }
    );

    assert!(plan.job_limits.kill_on_job_close);
    assert!(plan.job_limits.die_on_unhandled_exception);
    assert!(plan.job_limits.ui_restrictions_all);
    assert_eq!(plan.job_limits.active_process_limit, Some(1));
    assert_eq!(
        plan.job_limits.process_memory_limit,
        Some(256 * 1024 * 1024)
    );
    assert_eq!(
        plan.job_limits.per_job_user_time_limit_100ns,
        Some(300_000_000)
    );
}

#[test]
fn allows_multiple_processes_when_fork_enabled() {
    let mut policy = SandboxPolicy {
        allow_fork: true,
        ..Default::default()
    };
    policy.limits.max_processes = Some(8);
    let plan = build_windows_plan(&policy).unwrap();
    assert_eq!(plan.job_limits.active_process_limit, Some(8));
}

#[test]
fn write_restricted_token_fails_closed_for_any_deny_read_or_masked_paths() {
    let profile = Path::new(r"C:\Users\alice");

    // 1. Direct token-flag helper fails closed when WRITE_RESTRICTED + deny_read_paths.
    let err = validate_windows_token_flags_for_deny_reads(
        WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED,
        &[PathBuf::from(r"C:\Users\alice\.ssh")],
    )
    .expect_err("WRITE_RESTRICTED with deny_read_paths must fail closed");
    assert!(matches!(
        err,
        SandboxError::EnforcementFailed {
            stage: "windows_write_restricted_token",
            ..
        }
    ));

    // Zero deny_read_paths passes the flag-only helper.
    assert!(
        validate_windows_token_flags_for_deny_reads(WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED, &[])
            .is_ok()
    );

    // 2. Policy with explicit deny-read paths fails closed under WriteRestricted mode.
    let policy = SandboxPolicy::default();
    let err_explicit = build_windows_restricted_token_plan(
        &policy,
        Some(profile),
        &[PathBuf::from(r"C:\secrets\private.key")],
        WindowsTokenMode::WriteRestricted,
    )
    .expect_err("WriteRestricted must fail closed when explicit deny_read_paths are set");
    assert!(matches!(
        err_explicit,
        SandboxError::EnforcementFailed {
            stage: "windows_write_restricted_token",
            ..
        }
    ));

    // 3. Policy with mask_credentials=true and no explicit deny_read_paths still fails closed
    // under WriteRestricted mode (even without USERPROFILE).
    let err_mask =
        build_windows_restricted_token_plan(&policy, None, &[], WindowsTokenMode::WriteRestricted)
            .expect_err("WriteRestricted must fail closed when mask_credentials is active");
    assert!(matches!(
        err_mask,
        SandboxError::EnforcementFailed {
            stage: "windows_write_restricted_token",
            ..
        }
    ));

    // 4. Policy with mask_credentials=false + explicit masked_paths still fails closed under
    // WriteRestricted mode before reaching ImmutableSafetyGate.
    let mut masked_only = SandboxPolicy {
        mask_credentials: false,
        ..Default::default()
    };
    masked_only
        .masked_paths
        .push(PathBuf::from(r"C:\work\.env"));
    let err_masked = build_windows_restricted_token_plan(
        &masked_only,
        None,
        &[],
        WindowsTokenMode::WriteRestricted,
    )
    .expect_err("WriteRestricted must fail closed when masked_paths is non-empty");
    assert!(matches!(
        err_masked,
        SandboxError::EnforcementFailed {
            stage: "windows_write_restricted_token",
            ..
        }
    ));

    // 5. AppContainer mode succeeds and retains deny_read_paths + sandbox plan.
    let appcontainer = build_windows_restricted_token_plan(
        &policy,
        Some(profile),
        &[PathBuf::from(r"C:\secrets\private.key")],
        WindowsTokenMode::AppContainer,
    )
    .expect("AppContainer supports deny-read / credential masking");
    assert_eq!(appcontainer.mode, WindowsTokenMode::AppContainer);
    assert_eq!(appcontainer.flags, 0);
    assert!(
        appcontainer
            .deny_read_paths
            .contains(&PathBuf::from(r"C:\secrets\private.key"))
    );
    assert!(appcontainer.sandbox_plan.is_some());
}

#[test]
fn rejects_dangerous_cross_os_windows_file_link_targets() {
    for bad in [
        "CON",
        "con",
        "NUL",
        "nul.txt",
        "PRN.",
        "AUX ",
        "COM1",
        "com9.log",
        "COM\u{00B9}",
        "LPT1",
        "lpt9.dat",
        "LPT\u{00B3}.txt",
        r"C:\work\CON",
        r"C:\work\CON .txt",
        r"C:\work\NUL  .log",
        r"C:\work\COM1 .dat",
        r"C:\work\NUL\sub.txt",
        r"C:\work\file.txt:Zone.Identifier",
        r"C:\work\file.txt:$DATA",
        r"C:\work\dir:ads\inner.txt",
        "file.txt:hidden",
        r"\\server\IPC$",
        r"\\10.0.0.1\ipc$\pipe\srvsvc",
        r"\\server\\IPC$",
        "//server/IPC$",
        "//server//IPC$",
        "///server/IPC$",
        r"\/server\IPC$",
        r"/\server/IPC$",
        "//server/ipc$/pipe",
        r"\\?\UNC\server\IPC$",
        r"\\?\UNC\\server\IPC$",
        r"\\?\UNC\server\\IPC$",
        r"\/?\UNC\server\IPC$",
        "//?/UNC/server/ipc$/foo",
        r"\\.\CON",
        r"\\.\PhysicalDrive0",
        r"\/.\PhysicalDrive0",
        r"/\.\COM1",
        "//./NUL",
        r"\??\C:\Windows",
        r"\??/C:/Windows",
        r"/??\C:\Windows",
        r"\\?\GLOBALROOT",
        r"\\?\GLOBALROOT\Device\Harddisk0",
        r"\\?/GLOBALROOT/Device/HarddiskVolume1",
        r"\\?\PhysicalDrive0",
        r"\\?\pipe\srvsvc",
        r"\\?\Volume{00000000-0000-0000-0000-000000000000}\",
        r"\\?\éééé",
        r"\\?\한한한한/",
    ] {
        assert!(
            is_dangerous_windows_link_target(bad),
            "must reject dangerous Windows file link target {bad:?}"
        );
        assert!(
            matches!(
                validate_windows_file_link_target("link_target", bad),
                Err(SandboxError::InvalidPath { .. })
            ),
            "validate_windows_file_link_target must return InvalidPath for {bad:?}"
        );
    }

    for safe in [
        r"C:\work\project\console.txt",
        r"C:\work\COM0",
        r"C:\work\COM10",
        r"C:\work\LPT0",
        r"C:\work\LPT10",
        r"C:\work\CON1",
        r"C:\work\nullable.rs",
        r"C:\work\auxiliary\printer.log",
        "/tmp/work/safe_target.txt",
        "relative/safe_target.txt",
    ] {
        assert!(
            !is_dangerous_windows_link_target(safe),
            "safe target {safe:?} must not be rejected"
        );
        assert!(validate_windows_file_link_target("link_target", safe).is_ok());
    }
}
