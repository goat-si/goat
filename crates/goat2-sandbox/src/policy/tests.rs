use super::*;

#[test]
fn default_policy_is_fail_closed_and_valid() {
    let policy = SandboxPolicy::default();
    assert_eq!(policy.version, POLICY_VERSION);
    assert_eq!(policy.network, NetworkPolicy::Deny);
    assert!(policy.env.scrub_all);
    assert!(policy.limits.disable_core_dumps);
    assert!(policy.allow_exec);
    assert!(!policy.allow_fork);
    assert!(policy.validate().is_ok());
}

#[test]
fn json_rejects_unknown_fields_at_every_level() {
    let top_level = br#"{"version": 1, "unknown_switch": true}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(top_level),
        Err(SandboxError::PolicyParse(_))
    ));

    let env_level = br#"{"version": 1, "env": {"scrub_all": true, "extra": 1}}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(env_level),
        Err(SandboxError::PolicyParse(_))
    ));

    let limits_level = br#"{"version": 1, "limits": {"bogus": 42}}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(limits_level),
        Err(SandboxError::PolicyParse(_))
    ));

    let net_level = br#"{"version": 1, "network": {"mode": "deny", "extra": true}}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(net_level),
        Err(SandboxError::PolicyParse(_))
    ));

    let net_deny_hosts = br#"{"version": 1, "network": {"mode": "deny", "hosts": ["a.com"]}}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(net_deny_hosts),
        Err(SandboxError::PolicyParse(_))
    ));

    let net_allowlist_extra = br#"{"version": 1, "network": {"mode": "allowlist", "hosts": ["a.com"], "ports": [443], "extra": 1}}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(net_allowlist_extra),
        Err(SandboxError::PolicyParse(_))
    ));
}

#[test]
fn json_round_trip_all_network_modes_and_working_dir_validation() {
    for network in [
        NetworkPolicy::Deny,
        NetworkPolicy::LoopbackOnly {
            allow_local_ports: Vec::new(),
        },
        NetworkPolicy::ProxyOnly {
            proxy_port: Some(8080),
            proxy_socket: Some(PathBuf::from("/run/goat2/proxy.sock")),
            allow_local_ports: Vec::new(),
        },
        NetworkPolicy::Allowlist {
            hosts: vec!["api.example.com".to_string()],
            ports: vec![443],
        },
    ] {
        let policy = SandboxPolicy {
            network,
            working_dir: Some(PathBuf::from("/tmp/work")),
            ..Default::default()
        };
        let json = serde_json::to_vec(&policy).unwrap();
        let decoded = SandboxPolicy::from_json_slice(&json).unwrap();
        assert_eq!(decoded, policy);
    }

    // Cross-variant & invalid proxy_only JSON payloads fail closed.
    for bad in [
        &br#"{"version": 1, "network": {"mode": "proxy_only"}}"#[..],
        &br#"{"version": 1, "network": {"mode": "proxy_only", "proxy_port": 0}}"#[..],
        &br#"{"version": 1, "network": {"mode": "proxy_only", "proxy_port": 8080, "hosts": ["a.com"]}}"#[..],
        &br#"{"version": 1, "network": {"mode": "proxy_only", "proxy_socket": "relative.sock"}}"#[..],
        &br#"{"version": 1, "network": {"mode": "deny", "proxy_port": 8080}}"#[..],
        &br#"{"version": 1, "network": {"mode": "allowlist", "hosts": ["a.com"], "ports": [443], "proxy_port": 8080}}"#[..],
    ] {
        assert!(
            SandboxPolicy::from_json_slice(bad).is_err(),
            "expected invalid network payload to fail closed"
        );
    }

    let bad_wd = SandboxPolicy {
        working_dir: Some(PathBuf::from("../escape")),
        ..Default::default()
    };
    assert!(matches!(
        bad_wd.validate(),
        Err(SandboxError::InvalidPath {
            field: "working_dir",
            ..
        })
    ));
}

#[test]
fn rejects_unsupported_version_and_oversized_payload() {
    let bad_ver = br#"{"version": 2}"#;
    assert!(matches!(
        SandboxPolicy::from_json_slice(bad_ver),
        Err(SandboxError::UnsupportedVersion {
            expected: 1,
            actual: 2
        })
    ));

    let oversized = vec![b' '; MAX_POLICY_BYTES + 1];
    assert!(matches!(
        SandboxPolicy::from_json_slice(&oversized),
        Err(SandboxError::PolicyTooLarge { .. })
    ));
}

#[test]
fn rejects_invalid_paths_and_root_writes() {
    let cases = [
        ("relative", PathBuf::from("relative/path"), false),
        ("dot_relative", PathBuf::from("./local"), false),
        ("traversal_unix", PathBuf::from("/tmp/../etc"), false),
        ("traversal_win", PathBuf::from(r"C:\work\..\secret"), false),
        ("nul_byte", PathBuf::from("/tmp/a\0b"), false),
        ("empty", PathBuf::from(""), false),
        ("unix_root_write", PathBuf::from("/"), true),
        ("unix_root_dot_write", PathBuf::from("/./"), true),
        ("win_root_write", PathBuf::from(r"C:\"), true),
        ("win_root_slash_write", PathBuf::from("D:/"), true),
    ];

    for (label, path, as_write) in cases {
        let mut policy = SandboxPolicy::default();
        if as_write {
            policy.write_paths.push(path);
        } else {
            policy.read_paths.push(path);
        }
        assert!(
            matches!(policy.validate(), Err(SandboxError::InvalidPath { .. })),
            "expected InvalidPath for case `{label}`"
        );
    }
}

/// Windows gives a resolved path a prefix. The rest has to mean the same file with and without it.
#[test]
fn a_resolved_windows_path_counts_as_a_drive_path() {
    let write = |path: &str| SandboxPolicy {
        write_paths: vec![PathBuf::from(path)],
        ..Default::default()
    };
    assert!(write(r"\\?\C:\work\repo.v1").validate().is_ok());
    for path in [
        r"\\?\C:\",
        r"\\?\C:\work\..\Windows",
        r"\\?\C:\work.",
        r"\\?\C:\work \x",
        r"\\?\C:/work",
        r"\\?\C:\work/x",
        r"\\?\C:work",
        r"\\?\UNC\server\share\x",
        r"\\?\GLOBALROOT\Device\x",
        r"\\.\C:\work",
        r"\\?\C:\work\file:stream",
        r"\\?\C:\work\.git\hooks",
    ] {
        assert!(write(path).validate().is_err(), "{path}");
    }
}

#[test]
fn rejects_dangerous_cross_os_windows_file_link_targets_in_policy_paths() {
    for bad in [
        r"C:\work\CON",
        r"C:\work\CON .txt",
        r"C:\work\NUL  .log",
        r"C:\work\COM1 .dat",
        r"C:\work\nul.txt",
        r"C:\work\PRN.",
        r"C:\work\aux ",
        r"C:\work\COM1",
        r"C:\work\com9.log",
        r"C:\work\LPT1",
        r"C:\work\lpt9.dat",
        r"C:\work\NUL\nested.txt",
        r"C:\work\file.txt:Zone.Identifier",
        r"C:\work\file.txt:$DATA",
        r"C:\work\dir:hidden\file.txt",
        r"\\server\IPC$",
        r"\\127.0.0.1\ipc$\pipe",
        "//server/IPC$",
        "//server//IPC$",
        "///server/IPC$",
        "//server/ipc$/pipe",
        r"\\?\UNC\server\IPC$",
        r"\\?\PhysicalDrive0",
        r"\\?\éééé",
        r"\\?\한한한한/",
        r"\\.\PhysicalDrive0",
        "//./CON",
        "/tmp/work/COM1",
        "/tmp/work/file.txt:Zone.Identifier",
    ] {
        let mut read_policy = SandboxPolicy::default();
        read_policy.read_paths.push(PathBuf::from(bad));
        assert!(
            matches!(
                read_policy.validate(),
                Err(SandboxError::InvalidPath { .. })
            ),
            "read_paths must reject dangerous Windows link target {bad:?}"
        );

        let mut write_policy = SandboxPolicy::default();
        write_policy.write_paths.push(PathBuf::from(bad));
        assert!(
            matches!(
                write_policy.validate(),
                Err(SandboxError::InvalidPath { .. })
            ),
            "write_paths must reject dangerous Windows link target {bad:?}"
        );
    }

    // Legitimate near-names remain permitted.
    for safe in [
        r"C:\work\console.txt",
        r"C:\work\COM0",
        r"C:\work\COM10",
        r"C:\work\LPT0",
        r"C:\work\LPT10",
        r"C:\work\CON1",
        r"C:\work\nullable.rs",
        "/tmp/work/auxiliary.txt",
    ] {
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from(safe));
        assert!(
            policy.validate().is_ok(),
            "safe path {safe:?} must remain allowed, got {:?}",
            policy.validate()
        );
    }
}

/// Opening a share signs in to its server, and Git Bash reaches whole drives below /proc/cygdrive.
#[test]
fn rejects_network_shares_and_git_bash_drives_in_every_path_field() {
    type Put = fn(&mut SandboxPolicy, PathBuf);
    let with = |put: Put, path: &str| {
        let mut policy = SandboxPolicy::default();
        put(&mut policy, PathBuf::from(path));
        policy.validate()
    };
    let fields: [(&str, Put); 5] = [
        ("read_paths", |policy, path| policy.read_paths.push(path)),
        ("write_paths", |policy, path| policy.write_paths.push(path)),
        ("working_dir", |policy, path| {
            policy.working_dir = Some(path)
        }),
        ("masked_paths", |policy, path| {
            policy.masked_paths.push(path)
        }),
        ("scratch_paths", |policy, path| {
            policy.write_paths.push(path.clone());
            policy.scratch_paths.push(path);
        }),
    ];
    for (field, put) in fields {
        for bad in [
            r"\\server\share",
            "//server/share",
            "//server/share/work",
            r"/\server\share\work",
            r"\\?\UNC\server\share\work",
            "/proc/cygdrive/c",
            "/proc/cygdrive/c/",
            "/proc//cygdrive/d/work",
            "/cygdrive/c/Users",
        ] {
            let refused = with(put, bad);
            assert!(
                matches!(refused, Err(SandboxError::InvalidPath { .. })),
                "{field}: {bad}: {refused:?}"
            );
        }
        assert!(with(put, "/work/cygdrive/c").is_ok(), "{field}");
        assert!(with(put, r"C:\work\proc\cygdrive\c").is_ok(), "{field}");
    }
}

#[test]
fn rejects_invisible_and_bidi_controls_in_trusted_paths() {
    for control in [
        '\u{202a}', '\u{202e}', '\u{2066}', '\u{200b}', '\u{200f}', '\u{feff}',
    ] {
        let mut policy = SandboxPolicy::default();
        policy
            .write_paths
            .push(PathBuf::from(format!("/workspace/{control}name")));
        assert!(
            matches!(policy.validate(), Err(SandboxError::InvalidPath { .. })),
            "{control:?}"
        );
    }
}

#[test]
fn rejects_dangerous_and_malformed_env_keys() {
    let forbidden = [
        "LD_PRELOAD",
        "ld_preload",
        "LD_LIBRARY_PATH",
        "LD_AUDIT",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "DYLD_FRAMEWORK_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "BASH_ENV",
        "ENV",
        "IFS",
        "PROMPT_COMMAND",
        "ZDOTDIR",
        "NODE_OPTIONS",
        "PYTHONPATH",
        "RUBYOPT",
        "PERL5OPT",
        "GOAT2_SANDBOX_DISABLE",
        "goat2_sandbox_policy",
        "",
        "BAD=KEY",
        "BAD\0KEY",
    ];

    for key in forbidden {
        let mut p_allow = SandboxPolicy::default();
        p_allow.env.allow_keys.push(key.to_string());
        assert!(
            matches!(p_allow.validate(), Err(SandboxError::InvalidEnvKey { .. })),
            "allow_keys should reject {key:?}"
        );

        let mut p_set = SandboxPolicy::default();
        p_set.env.set.insert(key.to_string(), "v".to_string());
        assert!(
            matches!(p_set.validate(), Err(SandboxError::InvalidEnvKey { .. })),
            "set should reject {key:?}"
        );
    }

    let mut p_nul_val = SandboxPolicy::default();
    p_nul_val
        .env
        .set
        .insert("SAFE_KEY".to_string(), "bad\0val".to_string());
    assert!(matches!(
        p_nul_val.validate(),
        Err(SandboxError::InvalidEnvValue { .. })
    ));
}

#[test]
fn scrub_environment_enforces_allowlist_and_strips_dangerous_keys() {
    let inherited = vec![
        ("PATH".to_string(), "/usr/bin:/bin".to_string()),
        ("SECRET_TOKEN".to_string(), "top-secret".to_string()),
        ("LD_PRELOAD".to_string(), "/tmp/evil.so".to_string()),
        (
            "DYLD_INSERT_LIBRARIES".to_string(),
            "/tmp/evil.dylib".to_string(),
        ),
        ("GOAT2_SANDBOX_BYPASS".to_string(), "1".to_string()),
    ];

    let mut policy = SandboxPolicy::default();
    policy.env.allow_keys.push("PATH".to_string());
    policy
        .env
        .set
        .insert("APP_MODE".to_string(), "sandboxed".to_string());

    let env = policy.scrub_environment(&inherited).unwrap();
    assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
    assert_eq!(env.get("APP_MODE").map(String::as_str), Some("sandboxed"));
    assert!(!env.contains_key("SECRET_TOKEN"));
    assert!(!env.contains_key("LD_PRELOAD"));
    assert!(!env.contains_key("DYLD_INSERT_LIBRARIES"));
    assert!(!env.contains_key("GOAT2_SANDBOX_BYPASS"));

    let mut passthrough = SandboxPolicy::default();
    passthrough.env.scrub_all = false;
    let env2 = passthrough.scrub_environment(&inherited).unwrap();
    assert_eq!(env2.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
    assert_eq!(
        env2.get("SECRET_TOKEN").map(String::as_str),
        Some("top-secret")
    );
    assert!(!env2.contains_key("LD_PRELOAD"));
    assert!(!env2.contains_key("DYLD_INSERT_LIBRARIES"));
    assert!(!env2.contains_key("GOAT2_SANDBOX_BYPASS"));
}

#[test]
fn resource_limits_validation_rules() {
    let mut p = SandboxPolicy::default();
    p.limits.max_processes = Some(0);
    assert!(p.validate().is_ok());

    p.allow_fork = true;
    assert!(matches!(
        p.validate(),
        Err(SandboxError::InvalidResourceLimit {
            field: "max_processes",
            ..
        })
    ));

    for (field, mutator) in [
        (
            "max_cpu_seconds",
            (|l: &mut ResourceLimits| l.max_cpu_seconds = Some(0)) as fn(&mut ResourceLimits),
        ),
        ("max_memory_bytes", |l| l.max_memory_bytes = Some(0)),
        ("max_open_files", |l| l.max_open_files = Some(0)),
        ("max_file_size_bytes", |l| l.max_file_size_bytes = Some(0)),
    ] {
        let mut pol = SandboxPolicy::default();
        mutator(&mut pol.limits);
        assert!(matches!(
            pol.validate(),
            Err(SandboxError::InvalidResourceLimit { field: f, .. }) if f == field
        ));
    }
}

#[test]
fn network_allowlist_validation() {
    let p = SandboxPolicy {
        network: NetworkPolicy::Allowlist {
            hosts: vec!["api.example.com".to_string(), "127.0.0.1".to_string()],
            ports: vec![443],
        },
        ..Default::default()
    };
    assert!(p.validate().is_ok());

    for bad in [
        NetworkPolicy::Allowlist {
            hosts: vec![],
            ports: vec![443],
        },
        NetworkPolicy::Allowlist {
            hosts: vec!["example.com".to_string()],
            ports: vec![],
        },
        NetworkPolicy::Allowlist {
            hosts: vec!["example.com".to_string()],
            ports: vec![0],
        },
        NetworkPolicy::Allowlist {
            hosts: vec!["bad\"host".to_string()],
            ports: vec![443],
        },
        NetworkPolicy::Allowlist {
            hosts: vec!["*.com".to_string()],
            ports: vec![443],
        },
    ] {
        let pol = SandboxPolicy {
            network: bad,
            ..Default::default()
        };
        assert!(matches!(
            pol.validate(),
            Err(SandboxError::InvalidNetworkPolicy(_))
        ));
    }
}
#[test]
fn local_ports_are_read_under_both_names_and_checked() {
    let parse = |network: &str| {
        SandboxPolicy::from_json_slice(format!(r#"{{"network":{network}}}"#).as_bytes())
    };
    for name in ["allow_local_ports", "allowLocalPorts"] {
        let policy = parse(&format!(
            r#"{{"mode":"loopback_only","{name}":[3000,5173]}}"#
        ))
        .unwrap();
        assert_eq!(
            policy.network,
            NetworkPolicy::LoopbackOnly {
                allow_local_ports: vec![3000, 5173]
            }
        );
    }
    // Old policies read and write as before.
    let old = parse(r#"{"mode":"loopback_only"}"#).unwrap();
    let written = serde_json::to_value(&old.network).unwrap();
    assert_eq!(written, serde_json::json!({"mode": "loopback_only"}));

    let ports: Vec<u16> = (1..=65).collect();
    let too_many = serde_json::to_string(&ports).unwrap();
    for bad in ["[0]", "[80,80]", too_many.as_str()] {
        let network = format!(r#"{{"mode":"loopback_only","allow_local_ports":{bad}}}"#);
        assert!(
            matches!(parse(&network), Err(SandboxError::InvalidNetworkPolicy(_))),
            "{bad}"
        );
    }
    assert!(parse(r#"{"mode":"deny","allow_local_ports":[1]}"#).is_err());
}

#[cfg(unix)]
#[test]
fn ask_rules_cannot_name_what_no_approval_may_open() {
    let mut policy = SandboxPolicy::default();
    policy
        .env
        .set
        .insert("HOME".into(), "/home/ask-test".into());
    policy.masked_paths.push(PathBuf::from("/srv/masked/key"));
    let mut check = |path: &str, recursive: bool| {
        policy.filesystem_ask = vec![FilesystemAskRule {
            path: PathBuf::from(path),
            access: FilesystemAskAccess::Read,
            recursive,
        }];
        policy.validate()
    };
    for path in [
        "relative",
        "/",
        "/srv/../etc",
        "/etc",
        "/home/ask-test",
        "/home/ask-test/.ssh/id_ed25519",
        "/home/ask-test/.goat2/secret-files/thr_1/0a1b",
        "/home/ask-test/.SSH/id_ed25519",
        "/home/ask-test/.aws",
        "/home/ask-test/.netrc",
        "/home/ask-test/work.npmrc",
        "/home/ask-test/Documents/a/service.macaroon",
        "/home/ask-test/documents/a/SERVICE.MACAROON",
        "/home/ask-test/.goat2/secrets/x",
        "/home/ask-test/.goat2/threads",
        "/home/ask-test/Library/Keychains",
        "/srv/masked/key",
        "/srv/ws/.git/hooks",
        "/srv/ws/.git/config",
        "/srv/ws/.claude",
        "/srv/ws/.claude/settings.json",
        "/home/ask-test/.claude/settings.json",
        "/srv/ws/.git",
        "/srv/ws/.git/info",
        "/srv/ws/.git/worktrees/x",
        "/home/ask-test/.goat2/worktrees/p/w/.cursor/rules",
    ] {
        assert!(check(path, false).is_err(), "{path}");
    }
    assert!(
        check("/srv/masked", true).is_err(),
        "contains a masked path"
    );
    assert!(check("/srv/data", true).is_ok());
    assert!(check("/home/ask-test/.goat2/worktrees/p/w/src", true).is_ok());
    assert!(check("/home/ask-test/Documents/plan.txt", false).is_ok());

    let rule = policy.filesystem_ask[0].clone();
    policy.filesystem_ask = vec![rule; MAX_FILESYSTEM_ASK_RULES + 1];
    assert!(policy.validate().is_err());
}

#[cfg(unix)]
#[test]
fn a_request_is_allowed_asked_or_denied() {
    use crate::{ApprovalDecision, evaluate_filesystem_access};

    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    for name in ["ws/.git/hooks", "asked/sub", "folder", "other"] {
        std::fs::create_dir_all(base.join(name)).unwrap();
    }
    std::fs::write(base.join("asked/sub/file"), "x").unwrap();
    std::os::unix::fs::symlink(base.join("other"), base.join("asked/out")).unwrap();
    let rule = |name: &str, recursive| FilesystemAskRule {
        path: base.join(name),
        access: FilesystemAskAccess::Read,
        recursive,
    };
    let policy = SandboxPolicy {
        write_paths: vec![base.join("ws")],
        filesystem_ask: vec![rule("asked", true), rule("folder", false)],
        ..Default::default()
    };
    let decide =
        |name: &str, access| evaluate_filesystem_access(&policy, &base.join(name), access).unwrap();
    use FilesystemAskAccess::{Read, Write};
    assert_eq!(decide("ws", Write), ApprovalDecision::Allow);
    let ApprovalDecision::Ask { requested_path, .. } = decide("asked/sub/file", Read) else {
        panic!("not asked");
    };
    assert_eq!(
        requested_path,
        base.join("asked/sub/file"),
        "only what was requested"
    );
    for (name, access, why) in [
        ("asked/sub/file", Write, "the rule covers reading only"),
        ("asked/out", Read, "a link out of the rule's folder"),
        ("folder", Read, "a folder needs recursive"),
        ("other", Read, "no rule"),
        ("missing", Read, "nothing there"),
        ("ws/.git/hooks", Write, "never writable"),
    ] {
        assert!(
            matches!(decide(name, access), ApprovalDecision::Deny { .. }),
            "{why}"
        );
    }
}
