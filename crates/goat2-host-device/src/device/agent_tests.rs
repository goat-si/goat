use super::*;
use crate::device::test_exec::output_when_runnable;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn quick_start_covers_hands_free_and_android_accessibility() {
    for (platform, physical) in [
        (DevicePlatform::Ios, false),
        (DevicePlatform::Ios, true),
        (DevicePlatform::Android, false),
        (DevicePlatform::Android, true),
    ] {
        let device = DeviceSummary {
            host_id: "local".into(),
            id: "device1".into(),
            platform,
            name: "Device".into(),
            version: "1".into(),
            booted: true,
            physical,
            transport: None,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        };
        let text =
            agent_device_quick_start(&device, &["--session".into(), "s".into()], "agent-device");
        for expected in [
            "Tier 1",
            "Tier 2",
            "Tier 3",
            "decision.request",
            "CAPTCHA",
            "opt-in",
            "blocked_bundle",
            "orientation <portrait|portrait-upside-down|landscape-left|landscape-right>",
            "renamed from rotate",
            "gesture rotate",
        ] {
            assert!(text.contains(expected), "missing {expected}: {text}");
        }
        if platform == DevicePlatform::Android {
            for expected in [
                "Korean",
                "Unicode",
                "readback",
                "clipboard",
                "snapshot -i",
                "uiautomator",
                "dumpsys window",
                "--config",
                "--session",
                "adb kill-server",
                "adb reboot",
            ] {
                assert!(text.contains(expected), "missing {expected}: {text}");
            }
            if physical {
                assert!(
                    text.contains("--test-ime"),
                    "physical Android quick start must mention --test-ime: {text}"
                );
            }
        } else {
            for expected in ["Korean", "Unicode", "readback", "snapshot -i"] {
                assert!(
                    text.contains(expected),
                    "iOS quick start missing {expected}: {text}"
                );
            }
            if physical {
                for expected in ["PasteboardCmdV", "ax_press", "axIncludeFrames"] {
                    assert!(
                        text.contains(expected),
                        "physical iOS quick start missing {expected}: {text}"
                    );
                }
            }
        }
    }
}

#[test]
fn deterministic_session_and_config_hashing() {
    let s1 = agent_device_session("thread-1", "local", "UDID-123");
    let s2 = agent_device_session("thread-1", "local", "UDID-123");
    let s3 = agent_device_session("thread-2", "local", "UDID-123");
    assert_eq!(s1, s2);
    assert_ne!(s1, s3);
    assert!(s1.starts_with("t3-"));
    assert_eq!(s1.len(), 3 + 24);

    let tmp = tempfile::tempdir().unwrap();
    let cfg = agent_device_config_path(tmp.path(), "local");
    assert!(cfg.ends_with(format!("device/hosts/{}.json", sha256_prefix_24("local"))));
    let scoped_a = agent_device_config_path_for(tmp.path(), "local", Some("proj-a"));
    let scoped_b = agent_device_config_path_for(tmp.path(), "local", Some("proj-b"));
    assert_ne!(scoped_a, scoped_b);
    assert_ne!(scoped_a, cfg);
}

#[tokio::test]
async fn write_agent_device_config_sets_0600_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = agent_device_config_path(tmp.path(), "local");
    write_agent_device_config(&cfg_path, "http://127.0.0.1:9999", "secret-tok")
        .await
        .unwrap();

    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(parsed["daemonBaseUrl"], "http://127.0.0.1:9999");
    assert_eq!(parsed["daemonAuthToken"], "secret-tok");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Second identical write succeeds without error.
    write_agent_device_config(&cfg_path, "http://127.0.0.1:9999", "secret-tok")
        .await
        .unwrap();
}

#[tokio::test]
async fn shim_rejects_missing_flags_strips_daemon_env_and_enforces_project_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let fake_entry = tmp.path().join("fake-agent-device.mjs");
    std::fs::write(
        &fake_entry,
        r#"import { spawnSync } from "node:child_process";
// The shell agent-device starts for its tools (xcrun, adb, apps), as agent-device does.
const shell = process.platform === "win32"
  ? spawnSync("cmd.exe", ["/d", "/c", "if defined ELECTRON_RUN_AS_NODE (echo present) else (echo absent)"], { encoding: "utf8" })
  : spawnSync("/bin/sh", ["-c", 'if [ -n "${ELECTRON_RUN_AS_NODE+x}" ]; then echo present; else echo absent; fi'], { encoding: "utf8" });
const seen = {
  args: process.argv.slice(2),
  baseUrl: process.env.AGENT_DEVICE_DAEMON_BASE_URL ?? null,
  token: process.env.AGENT_DEVICE_DAEMON_AUTH_TOKEN ?? null,
  cfg: process.env.AGENT_DEVICE_CONFIG ?? null,
  runAsNode: "ELECTRON_RUN_AS_NODE" in process.env,
  shell: (shell.stdout ?? "").trim(),
};
process.stdout.write(JSON.stringify(seen));
"#,
    )
    .unwrap();

    let node = resolve_node_executable().unwrap_or_else(|| PathBuf::from("node"));
    let shim_path = ensure_agent_device_shim(tmp.path(), &node, &fake_entry)
        .await
        .unwrap();
    assert!(shim_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&shim_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
    }

    if resolve_node_executable().is_some() {
        let bad = output_when_runnable(Command::new(&shim_path).args(["snapshot", "-i"])).await;
        assert!(!bad.status.success());

        let cfg_a = agent_device_config_path_for(tmp.path(), "local", Some("proj-a"));
        write_agent_device_config_for(
            &cfg_a,
            "http://127.0.0.1:9999",
            "tok",
            "local",
            Some("proj-a"),
        )
        .await
        .unwrap();

        // Write host config allowing proj-a.
        let device_cfg = tmp.path().join("device").join("config.json");
        std::fs::write(
            &device_cfg,
            r#"{"enableDeviceSupport":true,"enableAgentDeviceAccess":false,"projectAgentAccess":{"proj-a":true}}"#,
        )
        .unwrap();

        // An agent shell that carries ELECTRON_RUN_AS_NODE or not: agent-device and the shells it
        // starts never see it, so an Electron app (an app under test, VS Code) they start opens.
        for inherited in [false, true] {
            let mut command = Command::new(&shim_path);
            command
                .args([
                    "snapshot",
                    "--config",
                    &cfg_a.to_string_lossy(),
                    "--session",
                    "t3-abc",
                ])
                .env("AGENT_DEVICE_DAEMON_BASE_URL", "http://evil:1")
                .env("AGENT_DEVICE_DAEMON_AUTH_TOKEN", "leaked")
                .env("AGENT_DEVICE_CONFIG", "/tmp/override.json")
                .env_remove("ELECTRON_RUN_AS_NODE");
            if inherited {
                command.env("ELECTRON_RUN_AS_NODE", "1");
            }
            let good = output_when_runnable(&mut command).await;
            assert!(good.status.success());
            let seen: serde_json::Value = serde_json::from_slice(&good.stdout).unwrap();
            assert!(seen["baseUrl"].is_null());
            assert!(seen["token"].is_null());
            assert!(seen["cfg"].is_null());
            assert_eq!(seen["runAsNode"], false, "inherited: {inherited}");
            assert_eq!(seen["shell"], "absent", "inherited: {inherited}");
        }

        // Revoking proj-a in config.json immediately blocks the previously issued shim command.
        std::fs::write(
            &device_cfg,
            r#"{"enableDeviceSupport":true,"enableAgentDeviceAccess":false,"projectAgentAccess":{"proj-a":false}}"#,
        )
        .unwrap();
        let revoked = output_when_runnable(Command::new(&shim_path).args([
            "snapshot",
            "--config",
            &cfg_a.to_string_lossy(),
            "--session",
            "t3-abc",
        ]))
        .await;
        assert!(!revoked.status.success());
    }
}

/// `device.open` refreshes the shim on every agent open while agents may be running it, so the
/// published files are replaced by rename (a new inode), never rewritten in place, and an unchanged
/// shim is left untouched.
#[cfg(unix)]
#[tokio::test]
async fn shim_refresh_replaces_files_by_rename_and_skips_unchanged() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let entry = tmp.path().join("entry.mjs");
    let shim = ensure_agent_device_shim(tmp.path(), Path::new("/usr/bin/node-a"), &entry)
        .await
        .unwrap();
    let launcher = shim.with_file_name("agent-device-launcher.mjs");
    let inode = |p: &Path| std::fs::metadata(p).unwrap().ino();
    let (shim_ino, launcher_ino) = (inode(&shim), inode(&launcher));

    ensure_agent_device_shim(tmp.path(), Path::new("/usr/bin/node-a"), &entry)
        .await
        .unwrap();
    assert_eq!(
        inode(&shim),
        shim_ino,
        "unchanged shim must not be rewritten"
    );
    assert_eq!(inode(&launcher), launcher_ino);

    ensure_agent_device_shim(tmp.path(), Path::new("/usr/bin/node-b"), &entry)
        .await
        .unwrap();
    assert_ne!(inode(&shim), shim_ino, "changed shim must be a new file");
    assert_ne!(inode(&launcher), launcher_ino);
    assert!(std::fs::read_to_string(&shim).unwrap().contains("node-b"));
    assert_eq!(
        std::fs::metadata(&shim).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let leftovers: Vec<_> = std::fs::read_dir(shim.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
}

#[tokio::test]
async fn releaser_tracks_retries_failures_and_retires_on_close_or_reopen() {
    let releaser = AgentSessionReleaser::new();
    let s1 = DeviceSession {
        thread_id: "t1".to_owned(),
        host_id: "local".to_owned(),
        device_id: "SIM-1".to_owned(),
        platform: DevicePlatform::Ios,
        opened_at: "2026-12-03T00:00:00.000Z".to_owned(),
    };
    releaser.track(std::slice::from_ref(&s1), &[]);
    assert_eq!(releaser.pending_count(), 1);

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_fail = attempts.clone();
    let res = releaser
        .flush(
            "t1",
            || async { Vec::new() },
            move |_target| {
                let count = attempts_fail.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Err(DeviceError::operation_failed(
                        "close",
                        "command_failed",
                        "transient",
                        true,
                    ))
                }
            },
        )
        .await;
    assert!(res.is_err());
    assert_eq!(releaser.pending_count(), 1);

    let attempts_ok = attempts.clone();
    releaser
        .flush(
            "t1",
            || async { Vec::new() },
            move |_target| {
                let count = attempts_ok.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(AgentCloseResult::Closed)
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(releaser.pending_count(), 0);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);

    releaser.track(std::slice::from_ref(&s1), &[]);
    let reopened_calls = Arc::new(AtomicUsize::new(0));
    let calls_clone = reopened_calls.clone();
    let s1_clone = s1.clone();
    releaser
        .flush(
            "t1",
            move || {
                let s = s1_clone.clone();
                async move { vec![s] }
            },
            move |_| {
                let c = calls_clone.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Ok(AgentCloseResult::Closed)
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(reopened_calls.load(Ordering::SeqCst), 0);
    assert_eq!(releaser.pending_count(), 0);
}

#[test]
fn classify_agent_close_handles_all_outcomes() {
    assert_eq!(
        classify_agent_close(Some(0), r#"{"success":true}"#),
        AgentCloseOutcome::Closed
    );
    assert_eq!(
        classify_agent_close(
            Some(1),
            r#"{"success":false,"error":{"code":"SESSION_NOT_FOUND"}}"#
        ),
        AgentCloseOutcome::Absent
    );
    assert_eq!(
        classify_agent_close(
            Some(1),
            r#"{"success":false,"error":{"message":"Daemon is unavailable"}}"#
        ),
        AgentCloseOutcome::Unreachable
    );
    assert_eq!(
        classify_agent_close(Some(1), "not json"),
        AgentCloseOutcome::Failed
    );
}

#[tokio::test]
async fn close_resolves_project_scoped_config_without_legacy_host_config() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_a = agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some("proj-a"));
    write_agent_device_config_for(
        &cfg_a,
        "http://127.0.0.1:45555",
        "tok-a",
        LOCAL_DEVICE_HOST_ID,
        Some("proj-a"),
    )
    .await
    .unwrap();
    assert!(!agent_device_config_path(tmp.path(), LOCAL_DEVICE_HOST_ID).exists());

    // Resolves both via exact issued target path and via host metadata scan (restart case).
    let exact = resolve_agent_close_config(tmp.path(), LOCAL_DEVICE_HOST_ID, None, Some(&cfg_a))
        .await
        .unwrap();
    match exact {
        CloseConfigResolution::File(f) => assert_eq!(f.path(), cfg_a.as_path()),
        _ => panic!("expected issued project config file"),
    }
    let scanned = resolve_agent_close_config(tmp.path(), LOCAL_DEVICE_HOST_ID, None, None)
        .await
        .unwrap();
    match scanned {
        CloseConfigResolution::File(f) => assert_eq!(f.path(), cfg_a.as_path()),
        _ => panic!("expected scanned project config file"),
    }

    let Some(node) = resolve_node_executable() else {
        return;
    };

    let target = AgentSessionTarget::new("t-proj", LOCAL_DEVICE_HOST_ID, "SIM-PROJ-1");
    let expected_session =
        agent_device_session(&target.thread_id, &target.host_id, &target.device_id);
    let log_file = tmp.path().join("close-args.json");
    let fake_entry = tmp.path().join("fake-agent-device-close.mjs");
    std::fs::write(
        &fake_entry,
        format!(
            r#"import fs from "node:fs";
const args = process.argv.slice(2);
fs.writeFileSync({log_path}, JSON.stringify(args));
if (process.env.FAKE_CLOSE_FAIL === "1") {{
  process.stdout.write(JSON.stringify({{ success: false, error: {{ message: "boom" }} }}));
  process.exit(1);
}}
process.stdout.write(JSON.stringify({{ success: true }}));
"#,
            log_path = serde_json::to_string(&log_file.to_string_lossy().to_string()).unwrap(),
        ),
    )
    .unwrap();

    let releaser = AgentSessionReleaser::new();
    let session = DeviceSession {
        thread_id: target.thread_id.clone(),
        host_id: target.host_id.clone(),
        device_id: target.device_id.clone(),
        platform: DevicePlatform::Ios,
        opened_at: "2026-12-03T00:00:00.000Z".to_owned(),
    };
    releaser.record_target_config(&target, cfg_a.clone());
    releaser.track(std::slice::from_ref(&session), &[]);
    assert_eq!(releaser.pending_count(), 1);
    assert_eq!(releaser.target_config(&target), Some(cfg_a.clone()));

    let dir = tmp.path().to_path_buf();
    let releaser_ref = releaser.clone();
    releaser
        .flush(
            &target.thread_id,
            || async { Vec::new() },
            move |t| {
                let d = dir.clone();
                let n = node.clone();
                let e = fake_entry.clone();
                let issued = releaser_ref.target_config(&t);
                async move {
                    let CloseConfigResolution::File(file) =
                        resolve_agent_close_config(&d, &t.host_id, None, issued.as_deref()).await?
                    else {
                        panic!("expected resolved project config file");
                    };
                    run_close_agent_session_with_config(&d, &t, file, &n, &e).await
                }
            },
        )
        .await
        .unwrap();

    assert_eq!(releaser.pending_count(), 0);
    assert_eq!(releaser.target_config(&target), None);
    let logged_args: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(&log_file).unwrap()).unwrap();
    assert_eq!(
        logged_args,
        vec![
            "close".to_owned(),
            "--config".to_owned(),
            cfg_a.to_string_lossy().into_owned(),
            "--session".to_owned(),
            expected_session,
            "--json".to_owned(),
        ]
    );
}

#[tokio::test]
async fn close_falls_back_to_local_daemon_json_and_cleans_temp_file() {
    let tmp = tempfile::tempdir().unwrap();
    let daemon_dir = agent_device_state_dir(tmp.path());
    std::fs::create_dir_all(&daemon_dir).unwrap();
    let daemon_file = daemon_dir.join("daemon.json");

    // Live daemon fallback (no host/project config file on disk): writes 0600 temp config and cleans on drop.
    std::fs::write(
        &daemon_file,
        format!(
            r#"{{"httpPort":46666,"token":"live-tok","pid":{}}}"#,
            std::process::id()
        ),
    )
    .unwrap();
    let temp_path = {
        let resolved = resolve_agent_close_config(tmp.path(), LOCAL_DEVICE_HOST_ID, None, None)
            .await
            .unwrap();
        let CloseConfigResolution::File(file) = resolved else {
            panic!("expected live daemon fallback temp file");
        };
        let p = file.path().to_path_buf();
        assert!(p.is_file());
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(parsed["daemonBaseUrl"], "http://127.0.0.1:46666");
        assert_eq!(parsed["daemonAuthToken"], "live-tok");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        p
    };
    assert!(
        !temp_path.exists(),
        "temporary close config must be deleted on drop"
    );

    // Dead daemon record resolves as DaemonDead -> Absent.
    std::fs::write(
        &daemon_file,
        r#"{"httpPort":46666,"token":"dead-tok","pid":999999999}"#,
    )
    .unwrap();
    assert!(matches!(
        resolve_agent_close_config(tmp.path(), LOCAL_DEVICE_HOST_ID, None, None)
            .await
            .unwrap(),
        CloseConfigResolution::DaemonDead
    ));
}

#[tokio::test]
async fn close_prefers_host_owned_local_authority_over_project_config_under_revocation_race() {
    let tmp = tempfile::tempdir().unwrap();
    // Stale/revocable project config pointing at a dead/revoked proxy token.
    let cfg_a = agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some("proj-a"));
    write_agent_device_config_for(
        &cfg_a,
        "http://127.0.0.1:1",
        "revoked-proxy-tok",
        LOCAL_DEVICE_HOST_ID,
        Some("proj-a"),
    )
    .await
    .unwrap();

    // Host-owned in-memory authority MUST win over the project config so concurrent revocation
    // cannot fail local session cleanup.
    let host_ep = AgentDaemonEndpoint {
        base_url: "http://127.0.0.1:47777".to_owned(),
        token: "host-owned-secret".to_owned(),
        entry_path: tmp.path().join("agent-device.mjs"),
        node_path: PathBuf::from("/usr/bin/env"),
        version: Some("0.21.36".to_owned()),
        pid: Some(std::process::id()),
    };
    let tmp_ep_path = {
        let resolved = resolve_agent_close_config(
            tmp.path(),
            LOCAL_DEVICE_HOST_ID,
            Some(&host_ep),
            Some(&cfg_a),
        )
        .await
        .unwrap();
        let CloseConfigResolution::File(file) = resolved else {
            panic!("expected host-owned temp close config");
        };
        assert_ne!(file.path(), cfg_a.as_path());
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
        assert_eq!(parsed["daemonBaseUrl"], "http://127.0.0.1:47777");
        assert_eq!(parsed["daemonAuthToken"], "host-owned-secret");
        file.path().to_path_buf()
    };
    assert!(!tmp_ep_path.exists());

    // Without in-memory authority, live daemon.json ALSO wins over project config.
    let daemon_dir = agent_device_state_dir(tmp.path());
    std::fs::create_dir_all(&daemon_dir).unwrap();
    std::fs::write(
        daemon_dir.join("daemon.json"),
        format!(
            r#"{{"httpPort":48888,"token":"daemon-json-secret","pid":{}}}"#,
            std::process::id()
        ),
    )
    .unwrap();
    let tmp_dj_path = {
        let resolved =
            resolve_agent_close_config(tmp.path(), LOCAL_DEVICE_HOST_ID, None, Some(&cfg_a))
                .await
                .unwrap();
        let CloseConfigResolution::File(file) = resolved else {
            panic!("expected daemon.json temp close config");
        };
        assert_ne!(file.path(), cfg_a.as_path());
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
        assert_eq!(parsed["daemonBaseUrl"], "http://127.0.0.1:48888");
        assert_eq!(parsed["daemonAuthToken"], "daemon-json-secret");
        file.path().to_path_buf()
    };
    assert!(!tmp_dj_path.exists());
}
