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
    // The platform's null device: ssh on Windows reads NUL as "no known hosts".
    let global = if cfg!(windows) {
        "  GlobalKnownHostsFile NUL"
    } else {
        "  GlobalKnownHostsFile /dev/null"
    };
    for line in [
        "Host goat2-10-0-0-5-1a2b3c4d",
        "  HostName 10.0.0.5",
        "  Port 2222",
        "  User jun",
        "  ProxyJump bastion",
        "  HostKeyAlias goat2-10-0-0-5-1a2b3c4d",
        global,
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
        global_known_hosts_files: vec![super::super::host_key::NULL_FILE.into()],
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
    if std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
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
    let out = std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
        .arg("-F")
        .arg(&probe_config)
        .args(["-G", "--", alias])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ssh -G failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let effective = super::super::config_hosts::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(check_effective(home.path(), alias, &effective), Ok(()));
    assert_eq!(effective.hostname, "10.0.0.5");
    assert_eq!(effective.port, 2222);
    assert_eq!(effective.proxy_jump.as_deref(), Some("bastion"));
    assert_eq!(effective.known_hosts_name(), alias);
}

#[test]
fn a_configured_identity_is_kept_without_forcing_identities_only() {
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-devbox-1a2b3c4d";
    let with_identity = ResolvedSsh {
        identity_files: vec!["~/.ssh/work_ed25519".into()],
        ..resolved()
    };
    write_pin(home.path(), alias, &with_identity, &key()).unwrap();
    let conf =
        std::fs::read_to_string(hosts_dir(home.path()).join(format!("{alias}.conf"))).unwrap();
    assert!(
        conf.lines()
            .any(|l| l == "  IdentityFile ~/.ssh/work_ed25519"),
        "{conf}"
    );
    assert!(!conf.contains("IdentitiesOnly"));
}

#[test]
fn rollback_undoes_only_what_this_write_made() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
    std::fs::write(home.path().join(".ssh/config"), "Host other\n").unwrap();
    let a = "goat2-a-00000001";
    let b = "goat2-b-00000002";
    let txn_a = write_pin(home.path(), a, &resolved(), &key()).unwrap();
    // A second host pinned after it (its Include is already there).
    let txn_b = write_pin(home.path(), b, &resolved(), &key()).unwrap();
    rollback(&txn_b);
    assert_eq!(pinned_key(home.path(), b), None);
    assert_eq!(pinned_key(home.path(), a), Some(key()), "a's pin stays");
    assert!(
        std::fs::read_to_string(home.path().join(".ssh/config"))
            .unwrap()
            .contains(INCLUDE_LINE),
        "a still needs the Include"
    );
    rollback(&txn_a);
    assert_eq!(pinned_key(home.path(), a), None);
    assert_eq!(
        std::fs::read_to_string(home.path().join(".ssh/config")).unwrap(),
        "Host other\n"
    );

    // A pin that existed before is never removed by a failed re-approval.
    write_pin(home.path(), a, &resolved(), &key()).unwrap();
    let again = write_pin(home.path(), a, &resolved(), &key()).unwrap();
    rollback(&again);
    assert_eq!(pinned_key(home.path(), a), Some(key()));
}

#[test]
fn a_managed_alias_is_refused_when_the_config_moves_it_or_its_files_are_wrong() {
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    let pin = hosts_dir(home.path()).join(format!("{alias}.known_hosts"));
    let effective = ResolvedSsh {
        host_key_alias: Some(alias.into()),
        user_known_hosts_files: vec![pin.to_string_lossy().into_owned()],
        global_known_hosts_files: vec![super::super::host_key::NULL_FILE.into()],
        strict_host_key_checking: "true".into(),
        update_host_keys: "false".into(),
        ..resolved()
    };
    assert_eq!(verify_managed(home.path(), alias, &effective), Ok(key()));
    // An earlier stanza sends the alias to another, already trusted host.
    let moved = ResolvedSsh {
        hostname: "198.51.100.9".into(),
        ..effective.clone()
    };
    assert!(matches!(
        verify_managed(home.path(), alias, &moved),
        Err(PinError::Conflict(_))
    ));
    let rerouted = ResolvedSsh {
        proxy_jump: None,
        ..effective.clone()
    };
    assert!(matches!(
        verify_managed(home.path(), alias, &rerouted),
        Err(PinError::Conflict(_))
    ));
    // A pin file with two keys is not a pin.
    std::fs::write(
        &pin,
        format!("{alias} ssh-ed25519 {KEY}\n{alias} ssh-ed25519 {KEY}\n"),
    )
    .unwrap();
    assert!(verify_managed(home.path(), alias, &effective).is_err());
    #[cfg(unix)]
    {
        std::fs::remove_file(&pin).unwrap();
        let elsewhere = home.path().join("other_known_hosts");
        std::fs::write(&elsewhere, format!("{alias} ssh-ed25519 {KEY}\n")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &pin).unwrap();
        assert!(
            verify_managed(home.path(), alias, &effective).is_err(),
            "a linked pin is refused"
        );
    }
}

/// With a stanza placed before GOAT's Include, real OpenSSH resolves the alias elsewhere; GOAT refuses to use it.
#[test]
fn real_openssh_override_before_the_include_is_refused() {
    if std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    let probe_config = home.path().join("probe_config");
    std::fs::write(
        &probe_config,
        format!(
            "Host {alias}\n  HostName 198.51.100.9\nInclude {}/*.conf\n",
            hosts_dir(home.path()).display()
        ),
    )
    .unwrap();
    let pin = super::super::host_key::pin_options(
        alias,
        &hosts_dir(home.path()).join(format!("{alias}.known_hosts")),
        "ssh-ed25519",
    );
    let out = std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
        .arg("-F")
        .arg(&probe_config)
        .arg("-G")
        .args(&pin)
        .args(["--", alias])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ssh -G failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let effective = super::super::config_hosts::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(effective.hostname, "198.51.100.9");
    assert!(matches!(
        verify_managed(home.path(), alias, &effective),
        Err(PinError::Conflict(_))
    ));
}

/// The pin lock is an OS file lock: a second holder (another GOAT process opens its own file) waits (review R2 P1).
#[test]
fn the_pin_lock_shuts_out_a_second_holder_until_released() {
    let home = tempfile::tempdir().unwrap();
    let first = PinLock::acquire(home.path()).unwrap();
    assert!(PinLock::try_acquire(home.path()).unwrap().is_none(), "held");
    drop(first);
    assert!(lock_comes_free(home.path()), "free again");
}

/// Another process holding the lock (here: a child that takes it with flock) blocks GOAT's writer until it lets go.
#[cfg(unix)]
#[test]
fn another_process_holding_the_pin_lock_blocks_this_one() {
    if std::process::Command::new("python3")
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    drop(PinLock::acquire(home.path()).unwrap());
    let lock = hosts_dir(home.path()).join(".lock");
    let ready = home.path().join("ready");
    let release = home.path().join("release");
    let script = format!(
        "import fcntl,os,time\nf=open({lock:?},'r+')\nfcntl.flock(f,fcntl.LOCK_EX)\nopen({ready:?},'w').close()\nwhile not os.path.exists({release:?}): time.sleep(0.01)\n",
        lock = lock.display().to_string(),
        ready = ready.display().to_string(),
        release = release.display().to_string(),
    );
    let mut child = std::process::Command::new("python3")
        .args(["-c", &script])
        .spawn()
        .unwrap();
    // Bounded wait for the child to prove it holds the lock before checking contention.
    let started = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "child never took the lock"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        PinLock::try_acquire(home.path()).unwrap().is_none(),
        "the other process holds it"
    );
    std::fs::write(&release, "").unwrap();
    child.wait().unwrap();
    assert!(lock_comes_free(home.path()));
}

#[test]
fn the_conf_and_its_check_use_this_platforms_null_file() {
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-devbox-1a2b3c4d";
    let conf = conf_text(home.path(), alias, &resolved(), &key());
    assert!(conf.contains(&format!(
        "  GlobalKnownHostsFile {}\n",
        super::super::host_key::NULL_FILE
    )));
    let pin = hosts_dir(home.path()).join(format!("{alias}.known_hosts"));
    let effective = ResolvedSsh {
        host_key_alias: Some(alias.into()),
        user_known_hosts_files: vec![pin.to_string_lossy().into_owned()],
        global_known_hosts_files: vec![super::super::host_key::NULL_FILE.into()],
        strict_host_key_checking: "true".into(),
        update_host_keys: "false".into(),
        ..resolved()
    };
    assert_eq!(check_effective(home.path(), alias, &effective), Ok(()));
}

/// Whether the pin lock comes free within 10 s: a child another test spawns meanwhile can hold an inherited
/// descriptor for the moment between its fork and exec.
fn lock_comes_free(home: &Path) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(10) {
        if PinLock::try_acquire(home).unwrap().is_some() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

/// Many writers (threads with their own lock files, as separate GOAT processes would be) publish different keys for one
/// alias at once: exactly one wins, the pin holds that key whole, every other writer is refused (review R2 P1).
#[test]
fn concurrent_publishers_of_one_alias_leave_exactly_one_whole_pin() {
    use base64::Engine as _;
    const WRITERS: usize = 8;
    for round in 0..20u8 {
        let home = tempfile::tempdir().unwrap();
        let alias = "goat2-devbox-1a2b3c4d";
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(WRITERS));
        let handles: Vec<_> = (0..WRITERS)
            .map(|i| {
                let home = home.path().to_path_buf();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut blob = vec![0u8, 0, 0, 11];
                    blob.extend_from_slice(b"ssh-ed25519");
                    blob.extend_from_slice(&[0, 0, 0, 32]);
                    blob.extend_from_slice(&[round.wrapping_add(i as u8); 32]);
                    let key = CollectedKey {
                        algorithm: "ssh-ed25519".into(),
                        key_base64: base64::engine::general_purpose::STANDARD.encode(&blob),
                    };
                    barrier.wait();
                    let won =
                        publish_pin(&home, alias, &resolved(), &key).map(|(lock, _txn)| drop(lock));
                    (key, won)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let winners: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
        assert_eq!(
            winners.len(),
            1,
            "round {round}: {} writers published a pin",
            winners.len()
        );
        for (_, r) in results.iter().filter(|(_, r)| r.is_err()) {
            assert_eq!(r, &Err(PinError::KeyChanged), "round {round}");
        }
        assert_eq!(
            pinned_key(home.path(), alias),
            Some(winners[0].0.clone()),
            "round {round}: pin is the winner's"
        );
        let config = std::fs::read_to_string(home.path().join(".ssh/config")).unwrap();
        assert_eq!(
            config.matches(INCLUDE_LINE).count(),
            1,
            "round {round}: one Include"
        );
    }
}

/// A reader that checks a GOAT alias while another writer publishes it sees either no usable pin (and refuses) or the
/// whole published key, never a torn pin, another key or a pass without its settings (coordinator P2 (a)).
#[test]
fn reads_during_a_publish_refuse_or_see_the_whole_pin() {
    for _round in 0..20 {
        let home = tempfile::tempdir().unwrap();
        let alias = "goat2-10-0-0-5-1a2b3c4d";
        let pin = hosts_dir(home.path()).join(format!("{alias}.known_hosts"));
        let effective = ResolvedSsh {
            host_key_alias: Some(alias.into()),
            user_known_hosts_files: vec![pin.to_string_lossy().into_owned()],
            global_known_hosts_files: vec![super::super::host_key::NULL_FILE.into()],
            strict_host_key_checking: "true".into(),
            update_host_keys: "false".into(),
            ..resolved()
        };
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let home = home.path().to_path_buf();
            let done = done.clone();
            let effective = effective.clone();
            std::thread::spawn(move || {
                let mut seen = Vec::new();
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    seen.push((
                        pinned_key(&home, alias),
                        verify_managed(&home, alias, &effective),
                    ));
                }
                seen
            })
        };
        let (lock, _txn) = publish_pin(home.path(), alias, &resolved(), &key()).unwrap();
        drop(lock);
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        for (read, verified) in reader.join().unwrap() {
            assert!(
                read.is_none() || read == Some(key()),
                "torn or foreign pin: {read:?}"
            );
            match verified {
                Ok(k) => assert_eq!(k, key()),
                Err(PinError::Conflict(_)) => {}
                Err(other) => {
                    panic!("a read during publish must refuse as a conflict, not {other:?}")
                }
            }
        }
        assert_eq!(verify_managed(home.path(), alias, &effective), Ok(key()));
    }
}

/// GOAT's own ssh runner (the program it starts and the arguments it passes) resolves a written pin through real
/// OpenSSH, and the result passes the check. On Windows that must hold whatever ssh comes first on PATH: Git for
/// Windows' MSYS ssh misreads GOAT's quoted Windows paths ("invalid quotes") and its absolute Include paths.
#[tokio::test]
async fn goats_ssh_runner_resolves_the_pin_options_with_real_openssh() {
    use super::super::host_key::{PROBE_TIMEOUT, ProcessSshRunner, SshRunner as _, pin_options};
    let home = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    write_pin(home.path(), alias, &resolved(), &key()).unwrap();
    let probe_config = home.path().join("probe_config");
    std::fs::write(
        &probe_config,
        format!("Include {}/*.conf\n", hosts_dir(home.path()).display()),
    )
    .unwrap();
    let mut args = vec![
        "-F".to_owned(),
        probe_config.to_string_lossy().into_owned(),
        "-G".to_owned(),
    ];
    args.extend(pin_options(
        alias,
        &pin_path(home.path(), alias),
        "ssh-ed25519",
    ));
    args.extend(["--".to_owned(), alias.to_owned()]);
    let out = match ProcessSshRunner::default().ssh(args, PROBE_TIMEOUT).await {
        Ok(out) => out,
        Err(e) => {
            eprintln!("no ssh to start ({e}); skipped");
            return;
        }
    };
    assert_eq!(out.exit_code, 0, "ssh -G failed: {}", out.stderr);
    let effective = super::super::config_hosts::parse_ssh_g(&out.stdout);
    assert_eq!(verify_managed(home.path(), alias, &effective), Ok(key()));
}

/// Windows (the 2026-12-05 real-PC failure): GOAT's folders and files are owner-only even when the folder above lets
/// other accounts write (an inheritable Modify for Everyone, set here so the test does not depend on %TEMP%'s own
/// ACL), and OpenSSH for Windows accepts the Include'd conf. An existing ~/.ssh/config keeps its own DACL, and an
/// older loose goat2-hosts folder and pin are made owner-only.
#[cfg(windows)]
#[test]
fn windows_pins_are_owner_only_under_a_folder_others_may_write() {
    use goat2_host_kit::owner_acl::is_owner_only;
    let icacls = |path: &Path, args: &[&str]| {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?} failed");
    };
    let whoami = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    let me = String::from_utf8_lossy(&whoami.stdout)
        .trim()
        .rsplit(',')
        .next()
        .unwrap()
        .trim_matches('"')
        .to_owned();
    let dacl = |path: &Path| -> String {
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!("(Get-Acl -LiteralPath '{}').Sddl", path.display()))
            .output()
            .unwrap();
        let sddl = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        sddl.split_once("D:")
            .map(|(_, d)| d.to_owned())
            .unwrap_or(sddl)
    };
    let root = tempfile::tempdir().unwrap();
    let loose = |name: &str| {
        let dir = root.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        icacls(
            &dir,
            &[
                "/inheritance:r",
                "/grant:r",
                &format!("*{me}:(OI)(CI)F"),
                "/grant",
                "*S-1-1-0:(OI)(CI)M",
            ],
        );
        // Control: a file made there without GOAT is writable by Everyone.
        std::fs::write(dir.join("control"), "x").unwrap();
        assert!(!is_owner_only(&dir.join("control")).unwrap());
        dir
    };
    let alias = "goat2-10-0-0-5-1a2b3c4d";

    // A fresh home: GOAT creates ~/.ssh, goat2-hosts, the pin, the conf and ~/.ssh/config.
    let home = loose("fresh");
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    let hosts = hosts_dir(&home);
    for path in [
        home.join(".ssh"),
        hosts.clone(),
        pin_path(&home, alias),
        conf_path(&home, alias),
        home.join(".ssh").join("config"),
    ] {
        assert!(
            is_owner_only(&path).unwrap(),
            "{} is not owner-only: {}",
            path.display(),
            dacl(&path)
        );
    }
    let probe_config = home.join("probe_config");
    std::fs::write(
        &probe_config,
        format!("Include {}/*.conf\n", hosts.display()),
    )
    .unwrap();
    let out = std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
        .arg("-F")
        .arg(&probe_config)
        .args(["-G", "--", alias])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ssh -G failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let effective = super::super::config_hosts::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(check_effective(&home, alias, &effective), Ok(()));

    // The person's own ~/.ssh and config, and a loose goat2-hosts and pin left by an older GOAT.
    let home = loose("existing");
    let hosts = hosts_dir(&home);
    std::fs::create_dir_all(&hosts).unwrap();
    std::fs::write(
        pin_path(&home, alias),
        format!("{alias} {} {}\n", key().algorithm, key().key_base64),
    )
    .unwrap();
    let config = home.join(".ssh").join("config");
    std::fs::write(&config, "Host other\n  HostName o\n").unwrap();
    icacls(&config, &["/grant", "*S-1-5-32-545:(R)"]);
    let config_dacl = dacl(&config);
    assert!(!is_owner_only(&hosts).unwrap());
    assert!(!is_owner_only(&pin_path(&home, alias)).unwrap());
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    for path in [
        hosts.clone(),
        pin_path(&home, alias),
        conf_path(&home, alias),
    ] {
        assert!(
            is_owner_only(&path).unwrap(),
            "{} is not owner-only: {}",
            path.display(),
            dacl(&path)
        );
    }
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(
        text.starts_with("# Added by GOAT") && text.ends_with("Host other\n  HostName o\n"),
        "{text}"
    );
    assert_eq!(
        dacl(&config),
        config_dacl,
        "the person's config keeps its DACL"
    );
    assert!(
        !is_owner_only(&home.join(".ssh")).unwrap(),
        "the person's ~/.ssh is left as it was"
    );
}
