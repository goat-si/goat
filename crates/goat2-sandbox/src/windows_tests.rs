use super::*;

#[test]
fn maps_network_capabilities_fail_closed() {
    let deny = build_windows_plan(&SandboxPolicy::default()).unwrap();
    assert!(deny.app_container.capabilities.is_empty());

    let loopback = SandboxPolicy {
        network: NetworkPolicy::LoopbackOnly {
            allow_local_ports: Vec::new(),
        },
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
            allow_local_ports: Vec::new(),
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

    // Denies come first: Windows reads an ACL in order.
    let acls = &plan.app_container.path_acls;
    let denies = acls.len() - 3;
    let (deny, allow) = acls.split_at(denies);
    for path in [r"C:\shared\.git", r"C:\output\.claude"] {
        assert!(deny.contains(&PathAclEntry {
            path: PathBuf::from(path),
            access: PathAccessMask::DenyWrite,
        }));
    }
    assert!(
        deny.iter()
            .all(|entry| entry.access.denied_rights().is_some())
    );
    assert_eq!(
        allow[0],
        PathAclEntry {
            path: PathBuf::from(r"C:\read_only"),
            access: PathAccessMask::ReadOnly,
        }
    );
    assert_eq!(
        allow[1],
        PathAclEntry {
            path: PathBuf::from(r"C:\shared"),
            access: PathAccessMask::ReadWrite,
        }
    );
    assert_eq!(
        allow[2],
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

#[test]
fn link_targets_on_shares_and_git_bash_drives_are_refused() {
    let reason = |target: &str| match validate_windows_file_link_target("link_target", target) {
        Err(SandboxError::InvalidPath { reason, .. }) => reason,
        other => panic!("{target}: {other:?}"),
    };
    for share in [
        r"\\server",
        r"\\server\share",
        r"\\server@SSL@443\DavWWWRoot\x",
        r"\\10.0.0.1\c$\Users",
        "//server/share/file.txt",
        "///server/share",
        r"\/server/share",
        r"/\server\share",
        r"\\?\UNC\server\share\file.txt",
        "//?/unc/server/share",
    ] {
        assert!(reason(share).contains("network share"), "{share}");
    }
    for drive in [
        "/proc/cygdrive",
        "/proc/cygdrive/c",
        "/proc/cygdrive/c/Users/me",
        "/proc/cygdrive/c/..",
        "/PROC/CygDrive/D/",
        "/proc/./cygdrive//c",
        "/tmp/../proc/cygdrive/c",
        "/proc/self/../cygdrive/c",
        "/proc/self/root/proc/cygdrive/c",
        r"\proc\cygdrive\c",
        "../../proc/cygdrive/c",
        "docs/../../proc/cygdrive/c",
        "/cygdrive/c",
    ] {
        assert!(reason(drive).contains("Git Bash"), "{drive}");
    }
    for safe in [
        "/",
        "/proc/self/status",
        "/proc/cygdrives/c",
        "/home/me/cygdrive/c",
        "docs/proc/cygdrive/c",
        r"C:\proc\cygdrive\c",
        r"\\?\C:\work\file.txt",
    ] {
        assert!(
            validate_windows_file_link_target("link_target", safe).is_ok(),
            "{safe}"
        );
    }
}

#[test]
fn windows_wfp_egress_plan_scopes_all_rules_to_app_container_sid_and_preserves_loopback_ipc() {
    let valid_sid = "S-1-15-2-100-200-300-400-500-600-700";
    assert!(validate_app_container_sid(valid_sid).is_ok());
    for bad_sid in [
        "",
        "S-1-5-21-100-200",
        "S-1-15-2-",
        "S-1-15-2-abc",
        "S-1-15-3-1",
    ] {
        assert!(matches!(
            validate_app_container_sid(bad_sid),
            Err(SandboxError::EnforcementFailed {
                stage: "windows_wfp",
                ..
            })
        ));
    }

    // 1. NetworkPolicy::Deny with NO IPC ports emits zero permit rules and blocks IPv4+IPv6 egress.
    let deny_policy = SandboxPolicy::default();
    let deny_plan = build_windows_wfp_egress_plan(
        &deny_policy,
        valid_sid,
        &[],
        WfpEnforcementMode::CleanDegradeWhenUnprivileged,
    )
    .unwrap();
    assert!(deny_plan.session_dynamic);
    assert_eq!(deny_plan.sublayer_name, WFP_SANDBOX_SUBLAYER_NAME);
    assert_eq!(deny_plan.rules.len(), 2);
    assert!(deny_plan.rules.iter().all(|r| {
        r.action == WfpRuleAction::Block
            && r.app_container_sid == valid_sid
            && r.weight == WFP_BLOCK_RULE_WEIGHT
    }));

    // 2. NetworkPolicy::Deny with explicit GOAT host IPC port MUST require StrictFailClosed
    //    (cannot degrade unprivileged while granting privateNetworkClientServer) and permits ONLY
    //    127.0.0.1:port & ::1:port TCP.
    assert!(matches!(
        build_windows_wfp_egress_plan(
            &deny_policy,
            valid_sid,
            &[49152],
            WfpEnforcementMode::CleanDegradeWhenUnprivileged
        ),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            ..
        })
    ));
    let ipc_plan = build_windows_plan_with_wfp(
        &deny_policy,
        Some(Path::new(r"C:\Users\alice")),
        valid_sid,
        &[49152],
        WfpEnforcementMode::StrictFailClosed,
    )
    .unwrap();
    assert_eq!(
        ipc_plan.app_container.capabilities,
        vec![CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER]
    );
    assert_eq!(ipc_plan.wfp_egress.rules.len(), 4);
    assert!(ipc_plan.wfp_egress.rules.iter().any(|r| {
        r.action == WfpRuleAction::Permit
            && r.layer == WfpLayer::AleAuthConnectV4
            && r.remote_port == Some(49152)
            && r.protocol == WfpIpProtocol::Tcp
            && r.weight == WFP_PERMIT_RULE_WEIGHT
            && r.app_container_sid == valid_sid
    }));
    assert!(ipc_plan.wfp_egress.rules.iter().any(|r| {
        r.action == WfpRuleAction::Permit
            && r.layer == WfpLayer::AleAuthConnectV6
            && r.remote_port == Some(49152)
            && r.protocol == WfpIpProtocol::Tcp
            && r.weight == WFP_PERMIT_RULE_WEIGHT
            && r.app_container_sid == valid_sid
    }));

    // 3. ProxyOnly requires StrictFailClosed + TCP proxy_port and permits exact loopback port only.
    let proxy_policy = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: Some(8899),
            proxy_socket: None,
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    assert!(matches!(
        build_windows_wfp_egress_plan(
            &proxy_policy,
            valid_sid,
            &[],
            WfpEnforcementMode::CleanDegradeWhenUnprivileged
        ),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            ..
        })
    ));
    let proxy_plan = build_windows_plan_with_wfp(
        &proxy_policy,
        None,
        valid_sid,
        &[49152],
        WfpEnforcementMode::StrictFailClosed,
    )
    .unwrap();
    // Two ports (8899 + 49152) x IPv4/IPv6 permits (4) + IPv4/IPv6 catch-all blocks (2) = 6 rules.
    assert_eq!(proxy_plan.wfp_egress.rules.len(), 6);
    assert!(
        proxy_plan
            .wfp_egress
            .rules
            .iter()
            .all(|r| r.app_container_sid == valid_sid)
    );

    // 4. LoopbackOnly refuses unprivileged degradation, succeeds under StrictFailClosed.
    let loopback_policy = SandboxPolicy {
        network: NetworkPolicy::LoopbackOnly {
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    assert!(matches!(
        build_windows_wfp_egress_plan(
            &loopback_policy,
            valid_sid,
            &[],
            WfpEnforcementMode::CleanDegradeWhenUnprivileged
        ),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            ..
        })
    ));
    let loopback_plan = build_windows_wfp_egress_plan(
        &loopback_policy,
        valid_sid,
        &[],
        WfpEnforcementMode::StrictFailClosed,
    )
    .unwrap();
    assert_eq!(loopback_plan.rules.len(), 4);
    let named_ports = SandboxPolicy {
        network: NetworkPolicy::LoopbackOnly {
            allow_local_ports: vec![3000, 5173],
        },
        ..Default::default()
    };
    let named_plan = build_windows_wfp_egress_plan(
        &named_ports,
        valid_sid,
        &[],
        WfpEnforcementMode::StrictFailClosed,
    )
    .unwrap();
    let mut ports: Vec<Option<u16>> = named_plan
        .rules
        .iter()
        .filter(|rule| rule.action == WfpRuleAction::Permit)
        .map(|rule| rule.remote_port)
        .collect();
    ports.dedup();
    assert_eq!(ports, [Some(3000), Some(5173)], "no permit without a port");

    // 5. Port 0 and Allowlist fail closed.
    assert!(matches!(
        build_windows_wfp_egress_plan(
            &deny_policy,
            valid_sid,
            &[0],
            WfpEnforcementMode::StrictFailClosed
        ),
        Err(SandboxError::InvalidNetworkPolicy(_))
    ));
    let allowlist_policy = SandboxPolicy {
        network: NetworkPolicy::Allowlist {
            hosts: vec!["example.com".into()],
            ports: vec![443],
        },
        ..Default::default()
    };
    assert!(matches!(
        build_windows_wfp_egress_plan(
            &allowlist_policy,
            valid_sid,
            &[],
            WfpEnforcementMode::StrictFailClosed
        ),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            ..
        })
    ));
}

#[test]
fn an_allowlist_with_a_running_proxy_opens_only_the_proxys_port() {
    let sid = "S-1-15-2-1-2-3-4-5-6-7";
    let allowlist = SandboxPolicy {
        network: NetworkPolicy::Allowlist {
            hosts: vec!["example.com".into()],
            ports: vec![443],
        },
        ..Default::default()
    };
    // Job Object callers have no network filter, so for them it stays refused, with a proxy as well.
    assert!(build_windows_plan_for_profile(&allowlist, None).is_err());
    let bound = allowlist.with_egress_proxy(8123).unwrap();
    assert!(build_windows_plan_for_profile(&bound, None).is_err());
    let plan = |mode| build_windows_plan_with_wfp(&bound, None, sid, &[], mode);
    assert!(plan(WfpEnforcementMode::CleanDegradeWhenUnprivileged).is_err());
    let plan = plan(WfpEnforcementMode::StrictFailClosed).unwrap();
    let permits: Vec<_> = plan
        .wfp_egress
        .rules
        .iter()
        .filter(|rule| rule.action == WfpRuleAction::Permit)
        .collect();
    assert_eq!(permits.len(), 2, "{permits:?}");
    assert!(permits.iter().all(|rule| rule.remote_port == Some(8123)));
    assert!(
        !plan
            .app_container
            .capabilities
            .contains(&CAPABILITY_INTERNET_CLIENT)
    );
}

#[test]
fn windows_wfp_error_classification_handles_non_elevated_degradation_and_fail_closed() {
    for access_code in [WIN32_ERROR_ACCESS_DENIED, WFP_ERROR_ACCESS_DENIED] {
        // StrictFailClosed always fails closed on access denied.
        assert!(matches!(
            classify_wfp_open_error(access_code, WfpEnforcementMode::StrictFailClosed, true),
            Err(SandboxError::EnforcementFailed {
                stage: "windows_wfp",
                ..
            })
        ));
        // CleanDegradeWhenUnprivileged degrades cleanly and honestly reports fallback_enforced.
        let degraded_no_ac = classify_wfp_open_error(
            access_code,
            WfpEnforcementMode::CleanDegradeWhenUnprivileged,
            false,
        )
        .unwrap();
        assert!(matches!(
            degraded_no_ac,
            WfpApplyOutcome::DegradedUnprivileged {
                fallback_enforced: false,
                ..
            }
        ));
        let degraded_with_ac = classify_wfp_open_error(
            access_code,
            WfpEnforcementMode::CleanDegradeWhenUnprivileged,
            true,
        )
        .unwrap();
        assert!(matches!(
            degraded_with_ac,
            WfpApplyOutcome::DegradedUnprivileged {
                fallback_enforced: true,
                ..
            }
        ));
    }

    // Non-access errors (e.g. Base Filtering Engine stopped) ALWAYS fail closed even in degrade mode.
    assert!(matches!(
        classify_wfp_open_error(
            WFP_ERROR_BFE_NOT_RUNNING,
            WfpEnforcementMode::CleanDegradeWhenUnprivileged,
            true
        ),
        Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn windows_plan_rejects_non_utf8_unix_paths_fail_closed() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let mut policy = SandboxPolicy::default();
    policy
        .read_paths
        .push(PathBuf::from(OsString::from_vec(b"/tmp/bad-\xff".to_vec())));
    assert!(matches!(
        build_windows_plan(&policy),
        Err(SandboxError::InvalidPath {
            field: "read_paths",
            ..
        })
    ));
}
