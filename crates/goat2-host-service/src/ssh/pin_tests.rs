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
    test_ssh_dir(home.path());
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
    test_ssh_dir(home.path());
    std::fs::write(home.path().join(".ssh/work_ed25519"), "key").unwrap();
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
    test_ssh_dir(home.path());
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
    let runner = ProcessSshRunner {
        home: Some(home.path().to_path_buf()),
        ..ProcessSshRunner::default()
    };
    let out = match runner.ssh(args, PROBE_TIMEOUT).await {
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

/// Windows helpers: accounts and folder ACLs set with icacls, independent of goat2_host_kit::owner_acl.
#[cfg(windows)]
mod win {
    use std::path::{Path, PathBuf};

    pub fn icacls(path: &Path, args: &[&str]) {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?} failed");
    }

    pub fn me() -> String {
        let out = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .rsplit(',')
            .next()
            .unwrap()
            .trim_matches('"')
            .to_owned()
    }

    /// The DACL part of the SDDL, read by PowerShell.
    pub fn dacl(path: &Path) -> String {
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!("(Get-Acl -LiteralPath '{}').Sddl", path.display()))
            .output()
            .unwrap();
        let sddl = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        sddl.split_once("D:")
            .map(|(_, d)| d.to_owned())
            .unwrap_or(sddl)
    }

    pub fn owner_only(path: &Path) -> bool {
        goat2_host_kit::owner_acl::is_owner_only(path).unwrap()
    }

    /// A folder whose entries (inherited by what is made in it) allow this user full control and Everyone Modify.
    pub fn loose(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir(&dir).unwrap();
        icacls(
            &dir,
            &[
                "/inheritance:r",
                "/grant:r",
                &format!("*{}:(OI)(CI)F", me()),
                "/grant",
                "*S-1-1-0:(OI)(CI)M",
            ],
        );
        // Control: a file made there without GOAT is changeable by Everyone.
        std::fs::write(dir.join("control"), "x").unwrap();
        assert!(!owner_only(&dir.join("control")));
        dir
    }

    /// A folder like a Windows profile: this user, SYSTEM and Administrators have full control, inherited.
    pub fn profile(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir(&dir).unwrap();
        icacls(
            &dir,
            &[
                "/inheritance:r",
                "/grant:r",
                &format!("*{}:(OI)(CI)F", me()),
                "/grant",
                "*S-1-5-18:(OI)(CI)F",
                "/grant",
                "*S-1-5-32-544:(OI)(CI)F",
            ],
        );
        dir
    }
}

/// Windows (the 2026-12-05 real-PC failure): GOAT's folders and files are owner-only even when the folder above lets
/// other accounts write (an inheritable Modify for Everyone, set here so the test does not depend on %TEMP%'s own
/// ACL), and OpenSSH for Windows accepts the Include'd conf. In a profile-like home, the person's ~/.ssh and
/// ~/.ssh/config keep their DACLs, and a goat2-hosts folder and pin an older GOAT left there are made owner-only.
#[cfg(windows)]
#[test]
fn windows_pins_are_owner_only_under_a_folder_others_may_write() {
    use win::*;
    let root = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";

    // A fresh home: GOAT creates ~/.ssh, goat2-hosts, the pin, the conf and ~/.ssh/config.
    let home = loose(root.path(), "fresh");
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
            owner_only(&path),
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

    // A profile-like home: the person's own ~/.ssh and config, and the goat2-hosts and pin an older GOAT left.
    let home = profile(root.path(), "existing");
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
    let (config_dacl, ssh_dacl) = (dacl(&config), dacl(&home.join(".ssh")));
    assert!(!owner_only(&hosts));
    assert!(!owner_only(&pin_path(&home, alias)));
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    for path in [
        hosts.clone(),
        pin_path(&home, alias),
        conf_path(&home, alias),
    ] {
        assert!(
            owner_only(&path),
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
    assert_eq!(
        dacl(&home.join(".ssh")),
        ssh_dacl,
        "the person's ~/.ssh keeps its DACL"
    );
}

/// R1 P1-1 (upgrade path), Windows: before any use GOAT's goat2-hosts folder, pin and conf are made owner-only, or the
/// use is refused when another account could have changed them; a pin another account replaced is never accepted.
#[cfg(windows)]
#[test]
fn windows_older_loose_pins_are_refused_or_made_owner_only_before_use() {
    use win::*;
    let root = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    let attacker = CollectedKey {
        algorithm: "ssh-ed25519".into(),
        key_base64: "AAAAC3NzaC1lZDI1NTE5AAAAIA==".into(),
    };
    let refused = |r: Result<CollectedKey, PinError>, why: &str| match r {
        Err(PinError::Conflict(m)) => assert!(m.contains("could have changed"), "{why}: {m}"),
        other => panic!("{why}: expected a refusal, got {other:?}"),
    };
    // GOAT's text for this alias, written once in a home of its own.
    let source = profile(root.path(), "source");
    write_pin(&source, alias, &resolved(), &key()).unwrap();
    let conf_text = std::fs::read_to_string(conf_path(&source, alias)).unwrap();
    let pin_text = |k: &CollectedKey| format!("{alias} {} {}\n", k.algorithm, k.key_base64);

    // 1. goat2-hosts lets Everyone write and its pin and conf inherit that (what an older GOAT left in such a
    // folder); the pin now holds another account's key. Every use is refused and nothing is made owner-only.
    let home = profile(root.path(), "loose-folder");
    std::fs::create_dir(home.join(".ssh")).unwrap();
    let hosts = hosts_dir(&home);
    std::fs::create_dir(&hosts).unwrap();
    icacls(&hosts, &["/grant", "*S-1-1-0:(OI)(CI)M"]);
    std::fs::write(pin_path(&home, alias), pin_text(&attacker)).unwrap();
    std::fs::write(conf_path(&home, alias), &conf_text).unwrap();
    refused(
        verify_managed(&home, alias, &ResolvedSsh::default()),
        "verify",
    );
    assert!(matches!(
        secure_managed(&home, alias),
        Err(PinError::Conflict(_))
    ));
    assert!(matches!(
        write_pin(&home, alias, &resolved(), &attacker),
        Err(PinError::Conflict(_))
    ));
    assert!(!owner_only(&hosts) && !owner_only(&pin_path(&home, alias)));
    // Forget clears it; the folder is then made owner-only and a new approval writes a new pin.
    assert_eq!(forget(&home, alias), Ok(true));
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    assert!(owner_only(&hosts) && owner_only(&pin_path(&home, alias)));
    assert_eq!(pinned_key(&home, alias), Some(key()));

    // 2. In an owner-only goat2-hosts, a pin with an explicit Modify entry for Everyone that now holds another key:
    // refused, and still not owner-only.
    let home = profile(root.path(), "loose-pin");
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    icacls(&pin_path(&home, alias), &["/grant", "*S-1-1-0:M"]);
    std::fs::write(pin_path(&home, alias), pin_text(&attacker)).unwrap();
    refused(
        verify_managed(&home, alias, &ResolvedSsh::default()),
        "replaced pin",
    );
    assert!(!owner_only(&pin_path(&home, alias)));

    // 3. An unchanged conf with an explicit Modify entry for Everyone: using it and publishing the same approval
    // again are both refused (another account could have changed it, and ssh would read it first); after Forget the
    // approval writes an owner-only conf.
    let home = profile(root.path(), "loose-conf");
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    icacls(&conf_path(&home, alias), &["/grant", "*S-1-1-0:M"]);
    refused(
        verify_managed(&home, alias, &ResolvedSsh::default()),
        "loose conf",
    );
    assert!(matches!(
        write_pin(&home, alias, &resolved(), &key()),
        Err(PinError::Conflict(_))
    ));
    assert_eq!(forget(&home, alias), Ok(true));
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    assert!(
        owner_only(&conf_path(&home, alias)),
        "{}",
        dacl(&conf_path(&home, alias))
    );
    assert_eq!(secure_managed(&home, alias), Ok(()));

    // 4. What an older GOAT left in a profile-like ~/.ssh (only this user, SYSTEM and Administrators may change it):
    // made owner-only on first use, and the pin is read.
    let home = profile(root.path(), "old-profile");
    std::fs::create_dir(home.join(".ssh")).unwrap();
    let hosts = hosts_dir(&home);
    std::fs::create_dir(&hosts).unwrap();
    std::fs::write(pin_path(&home, alias), pin_text(&key())).unwrap();
    std::fs::write(conf_path(&home, alias), &conf_text).unwrap();
    assert_eq!(secure_managed(&home, alias), Ok(()));
    for path in [
        hosts.clone(),
        pin_path(&home, alias),
        conf_path(&home, alias),
    ] {
        assert!(
            owner_only(&path),
            "{} is not owner-only: {}",
            path.display(),
            dacl(&path)
        );
    }
    assert_eq!(pinned_key(&home, alias), Some(key()));
}

/// R2 item 2, Windows: the scan of a goat2-hosts folder others may still add to holds every pin and conf it checked
/// (none can be moved or deleted meanwhile), and a file added before the folder is made owner-only is caught when the
/// folder is listed again: the call is refused.
#[cfg(windows)]
#[test]
fn windows_a_change_during_the_scan_is_refused() {
    use win::*;
    let root = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    let home = profile(root.path(), "race");
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    let hosts = hosts_dir(&home);
    // As an older build could leave it: Everyone may add files and folders (an entry its files do not inherit).
    icacls(&hosts, &["/grant", "*S-1-1-0:(WD,AD)"]);
    assert!(!owner_only(&hosts));
    let conf = conf_path(&home, alias);
    let moved = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = moved.clone();
    let conf_in_hook = conf.clone();
    super::windows_acl::SCAN_HOOK.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |dir: &Path| {
            seen.set(Some(
                std::fs::rename(&conf_in_hook, dir.join("moved.txt")).is_ok(),
            ));
            std::fs::write(dir.join("goat2-added-00000000.conf"), "Host *\n").unwrap();
        }));
    });
    let result = secure_all(&home);
    super::windows_acl::SCAN_HOOK.with(|hook| *hook.borrow_mut() = None);
    assert_eq!(
        moved.get(),
        Some(false),
        "a held conf cannot be moved during the scan"
    );
    assert!(conf.exists());
    match result {
        Err(PinError::Conflict(m)) => assert!(m.contains("changed while GOAT checked it"), "{m}"),
        other => panic!("a file added during the scan must be refused, got {other:?}"),
    }
}

/// R1 P1-2 (parent swap), Windows: an existing ~/.ssh that another account may change is refused for every write and
/// use (that account could rename goat2-hosts and put its own in place), and GOAT leaves its permissions alone.
#[cfg(windows)]
#[test]
fn windows_a_ssh_folder_other_accounts_may_change_is_refused() {
    use win::*;
    let root = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    let refused = |r: Result<(), PinError>, why: &str| match r {
        Err(PinError::Conflict(m)) => {
            assert!(
                m.contains("Another account on this PC (S-1-1-0) can change"),
                "{why}: {m}"
            );
            assert!(m.contains(".ssh"), "{why}: {m}");
        }
        other => panic!("{why}: expected a refusal, got {other:?}"),
    };
    // A loose ~/.ssh before GOAT writes anything: no folder or file is written.
    let home = profile(root.path(), "before");
    let ssh = loose(&home, ".ssh");
    let ssh_dacl = dacl(&ssh);
    refused(
        write_pin(&home, alias, &resolved(), &key()).map(drop),
        "write",
    );
    assert!(!hosts_dir(&home).exists());
    // The lock guards no content: Forget, which takes it, keeps working.
    drop(PinLock::acquire(&home).unwrap());
    assert_eq!(forget(&home, alias), Ok(false));
    assert_eq!(
        dacl(&ssh),
        ssh_dacl,
        "GOAT leaves the person's ~/.ssh alone"
    );

    // ~/.ssh loosened after GOAT pinned a host, then goat2-hosts replaced by another account's folder holding its own
    // key (a rename it may do in such a ~/.ssh): every use is refused, and nothing in it is made owner-only.
    let home = profile(root.path(), "after");
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    let ssh = home.join(".ssh");
    icacls(&ssh, &["/grant", "*S-1-1-0:(OI)(CI)M"]);
    refused(secure_managed(&home, alias), "loosened");
    refused(
        verify_managed(&home, alias, &ResolvedSsh::default()).map(drop),
        "verify",
    );
    std::fs::rename(hosts_dir(&home), ssh.join("moved")).unwrap();
    std::fs::create_dir(hosts_dir(&home)).unwrap();
    let forged = format!("{alias} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA==\n");
    std::fs::write(pin_path(&home, alias), forged).unwrap();
    std::fs::copy(
        ssh.join("moved").join(format!("{alias}.conf")),
        conf_path(&home, alias),
    )
    .unwrap();
    refused(secure_managed(&home, alias), "replaced folder");
    refused(
        verify_managed(&home, alias, &ResolvedSsh::default()).map(drop),
        "verify replaced",
    );
    assert!(!owner_only(&hosts_dir(&home)) && !owner_only(&pin_path(&home, alias)));
}

/// R1 of the stack review, Windows: names match without regard to case, so a pin another account may change saved
/// as <alias>.KNOWN_HOSTS (the file GOAT opens as <alias>.known_hosts) is checked like any other entry: refused, and
/// its key is never trusted.
#[cfg(windows)]
#[test]
fn windows_a_pin_under_another_case_is_checked_too() {
    use win::*;
    let root = tempfile::tempdir().unwrap();
    let alias = "goat2-10-0-0-5-1a2b3c4d";
    let home = profile(root.path(), "case");
    write_pin(&home, alias, &resolved(), &key()).unwrap();
    let hosts = hosts_dir(&home);
    // An older loose folder: Everyone may change it (this entry is not inherited by the files already in it).
    icacls(&hosts, &["/grant", "*S-1-1-0:M"]);
    // Another account replaced the pin under another case, with its own key, and may still change it.
    std::fs::remove_file(pin_path(&home, alias)).unwrap();
    let upper = hosts.join(format!("{alias}.KNOWN_HOSTS"));
    std::fs::write(
        &upper,
        format!("{alias} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA==\n"),
    )
    .unwrap();
    icacls(&upper, &["/grant", "*S-1-1-0:M"]);
    assert!(
        pin_path(&home, alias).exists(),
        "the same file under GOAT's name"
    );
    match secure_all(&home) {
        Err(PinError::Conflict(m)) => assert!(m.contains("could have changed"), "{m}"),
        other => panic!("a foreign-writable pin under another case must be refused, got {other:?}"),
    }
    match verify_managed(&home, alias, &ResolvedSsh::default()) {
        Err(PinError::Conflict(m)) => assert!(m.contains("could have changed"), "{m}"),
        other => panic!("its key must never be trusted, got {other:?}"),
    }
    assert!(!owner_only(&upper), "left as it was");
}

/// Windows: the check before every ssh looks at the profile folder Windows OpenSSH reads, never HOME or USERPROFILE
/// (delta review of e15c2e5495c5, P1: with HOME set elsewhere, e.g. by Git Bash, it checked another tree than the
/// one ssh reads). Runs this test binary again as a child with HOME and USERPROFILE pointing at other folders.
#[cfg(windows)]
#[test]
fn windows_the_ssh_preflight_uses_the_profile_never_home() {
    const CHILD: &str = "GOAT2_TEST_SSH_PREFLIGHT_HOME_OUT";
    if let Some(out) = std::env::var_os(CHILD) {
        let resolved = match preflight_home(None) {
            Ok(p) => p.display().to_string(),
            Err(e) => format!("ERR {e}"),
        };
        std::fs::write(out, resolved).unwrap();
        return;
    }
    // This test's own environment is the runner's, untouched: the real profile folder.
    let profile = PathBuf::from(std::env::var_os("USERPROFILE").expect("USERPROFILE"));
    let elsewhere = tempfile::tempdir().unwrap();
    let home = elsewhere.path().join("home");
    let user_profile = elsewhere.path().join("userprofile");
    std::fs::create_dir_all(home.join(".ssh").join("goat2-hosts")).unwrap();
    std::fs::create_dir_all(&user_profile).unwrap();
    let out = elsewhere.path().join("resolved.txt");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ssh::pin::tests::windows_the_ssh_preflight_uses_the_profile_never_home",
            "--test-threads=1",
        ])
        .env("HOME", &home)
        .env("USERPROFILE", &user_profile)
        .env(CHILD, &out)
        .status()
        .unwrap();
    assert!(status.success());
    let resolved = std::fs::read_to_string(&out).expect("the child wrote its choice");
    assert!(
        resolved.eq_ignore_ascii_case(&profile.display().to_string()),
        "the preflight checks {resolved}; Windows OpenSSH reads {} (HOME was {})",
        profile.display(),
        home.display()
    );
}

/// `ssh -G` lists every OpenSSH default identity when the person configured none. Written into the alias conf
/// they become user-provided keys, and OpenSSH logs "no such identity" for each missing one on every connection
/// (that line then led the installer's error). Only a key that exists, or whose .pub or -cert.pub does (an
/// agent-held key), is written; a path ssh expands itself is kept as written.
#[test]
fn the_conf_names_only_identities_that_exist() {
    let home = tempfile::tempdir().unwrap();
    test_ssh_dir(home.path());
    std::fs::write(home.path().join(".ssh/id_ed25519"), "key").unwrap();
    std::fs::write(home.path().join(".ssh/agent_held.pub"), "pub").unwrap();
    std::fs::write(home.path().join(".ssh/certified-cert.pub"), "cert").unwrap();
    let absolute = home.path().join(".ssh/absolute_key");
    std::fs::write(&absolute, "key").unwrap();
    let absolute = absolute.to_string_lossy().into_owned();
    let mut identity_files: Vec<String> = [
        "~/.ssh/id_rsa",
        "~/.ssh/id_ecdsa",
        "~/.ssh/id_ecdsa_sk",
        "~/.ssh/id_ed25519",
        "~/.ssh/id_ed25519_sk",
        "~/.ssh/id_mldsa44_ed25519",
        "~/.ssh/agent_held",
        "~/.ssh/certified",
        "%d/.ssh/tokened",
        "${KEYS}/env_key",
    ]
    .map(str::to_owned)
    .to_vec();
    identity_files.push(absolute.clone());
    identity_files.push(
        home.path()
            .join(".ssh/absent")
            .to_string_lossy()
            .into_owned(),
    );
    let with_defaults = ResolvedSsh {
        identity_files,
        ..resolved()
    };
    let conf = conf_text(home.path(), "goat2-devbox-1a2b3c4d", &with_defaults, &key());
    let written: Vec<&str> = conf
        .lines()
        .filter_map(|l| l.strip_prefix("  IdentityFile "))
        .collect();
    assert_eq!(
        written,
        [
            "~/.ssh/id_ed25519",
            "~/.ssh/agent_held",
            "~/.ssh/certified",
            "%d/.ssh/tokened",
            "${KEYS}/env_key",
            quote(&absolute).as_str(),
        ],
        "{conf}"
    );
}

/// With none of the defaults on disk the conf names no identity, so ssh uses its own defaults without a word.
#[test]
fn missing_default_identities_leave_no_identity_line() {
    let home = tempfile::tempdir().unwrap();
    test_ssh_dir(home.path());
    let only_defaults = ResolvedSsh {
        identity_files: vec!["~/.ssh/id_rsa".into(), "~/.ssh/id_ed25519".into()],
        identities_only: true,
        ..resolved()
    };
    let conf = conf_text(home.path(), "goat2-devbox-1a2b3c4d", &only_defaults, &key());
    assert!(!conf.contains("IdentityFile"), "{conf}");
    assert!(conf.contains("  IdentitiesOnly yes\n"), "{conf}");
}

/// When no listed key is on disk, ssh would fall back to its defaults: a default key the person did not list must
/// not be offered in its place (with IdentitiesOnly the old conf failed closed), so the lines stay.
#[test]
fn a_missing_explicit_identity_is_never_swapped_for_a_default_key() {
    let home = tempfile::tempdir().unwrap();
    test_ssh_dir(home.path());
    std::fs::write(home.path().join(".ssh/id_ed25519"), "key").unwrap();
    for listed in [
        vec!["~/.ssh/work".to_owned()],
        vec!["~/.ssh/id_rsa".to_owned(), "~/.ssh/id_ecdsa".to_owned()],
    ] {
        let explicit = ResolvedSsh {
            identity_files: listed.clone(),
            identities_only: true,
            ..resolved()
        };
        let conf = conf_text(home.path(), "goat2-devbox-1a2b3c4d", &explicit, &key());
        let written: Vec<&str> = conf
            .lines()
            .filter_map(|l| l.strip_prefix("  IdentityFile "))
            .collect();
        assert_eq!(written, listed, "{conf}");
    }
}
