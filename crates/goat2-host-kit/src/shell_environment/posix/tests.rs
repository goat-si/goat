use super::*;
fn wait_ready(path: &std::path::Path) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "fake shell did not start",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[test]
fn stuck_account_is_bounded_and_cached_for_home_and_hydration() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let cache = AccountCache(std::sync::OnceLock::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_worker = Arc::clone(&calls);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let before = Instant::now();
    let restored = restored_home(None, || {
        cache.get(Duration::from_millis(200), move || {
            calls_worker.fetch_add(1, Ordering::SeqCst);
            ready_tx.send(()).unwrap();
            let _ = release_rx.recv();
            (Some("/unexpected".into()), Some("/unexpected-shell".into()))
        })
    });
    ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(restored, None);
    let path = std::env::var_os("PATH");
    let home = std::env::var_os("HOME");
    hydrate_with(|| cache.get(Duration::from_secs(2), || panic!("cached lookup repeated")));
    assert_eq!(std::env::var_os("PATH"), path);
    assert_eq!(std::env::var_os("HOME"), home);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(before.elapsed() < Duration::from_secs(10));
    release_tx.send(()).unwrap();
}

#[test]
fn exhausted_startup_budget_refuses_a_new_probe() {
    let result = run(
        "/bin/sh",
        &["-c", "exit 0"],
        Duration::from_secs(5),
        Instant::now(),
        Start::Plain,
    );
    assert!(result.unwrap_err().cleanup_failed);
}

#[test]
fn captures_chatter_and_shell_syntax() {
    let values = parse("hello\n__GOAT_ENV_PATH_START__\n/a:/b\n__GOAT_ENV_PATH_END__\nbye");
    assert_eq!(values.get("PATH").unwrap(), "/a:/b");
    assert!(capture_command("fish", "/bin").contains("set -l __GOAT_PRINTENV"));
    assert!(capture_command("nu", "/bin").contains("str join (char esep)"));
}
#[test]
fn merges_and_removes_stale_fnm() {
    assert_eq!(
        merge(
            Some("/new/bin:/usr/bin"),
            Some("/old/bin:/usr/bin:/x"),
            Some("/old"),
            Some("/new")
        ),
        Some("/new/bin:/usr/bin:/x".into())
    );
    assert_eq!(append_cli(None, Some("/home/a")), None);
    assert_eq!(
        append_cli(Some("/usr/bin:/home/a/.local/bin/".into()), Some("/home/a")),
        Some(format!(
            "/usr/bin:/home/a/.local/bin/:/home/a/.bun/bin:{}:/usr/local/bin",
            if cfg!(target_os = "macos") {
                "/opt/homebrew/bin"
            } else {
                "/home/linuxbrew/.linuxbrew/bin"
            }
        ))
    );
}
#[test]
fn probe_fake_shell_and_timeout() {
    // The fake shells are written by a child sh, so the write descriptor never exists in this
    // test process: a fork by another test thread can't inherit it and make the exec below
    // fail with ETXTBSY ("Text file busy", seen once in a lidge merge gate).
    fn write_script(path: &std::path::Path, body: &str) {
        use std::io::Write;
        let mut child = Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake-shell");
    let ready = dir.path().join("ready");
    write_script(
        &fake,
        &format!(
            "#!/bin/sh\ntouch '{}'; printf '__GOAT_ENV_PATH_START__\\n/fake\\n__GOAT_ENV_PATH_END__\\n'\n",
            ready.display()
        ),
    );
    let output = run_with_reaper(
        (fake.to_str().unwrap(), &["-ilc", "ignored"]),
        Duration::from_secs(5),
        || wait_ready(&ready),
        CLEANUP_TIMEOUT,
        Child::try_wait,
        Command::spawn,
        |_| {},
    )
    .unwrap();
    assert_eq!(parse(&output).get("PATH").unwrap(), "/fake");
    std::fs::remove_file(&ready).unwrap();
    // A second file: the first was just executed and is never rewritten.
    let fake = dir.path().join("fake-shell-slow");
    let script = format!("#!/bin/sh\ntouch '{}'; exec sleep 30\n", ready.display());
    write_script(&fake, &script);
    let result = run_with_reaper(
        (fake.to_str().unwrap(), &["-ilc", "ignored"]),
        Duration::from_millis(100),
        || wait_ready(&ready),
        CLEANUP_TIMEOUT,
        Child::try_wait,
        Command::spawn,
        |_| {},
    );
    assert_eq!(result.unwrap_err().error.kind(), io::ErrorKind::TimedOut);
}
#[test]
fn probe_kills_background_stdout_holder() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let script = format!(
        "sleep 30 & echo $! > '{}'; printf '__GOAT_ENV_PATH_START__\\n/fake\\n__GOAT_ENV_PATH_END__\\n'",
        pidfile.display()
    );
    let output = run_with_reaper(
        ("/bin/sh", &["-c", &script]),
        Duration::from_secs(5),
        || wait_ready(&pidfile),
        CLEANUP_TIMEOUT,
        Child::try_wait,
        Command::spawn,
        |_| {},
    )
    .unwrap();
    assert_eq!(parse(&output).get("PATH").unwrap(), "/fake");
    let pid: libc::pid_t = std::fs::read_to_string(pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // SAFETY: signal zero checks whether this test's recorded process exists.
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            break;
        }
        assert!(Instant::now() < deadline, "background child {pid} survived");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn cleanup_timeout_aborts_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let script = format!("touch '{}'; exec sleep 30", ready.display());
    let mut calls = 0;
    let mut pid = 0;
    let before = Instant::now();
    let found = probe_candidates(vec!["first".into(), "second".into()], None, |_, _, _| {
        calls += 1;
        run_with_reaper(
            ("/bin/sh", &["-c", &script]),
            Duration::from_millis(20),
            || wait_ready(&ready),
            Duration::from_millis(100),
            |child| {
                pid = child.id();
                Ok(None)
            },
            Command::spawn,
            |child| {
                child.wait().unwrap();
            },
        )
    });
    assert!(found.is_none());
    assert_eq!(calls, 1);
    assert!(before.elapsed() < Duration::from_secs(10));
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn stuck_spawn_aborts_hydration_without_next_candidate() {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let mut calls = 0;
    let mut release_rx = Some(release_rx);
    let before = Instant::now();
    let found = probe_candidates(
        vec!["first".into(), "second".into()],
        Some("/inherited"),
        |_, _, _| {
            calls += 1;
            let ready_tx = ready_tx.clone();
            // This injectable worker models spawn stuck in exec. It releases only after
            // the caller has returned, so the test does not leak a thread.
            let release_rx = release_rx.take().unwrap();
            run_on_worker(Duration::from_secs(2), move |sender| {
                let result = run_with_reaper(
                    ("/bin/sh", &[]),
                    Duration::from_secs(1),
                    || Ok(()),
                    CLEANUP_TIMEOUT,
                    Child::try_wait,
                    |_| {
                        ready_tx.send(()).unwrap();
                        let _ = release_rx.recv();
                        Err(io::Error::other("simulated stuck spawn released"))
                    },
                    |_| {},
                );
                let _ = sender.send(result);
            })
        },
    );
    ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(found.is_none());
    assert_eq!(calls, 1);
    assert!(before.elapsed() < Duration::from_secs(10));
    release_tx.send(()).unwrap();
}

#[test]
fn leader_is_reaped_once_after_group_kill() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let leader = dir.path().join("leader");
    let script = format!(
        "echo $$ > '{}'; sleep 30 & echo $! > '{}'; exit 0",
        leader.display(),
        ready.display()
    );
    let mut reaps = 0;
    let result = run_with_reaper(
        ("/bin/sh", &["-c", &script]),
        Duration::from_secs(5),
        || {
            wait_ready(&ready)?;
            let pid: u32 = std::fs::read_to_string(&leader)?.trim().parse().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !exited_unreaped(pid)? {
                if Instant::now() >= deadline {
                    return Err(io::Error::other("shell did not exit"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        },
        CLEANUP_TIMEOUT,
        |child| {
            // The leader is still a waitable zombie when cleanup begins.
            assert!(exited_unreaped(child.id())?);
            let result = child.try_wait()?;
            if result.is_some() {
                reaps += 1;
            }
            Ok(result)
        },
        Command::spawn,
        |_| {},
    );
    assert!(result.is_ok(), "{:?}", result.err());
    assert_eq!(reaps, 1);
    let pid: libc::pid_t = std::fs::read_to_string(ready)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
}

#[test]
fn probe_refuses_output_over_limit() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let script = format!("touch '{}'; head -c 1100000 /dev/zero", ready.display());
    let error = run_with_reaper(
        ("/bin/sh", &["-c", &script]),
        Duration::from_secs(5),
        || wait_ready(&ready),
        CLEANUP_TIMEOUT,
        Child::try_wait,
        Command::spawn,
        |_| {},
    )
    .unwrap_err();
    assert!(error.error.to_string().contains("exceeded 1 MiB"));
}

#[test]
fn disk_cache_round_trips_strips_fnm_multishells_and_enforces_security_guards() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let key = cache_key(
        Some("/Users/test"),
        Some("/bin/zsh"),
        Some("/Users/test/.zsh"),
    );
    let other_shell = cache_key(
        Some("/Users/test"),
        Some("/bin/bash"),
        Some("/Users/test/.zsh"),
    );
    let other_zdotdir = cache_key(Some("/Users/test"), Some("/bin/zsh"), Some("/tmp/other"));
    let mut found = HashMap::new();
    found.insert(
        "PATH".into(),
        "/tmp/fnm_multishells/1234/bin:/opt/homebrew/bin:/usr/bin".into(),
    );
    found.insert(
        "FNM_MULTISHELL_PATH".into(),
        "/tmp/fnm_multishells/1234".into(),
    );
    found.insert("JAVA_HOME".into(), "/opt/jdk".into());
    found.insert(
        "ANTHROPIC_API_KEY".into(),
        "sk-secret-must-not-cache".into(),
    );

    save_cache(dir.path(), &key, &found);
    let cache_path = dir.path().join(CACHE_FILE);
    let raw = std::fs::read_to_string(&cache_path).unwrap();
    assert!(!raw.contains("sk-secret-must-not-cache"));
    assert!(!raw.contains("fnm_multishells"));
    assert_eq!(
        std::fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let loaded = load_cache(dir.path(), &key).expect("cache hit for matching key");
    assert_eq!(loaded.get("PATH").unwrap(), "/opt/homebrew/bin:/usr/bin");
    assert_eq!(loaded.get("JAVA_HOME").unwrap(), "/opt/jdk");
    assert!(!loaded.contains_key("FNM_MULTISHELL_PATH"));
    assert!(!loaded.contains_key("ANTHROPIC_API_KEY"));
    assert!(load_cache(dir.path(), &other_shell).is_none());
    assert!(load_cache(dir.path(), &other_zdotdir).is_none());

    // Tampered file injecting FNM_MULTISHELL_PATH still gets stripped on load.
    let mut injected: HashMap<String, String> = HashMap::new();
    injected.insert("PATH".into(), "/opt/homebrew/bin".into());
    injected.insert("FNM_MULTISHELL_PATH".into(), "/tmp/stale".into());
    std::fs::write(
        &cache_path,
        serde_json::to_vec(&(1u32, &key, injected)).unwrap(),
    )
    .unwrap();
    let loaded_injected = load_cache(dir.path(), &key).expect("valid cache without fnm");
    assert!(!loaded_injected.contains_key("FNM_MULTISHELL_PATH"));

    // Group/world-readable permissions must be refused.
    std::fs::set_permissions(&cache_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_cache(dir.path(), &key).is_none());

    // Symlink cache path must be refused (O_NOFOLLOW).
    let link_dir = tempfile::tempdir().unwrap();
    symlink(&cache_path, link_dir.path().join(CACHE_FILE)).unwrap();
    std::fs::set_permissions(&cache_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(load_cache(link_dir.path(), &key).is_none());
}

#[test]
fn hydrate_cached_probes_once_single_threaded_and_skips_shell_on_warm_boot() {
    use std::os::unix::fs::PermissionsExt;
    const MODE: &str = "GOAT_KIT_TEST_CACHED_HYDRATE_MODE";
    const CACHE_DIR: &str = "GOAT_KIT_TEST_CACHED_CACHE_DIR";
    if let Ok(mode) = std::env::var(MODE) {
        let cache_dir = std::path::PathBuf::from(std::env::var(CACHE_DIR).unwrap());
        let start = Instant::now();
        let hit = crate::shell_environment::hydrate_cached(&cache_dir);
        let elapsed = start.elapsed();
        match mode.as_str() {
            "cold" => {
                assert!(
                    !hit,
                    "cold boot should probe single-threaded and populate cache"
                );
                let path = std::env::var("PATH").unwrap();
                assert!(path.starts_with("/from/warm/shell:"), "{path}");
                assert!(cache_dir.join(CACHE_FILE).is_file());
            }
            "warm_even_if_shell_hangs" => {
                assert!(hit, "warm boot should hit disk cache synchronously");
                assert!(
                    elapsed < Duration::from_secs(1),
                    "warm cached hydrate blocked for {elapsed:?}"
                );
                let path = std::env::var("PATH").unwrap();
                assert!(path.starts_with("/from/warm/shell:"), "{path}");
            }
            other => panic!("unexpected mode {other}"),
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    let shell_path = dir.path().join("test-shell");
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(
            &shell_path,
            "#!/bin/sh\nprintf '__GOAT_ENV_PATH_START__\\n/from/warm/shell:/usr/bin\\n__GOAT_ENV_PATH_END__\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&shell_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    });

    let run_child = |mode: &str| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let out = cmd
            .args([
                "--exact",
                "shell_environment::posix::tests::hydrate_cached_probes_once_single_threaded_and_skips_shell_on_warm_boot",
                "--nocapture",
            ])
            .env(MODE, mode)
            .env(CACHE_DIR, &cache_dir)
            .env("HOME", dir.path())
            .env("SHELL", &shell_path)
            .env("PATH", "/usr/bin:/bin")
            .env_remove("GOAT2_SHELL_PROBE")
            .env_remove("GOAT2_SHELL_ENV")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mode={mode}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_child("cold");
    // Replace the shell script with a 30s sleeper under the same path; warm boot must not invoke it.
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(&shell_path, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&shell_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    });
    run_child("warm_even_if_shell_hangs");
}
