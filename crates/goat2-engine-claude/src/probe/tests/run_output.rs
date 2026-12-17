#[cfg(unix)]
use super::*;

#[cfg(unix)]
#[tokio::test]
async fn run_output_caps_stdout_and_stderr_to_64kib() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-probe-cap-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import signal, sys
signal.signal(signal.SIGPIPE, signal.SIG_DFL)
sys.stdout.write("2.1.332 (Claude Code)\n" + ("a" * (128 * 1024)))
sys.stdout.flush()
sys.stderr.write(("e" * (128 * 1024)) + "\n")
sys.stderr.flush()
"#;
    install_fake_cli(&fake_cli, script);
    let opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };
    let (ok, stdout, stderr) = run_output(&opts, &["--version"]).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok);
    assert!(
        stdout.len() <= 64 * 1024,
        "stdout must be capped at 64 KiB, got {} bytes",
        stdout.len()
    );
    assert!(
        stderr.len() <= 64 * 1024,
        "stderr must be capped at 64 KiB, got {} bytes",
        stderr.len()
    );
    assert_eq!(parse_version(&stdout).as_deref(), Some("2.1.332"));
}

#[cfg(unix)]
#[tokio::test]
async fn run_output_reaps_grandchild_on_timeout() {
    struct PidCleanup(Option<i32>);
    impl Drop for PidCleanup {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                // SAFETY: best-effort test cleanup of a child we spawned.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    let dir = std::env::temp_dir().join(format!("goat2-claude-probe-reap-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("grandchild.pid");
    let ready_file = dir.join("grandchild.ready");
    let fake_cli = dir.join("fake-claude");
    let script = format!(
        "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then exit 0; fi\n\
             sleep 60 </dev/null >/dev/null 2>&1 &\n\
             echo $! > {pid:?}\n\
             echo ready > {ready:?}\n\
             sleep 60\n",
        pid = pid_file.to_string_lossy(),
        ready = ready_file.to_string_lossy(),
    );
    install_fake_cli(&fake_cli, &script);
    let opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };

    let mut fut = Box::pin(run_output(&opts, &["hang"]));
    // Poll until the grandchild signals ready, then cancel/time out the probe future.
    let mut ready = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            _ = &mut fut => panic!("hanging fake CLI exited unexpectedly"),
            // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop (moved unchanged from probe.rs)
            _ = tokio::time::sleep(Duration::from_millis(20)) => {
                if ready_file.exists() {
                    ready = true;
                    break;
                }
            }
        }
    }
    assert!(ready, "grandchild did not signal ready");
    let grandchild_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut guard = PidCleanup(Some(grandchild_pid));

    // Drop the in-flight run_output future (simulating caller timeout/cancellation).
    drop(fut);

    let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut alive = true;
    while tokio::time::Instant::now() < gone_deadline {
        // SAFETY: signal 0 probes existence.
        if unsafe { libc::kill(grandchild_pid, 0) } != 0 {
            alive = false;
            break;
        }
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop (moved unchanged from probe.rs)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if !alive {
        guard.0 = None;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !alive,
        "grandchild pid {grandchild_pid} must be reaped when run_output times out/drops"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_output_with_timeout_reaps_grandchild_on_expiry() {
    struct PidCleanup(Option<i32>);
    impl Drop for PidCleanup {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                // SAFETY: best-effort test cleanup of a child we spawned.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    let dir =
        std::env::temp_dir().join(format!("goat2-claude-probe-timeout-reap-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("grandchild.pid");
    let fake_cli = dir.join("fake-claude");
    let script = format!(
        "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then exit 0; fi\n\
             sleep 60 </dev/null >/dev/null 2>&1 &\n\
             echo $! > {pid:?}\n\
             sleep 60\n",
        pid = pid_file.to_string_lossy(),
    );
    install_fake_cli(&fake_cli, &script);
    let opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };

    let result = run_output_with_timeout(&opts, &["hang"], Duration::from_secs(1)).await;
    assert!(
        result.as_ref().is_err_and(|err| err.contains("timed out")),
        "expected timeout error, got {result:?}"
    );

    let grandchild_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut guard = PidCleanup(Some(grandchild_pid));

    let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut alive = true;
    while tokio::time::Instant::now() < gone_deadline {
        // SAFETY: signal 0 probes existence.
        if unsafe { libc::kill(grandchild_pid, 0) } != 0 {
            alive = false;
            break;
        }
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop (moved unchanged from probe.rs)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if !alive {
        guard.0 = None;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !alive,
        "grandchild pid {grandchild_pid} must be reaped when run_output_with_timeout expires"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn probe_distinguishes_broken_cli_shim_from_missing_binary() {
    let dir =
        std::env::temp_dir().join(format!("goat2-claude-broken-shim-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let broken_cli = dir.join("claude");
    crate::test_script::write_script(
        &broken_cli,
        "#!/bin/sh\necho 'env: node: No such file or directory' >&2\nexit 127\n",
    );
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let run = std::process::Command::new(&broken_cli)
            .arg("--version")
            .output();
        if run.as_ref().is_ok_and(|out| out.status.code() == Some(127)) {
            break;
        }
        assert!(
            Instant::now() < until,
            "broken fake CLI never exited 127 within 10 s: {run:?}"
        );
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop (moved unchanged from probe.rs)
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut opts = LaunchOptions {
        binary: broken_cli,
        ..LaunchOptions::default()
    };
    let (result, _) = probe_core(&mut opts).await;
    assert!(
        result.installed,
        "broken CLI shim must stay installed so RepairCard renders"
    );
    assert_eq!(result.cli, Some(ServerProviderCli::Present));
    assert_eq!(result.status, ServerProviderState::Error);
    assert!(
        result
            .message
            .as_deref()
            .is_some_and(|m| m.contains("env: node: No such file or directory")),
        "{:?}",
        result.message
    );

    let mut missing_opts = LaunchOptions {
        binary: dir.join("definitely-missing-claude"),
        ..LaunchOptions::default()
    };
    let (missing_result, _) = probe_core(&mut missing_opts).await;
    assert!(!missing_result.installed);
    assert_eq!(missing_result.cli, Some(ServerProviderCli::Missing));
    assert_eq!(missing_result.status, ServerProviderState::Error);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn restore_config_reaches_cli_and_preserves_explicit_values() {
    const KEY: &str = "CLAUDE_CODE_RESTORE_CONFIG_FROM_BACKUP";
    let home = tempfile::tempdir().unwrap();
    let mut options = LaunchOptions {
        binary: home.path().join("claude"),
        ..Default::default()
    };
    install_fake_cli(
        &options.binary,
        r#"#!/bin/sh
printf '%s' "${CLAUDE_CODE_RESTORE_CONFIG_FROM_BACKUP-unset}"
"#,
    );
    for value in [Some("0"), Some(""), None] {
        options.env = value.map(|v| (KEY.into(), v.into())).into_iter().collect();
        let (_, stdout) = run(&options, &["--version"]).await.unwrap();
        let inherited = std::env::var(KEY).ok();
        assert_eq!(stdout, value.or(inherited.as_deref()).unwrap_or("1"));
    }
}
