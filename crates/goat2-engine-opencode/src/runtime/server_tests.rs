//! Owned server lifecycle against a fake `opencode` (a shell script; Unix only, the Windows
//! launch path is the shared [goat2_engine_sdk::process] one with its own tests).

use super::*;

#[test]
fn the_strict_announcement_takes_both_the_2x_and_the_prefixed_wording() {
    let strict = announcement(true).unwrap();
    let url = |text: &str| {
        strict
            .captures(text)
            .and_then(|found| found.get(1))
            .map(|found| found.as_str().to_owned())
    };
    // What a real OpenCode 2.0.28 prints.
    assert_eq!(
        url("server listening on http://127.0.0.1:4096\n").as_deref(),
        Some("http://127.0.0.1:4096")
    );
    assert_eq!(
        url("Opencode Server Listening on http://127.0.0.1:4096\r\n").as_deref(),
        Some("http://127.0.0.1:4096")
    );
    // A line is complete only with its newline (the URL may still be arriving).
    assert_eq!(url("server listening on http://127.0.0.1:40"), None);
    assert_eq!(url("observer listening on http://127.0.0.1:4096\n"), None);
    assert_eq!(
        accepted_url("http://127.0.0.1:4096", true, 4096).as_deref(),
        Some("http://127.0.0.1:4096")
    );
    assert_eq!(accepted_url("http://127.0.0.1:4097", true, 4096), None);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use goat2_engine_api::LaunchSpec;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn options(dir: &std::path::Path, binary: PathBuf) -> OwnedLaunch {
        OwnedLaunch {
            cwd: dir.to_path_buf(),
            launch: Some(
                LaunchSpec {
                    binary: Some(binary),
                    args: Vec::new(),
                    env: Default::default(),
                }
                .into(),
            ),
            env_remove: vec!["OPENCODE_SERVER_PASSWORD".into()],
            env_set: Vec::new(),
            password: Some("pw-test".into()),
            password_env: "OPENCODE_PASSWORD",
            strict_announcement: true,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            memory_limit: MemoryLimit::None,
        }
    }

    /// Announces the port it was given (from `--port=N`) and records its env, then waits.
    const ANNOUNCER: &str = r#"
for a in "$@"; do case "$a" in --port=*) port="${a#--port=}";; esac; done
printf '%s|%s|%s\n' "$*" "${OPENCODE_PASSWORD:+set}" "${OPENCODE_SERVER_PASSWORD:-unset}" > "$PWD/args.txt"
echo "opencode server listening on http://127.0.0.1:$port"
exec sleep 30
"#;

    #[tokio::test]
    async fn announces_on_loopback_and_close_stops_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(dir.path(), "opencode", ANNOUNCER);
        let server = launch_owned(options(dir.path(), binary)).await.unwrap();
        assert!(
            server.url().starts_with("http://127.0.0.1:"),
            "{}",
            server.url()
        );
        let recorded = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
        assert!(
            recorded.starts_with("serve --hostname=127.0.0.1 --port="),
            "{recorded}"
        );
        assert!(recorded.trim_end().ends_with("|set|unset"), "{recorded}");
        let pgid = server.process_group_id().unwrap();
        assert!(goat2_engine_sdk::process::group_exists(pgid as u32));
        server.close().await;
        assert!(!goat2_engine_sdk::process::group_exists(pgid as u32));
        server.close().await;
    }

    #[tokio::test]
    async fn strict_launch_ignores_an_announcement_for_another_host_or_port() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(
            dir.path(),
            "opencode",
            "echo 'opencode server listening on http://0.0.0.0:1'\nexec sleep 30",
        );
        let mut options = options(dir.path(), binary);
        options.startup_timeout = Duration::from_millis(1500);
        assert_eq!(
            launch_owned(options).await.unwrap_err(),
            LaunchError::Timeout
        );
    }

    /// Ignores TERM, as does its child, so only KILL ends the group. Announces last: once the
    /// server is up, both traps are set.
    const STUBBORN: &str = r#"
trap '' TERM
for a in "$@"; do case "$a" in --port=*) port="$(printf '%s' "$a" | cut -d= -f2)";; esac; done
sleep 300 &
echo "opencode server listening on http://127.0.0.1:$port"
while :; do sleep 300; done
"#;

    #[tokio::test]
    async fn a_forced_close_kills_a_group_that_ignores_term_without_the_grace() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(dir.path(), "opencode", STUBBORN);
        let server = launch_owned(options(dir.path(), binary)).await.unwrap();
        let pgid = server.process_group_id().unwrap() as u32;
        let started = std::time::Instant::now();
        server.force_close();
        server.force_close();
        server.close().await;
        assert!(!goat2_engine_sdk::process::group_exists(pgid));
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "waited out the grace: {:?}",
            started.elapsed()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), server.exited())
                .await
                .is_err(),
            "a forced close is not an exit of its own"
        );
    }

    #[tokio::test]
    async fn a_forced_close_cuts_a_graceful_close_short() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(dir.path(), "opencode", STUBBORN);
        let server = Arc::new(launch_owned(options(dir.path(), binary)).await.unwrap());
        let pgid = server.process_group_id().unwrap() as u32;
        let started = std::time::Instant::now();
        let mut closing = {
            let server = Arc::clone(&server);
            tokio::spawn(async move { server.close().await })
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut closing)
                .await
                .is_err(),
            "the graceful close gives the group its grace"
        );
        server.force_close();
        closing.await.unwrap();
        assert!(!goat2_engine_sdk::process::group_exists(pgid));
        assert!(started.elapsed() < Duration::from_millis(1500));
    }

    #[tokio::test]
    async fn the_running_program_is_current_until_its_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let versions = dir.path().join("versions");
        std::fs::create_dir(&versions).unwrap();
        let body = format!("if [ \"$1\" = --version ]; then echo 1.17.0; exit 0; fi\n{ANNOUNCER}");
        let real = script(&versions, "one", &body);
        let link = dir.path().join("opencode");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut options = options(dir.path(), link.clone());
        crate::select::local(&mut options.launch, None)
            .await
            .unwrap();
        let server = launch_owned(options).await.unwrap();
        assert_eq!(
            server.running_program(),
            Some(RunningProgram {
                path: link.to_string_lossy().into_owned(),
                version: Some("1.17.0".into()),
            })
        );
        assert_eq!(server.program_status(), ProgramStatus::Current);
        // An installer that points the same name at another version.
        let next = script(&versions, "two", &body);
        std::fs::remove_file(&link).unwrap();
        assert_eq!(server.program_status(), ProgramStatus::Unknown);
        std::os::unix::fs::symlink(&next, &link).unwrap();
        assert_eq!(server.program_status(), ProgramStatus::Stale);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(server.program_status(), ProgramStatus::Current);
        // And one that writes the new version into the same file.
        std::fs::write(&real, format!("#!/bin/sh\n{body}\n# newer\n")).unwrap();
        assert_eq!(server.program_status(), ProgramStatus::Stale);
        server.close().await;
    }

    #[tokio::test]
    async fn a_direct_launch_names_its_program_without_probing_a_version() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(
            dir.path(),
            "opencode",
            &format!("echo run >> \"$PWD/runs\"\n{ANNOUNCER}"),
        );
        let server = launch_owned(options(dir.path(), binary.clone()))
            .await
            .unwrap();
        let program = server.running_program().expect("a program");
        assert_eq!(program.path, binary.to_string_lossy());
        assert_eq!(program.version, None);
        server.close().await;
        let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap();
        assert_eq!(runs.lines().count(), 1);
    }

    #[tokio::test]
    async fn lenient_launch_takes_the_announced_url() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(
            dir.path(),
            "opencode",
            "echo 'opencode server listening on http://localhost:9/x'\nexec sleep 30",
        );
        let mut options = options(dir.path(), binary);
        options.strict_announcement = false;
        let server = launch_owned(options).await.unwrap();
        assert_eq!(server.url(), "http://localhost:9/x");
        server.close().await;
    }

    #[tokio::test]
    async fn address_in_use_starts_again_on_a_new_port() {
        let dir = tempfile::tempdir().unwrap();
        let body = format!(
            "if [ ! -f \"$PWD/tried\" ]; then touch \"$PWD/tried\"; echo 'Error: listen EADDRINUSE' >&2; exit 1; fi\n{ANNOUNCER}"
        );
        let binary = script(dir.path(), "opencode", &body);
        let server = launch_owned(options(dir.path(), binary)).await.unwrap();
        assert!(dir.path().join("tried").exists());
        server.close().await;
    }

    #[tokio::test]
    async fn another_early_exit_fails_without_retrying() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(
            dir.path(),
            "opencode",
            "echo run >> \"$PWD/runs\"; echo 'boom' >&2; exit 3",
        );
        assert_eq!(
            launch_owned(options(dir.path(), binary)).await.unwrap_err(),
            LaunchError::Exited
        );
        let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap();
        assert_eq!(runs.lines().count(), 1);
    }

    #[tokio::test]
    async fn a_missing_binary_is_a_spawn_failure() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path(), dir.path().join("no-such-opencode"));
        assert_eq!(launch_owned(options).await.unwrap_err(), LaunchError::Spawn);
    }

    fn cli_path_options(root: &std::path::Path, early: &str) -> OwnedLaunch {
        let dirs = ["enoent", "early", "working", "unreachable"].map(|name| root.join(name));
        for dir in &dirs {
            std::fs::create_dir(dir).unwrap();
        }
        let bad = script(&dirs[0], "opencode", "");
        std::fs::write(bad, "#!/missing/opencode-interpreter\n").unwrap();
        script(&dirs[1], "opencode", early);
        script(
            &dirs[2],
            "opencode",
            r#"
echo working >> calls
for a in "$@"; do case "$a" in --port=*) port="${a#--port=}";; esac; done
echo "opencode server listening on http://127.0.0.1:$port"
exit 0
"#,
        );
        script(&dirs[3], "opencode", "echo unexpected >> calls; exit 1");
        let mut opts = options(root, "opencode".into());
        let path = std::env::join_paths(dirs).unwrap().into_string().unwrap();
        opts.password = None;
        opts.env_set.push(("PATH".into(), path));
        opts
    }

    #[tokio::test]
    async fn cli_path_retries_spawn_and_confirmed_exit_only_before_announcement() {
        let dir = tempfile::tempdir().unwrap();
        let options = cli_path_options(dir.path(), "echo early >> calls; exit 1");
        let server = launch_owned(options).await.unwrap();
        server.exited().await;
        server.close().await;
        assert_eq!(
            std::fs::read_to_string(dir.path().join("calls")).unwrap(),
            "early\nworking\n"
        );
    }

    #[tokio::test]
    async fn cli_path_never_replays_user_credentials_after_serve_exits() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = cli_path_options(dir.path(), "echo early >> calls; exit 1");
        opts.password = Some("instance-password".into());
        assert_eq!(launch_owned(opts).await.unwrap_err(), LaunchError::Exited);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("calls")).unwrap(),
            "early\n"
        );
    }

    #[tokio::test]
    async fn cli_path_auth_and_invalid_announcements_are_terminal() {
        for reason in [
            "echo 'Authentication failed' >&2",
            "echo 'server listening on http://0.0.0.0:1'",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let body = format!("echo early >> calls; {reason}; exit 1");
            let opts = cli_path_options(dir.path(), &body);
            assert!(launch_owned(opts).await.is_err());
            assert_eq!(
                std::fs::read_to_string(dir.path().join("calls")).unwrap(),
                "early\n"
            );
        }
    }

    #[tokio::test]
    async fn cli_path_closed_stdout_does_not_prove_exit() {
        let dir = tempfile::tempdir().unwrap();
        let opts = cli_path_options(dir.path(), "echo early >> calls; exec 1>&-; read line");
        assert!(launch_owned(opts).await.is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("calls")).unwrap(),
            "early\n"
        );
    }

    #[tokio::test]
    async fn cancelling_a_launch_stops_and_reaps_the_child_first() {
        let dir = tempfile::tempdir().unwrap();
        // Never announces; writes its pid so the test knows it started before cancelling.
        let binary = script(
            dir.path(),
            "opencode",
            "echo $$ > \"$PWD/pid.tmp\"; mv \"$PWD/pid.tmp\" \"$PWD/pid\"; exec sleep 30",
        );
        let pid_file = dir.path().join("pid");
        let started = {
            let pid_file = pid_file.clone();
            async move {
                for _ in 0..200 {
                    if pid_file.exists() {
                        return;
                    }
                    // discipline-allow: test-fixed-sleep bounded poll (10 s) for the child's ready file before any deadline is armed
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                panic!("the fake child never started");
            }
        };
        let error = launch_owned_until(options(dir.path(), binary), started)
            .await
            .unwrap_err();
        assert_eq!(error, LaunchError::Cancelled);
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(!goat2_engine_sdk::process::group_exists(pid));
    }

    #[tokio::test]
    async fn an_exit_of_its_own_is_reported_and_close_is_not() {
        let dir = tempfile::tempdir().unwrap();
        // Announces, then exits once the test removes the gate file.
        let body = format!(
            "touch \"$PWD/gate\"\n{}",
            ANNOUNCER.replace(
                "exec sleep 30",
                "while [ -f \"$PWD/gate\" ]; do sleep 0.05; done; exit 0"
            )
        );
        let binary = script(dir.path(), "opencode", &body);
        let server = launch_owned(options(dir.path(), binary)).await.unwrap();
        std::fs::remove_file(dir.path().join("gate")).unwrap();
        tokio::time::timeout(Duration::from_secs(10), server.exited())
            .await
            .expect("exit reported");
        server.close().await;

        let binary = script(dir.path(), "opencode2", ANNOUNCER);
        let quiet = launch_owned(options(dir.path(), binary)).await.unwrap();
        quiet.close().await;
        assert!(
            tokio::time::timeout(Duration::from_millis(300), quiet.exited())
                .await
                .is_err(),
            "close is not an exit of its own"
        );
    }
}

#[test]
fn address_in_use_texts_match_every_platform() {
    for text in [
        "Error: listen EADDRINUSE: address already in use 127.0.0.1:4096",
        "Only one usage of each socket address is normally permitted",
        "port 4096 is already in use",
    ] {
        assert!(address_in_use(text), "{text}");
    }
    assert!(!address_in_use("permission denied"));
}

#[test]
fn strict_urls_must_be_the_loopback_port() {
    assert_eq!(
        accepted_url("http://127.0.0.1:41/", true, 41).as_deref(),
        Some("http://127.0.0.1:41")
    );
    assert_eq!(accepted_url("http://127.0.0.1:42", true, 41), None);
    assert_eq!(accepted_url("https://127.0.0.1:41", true, 41), None);
    assert_eq!(accepted_url("http://localhost:41", true, 41), None);
    assert_eq!(
        accepted_url("http://localhost:41", false, 41).as_deref(),
        Some("http://localhost:41")
    );
}

#[test]
fn passwords_are_random_and_redaction_covers_the_basic_token() {
    let a = random_password();
    assert_ne!(a, random_password());
    assert_eq!(a.len(), 43);
    let secrets = redaction_secrets("pw");
    assert_eq!(secrets, ["pw".to_owned(), basic_auth_token("pw")]);
    assert!(redaction_secrets("").is_empty());
}

#[tokio::test]
async fn external_servers_are_never_closed_or_exited() {
    let external = ExternalHandle::new("https://example.test", "hunter2-secret");
    assert!(external.is_external());
    let debug = format!("{external:?}");
    assert!(!debug.contains("hunter2"), "{debug}");
    external.close().await;
    external.force_close();
    assert_eq!(external.running_program(), None);
    assert_eq!(external.program_status(), ProgramStatus::Unknown);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), external.exited())
            .await
            .is_err()
    );
}
