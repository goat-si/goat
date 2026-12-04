use super::*;

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

fn key() -> CollectedKey {
    CollectedKey {
        algorithm: "ssh-ed25519".into(),
        key_base64: KEY.into(),
    }
}

fn resolved() -> ResolvedSsh {
    ResolvedSsh {
        hostname: "10.0.0.5".into(),
        port: 2222,
        user: "jun".into(),
        proxy_jump: Some("bastion".into()),
        ..ResolvedSsh::default()
    }
}

fn dest(s: &str) -> SshDestination {
    super::super::destination::parse_ssh_destination(s, None, None).unwrap()
}

#[test]
fn managed_aliases_are_stable_short_and_distinct_per_user_and_port() {
    let a = managed_alias(&dest("jun@devbox.example.com:2222"));
    assert!(a.starts_with("goat2-devbox-example-com-"), "{a}");
    assert_eq!(a.len(), "goat2-devbox-example-com-".len() + 8);
    assert_eq!(a, managed_alias(&dest("jun@devbox.example.com:2222")));
    assert_ne!(a, managed_alias(&dest("jun@devbox.example.com")));
    assert_ne!(a, managed_alias(&dest("ops@devbox.example.com:2222")));
    assert!(managed_alias(&dest("[fe80::1]")).starts_with("goat2-fe80--1-"));
}

#[test]
fn writes_a_private_pin_conf_and_one_include_first_in_config() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
    std::fs::write(
        home.path().join(".ssh/config"),
        "Host other\n  HostName o\n",
    )
    .unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    // A second identical write keeps one Include and the same pin.
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    let config = std::fs::read_to_string(home.path().join(".ssh/config")).unwrap();
    assert_eq!(config.matches(INCLUDE_LINE).count(), 1);
    assert!(config.find(INCLUDE_LINE).unwrap() < config.find("Host other").unwrap());
    let pin = std::fs::read_to_string(hosts_dir(home.path()).join(format!("{alias}.known_hosts")))
        .unwrap();
    assert_eq!(pin, format!("{alias} ssh-ed25519 {KEY}\n"));
    let conf =
        std::fs::read_to_string(hosts_dir(home.path()).join(format!("{alias}.conf"))).unwrap();
    for line in [
        "Host goat2-10-0-0-5-1a2b3c4d",
        "  HostName 10.0.0.5",
        "  Port 2222",
        "  User jun",
        "  ProxyJump bastion",
        "  HostKeyAlias goat2-10-0-0-5-1a2b3c4d",
        "  GlobalKnownHostsFile /dev/null",
        "  StrictHostKeyChecking yes",
        "  UpdateHostKeys no",
        "  HostKeyAlgorithms ssh-ed25519",
    ] {
        assert!(
            conf.lines().any(|l| l == line),
            "missing {line:?} in\n{conf}"
        );
    }
    assert!(
        !conf.contains("IdentityFile"),
        "no identity unless the config pinned one"
    );
    assert_eq!(pinned_key(home.path(), alias), Some(key()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for f in [format!("{alias}.known_hosts"), format!("{alias}.conf")] {
            let mode = std::fs::metadata(hosts_dir(home.path()).join(f))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}

#[test]
fn never_replaces_a_pinned_key_or_writes_over_a_users_alias_or_a_link() {
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-devbox-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    let other = CollectedKey {
        algorithm: "ssh-ed25519".into(),
        key_base64: "AAAAC3NzaC1lZDI1NTE5AAAAIA==".into(),
    };
    assert_eq!(
        write_pin(home.path(), alias, &resolved(), &other),
        Err(PinError::KeyChanged)
    );
    assert_eq!(pinned_key(home.path(), alias), Some(key()));

    std::fs::write(home.path().join(".ssh/extra"), "Host goat2-mine-00000000\n").unwrap();
    let config = std::fs::read_to_string(home.path().join(".ssh/config")).unwrap();
    std::fs::write(
        home.path().join(".ssh/config"),
        format!("{config}Include extra\n"),
    )
    .unwrap();
    assert!(matches!(
        write_pin(home.path(), "goat2-mine-00000000", &resolved(), &key()),
        Err(PinError::Conflict(_))
    ));
    assert!(matches!(
        write_pin(home.path(), "devbox", &resolved(), &key()),
        Err(PinError::Conflict(_))
    ));
    assert!(matches!(
        write_pin(home.path(), "goat2-pen-mini", &resolved(), &key()),
        Err(PinError::Conflict(_))
    ));

    #[cfg(unix)]
    {
        let linked = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(linked.path().join(".ssh")).unwrap();
        let target = linked.path().join("dotfiles-config");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, linked.path().join(".ssh/config")).unwrap();
        assert!(matches!(
            write_pin(linked.path(), alias, &resolved(), &key()),
            Err(PinError::Conflict(_))
        ));
    }
}

#[test]
fn the_effective_settings_must_be_the_pin() {
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-devbox-1a2b3c4d";
    let pin = hosts_dir(home.path()).join(format!("{alias}.known_hosts"));
    let good = ResolvedSsh {
        host_key_alias: Some(alias.into()),
        user_known_hosts_files: vec![pin.to_string_lossy().into_owned()],
        global_known_hosts_files: vec!["/dev/null".into()],
        strict_host_key_checking: "true".into(),
        update_host_keys: "false".into(),
        ..resolved()
    };
    assert_eq!(check_effective(home.path(), alias, &good), Ok(()));
    let overridden = ResolvedSsh {
        strict_host_key_checking: "false".into(),
        ..good.clone()
    };
    assert!(check_effective(home.path(), alias, &overridden).is_err());
    let other_file = ResolvedSsh {
        user_known_hosts_files: vec!["/home/x/.ssh/known_hosts".into()],
        ..good
    };
    assert!(check_effective(home.path(), alias, &other_file).is_err());
}

#[test]
fn forget_removes_only_goats_own_files() {
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-devbox-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    assert_eq!(forget(home.path(), alias), Ok(true));
    assert_eq!(forget(home.path(), alias), Ok(false));
    assert_eq!(pinned_key(home.path(), alias), None);
    assert_eq!(forget(home.path(), "devbox"), Ok(false));
    assert_eq!(forget(home.path(), "goat2-../../x"), Ok(false));
}

/// The conf GOAT writes is what the real OpenSSH resolves (`ssh -F <file> -G`, no network).
#[test]
fn real_openssh_resolves_the_written_pin() {
    if std::process::Command::new("ssh")
        .arg("-V")
        .output()
        .is_err()
    {
        eprintln!("no ssh on PATH; skipped");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    let probe_config = home.path().join("probe_config");
    std::fs::write(
        &probe_config,
        format!("Include {}/*.conf\n", hosts_dir(home.path()).display()),
    )
    .unwrap();
    let out = std::process::Command::new("ssh")
        .arg("-F")
        .arg(&probe_config)
        .args(["-G", "--", alias])
        .output()
        .unwrap();
    assert!(out.status.success(), "ssh -G failed");
    let effective = super::super::config_hosts::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(check_effective(home.path(), alias, &effective), Ok(()));
    assert_eq!(effective.hostname, "10.0.0.5");
    assert_eq!(effective.port, 2222);
    assert_eq!(effective.proxy_jump.as_deref(), Some("bastion"));
    assert_eq!(effective.known_hosts_name(), alias);
}
