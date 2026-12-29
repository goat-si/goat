use super::*;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;

const STATUS: &[&str] = &["auth", "status"];

// Simulate redemption and persistence on opposite sides of an explicit release signal.
async fn rotation(control: bool, cancel: bool) {
    let home = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(home.path().join("ready")).unwrap();
    let options = LaunchOptions {
        binary: home.path().join("claude"),
        env: vec![
            (
                "CLAUDE_CONFIG_DIR".into(),
                home.path().display().to_string(),
            ),
            ("HOME".into(), home.path().display().to_string()),
            ("CLAUDE_CODE_USE_BEDROCK".into(), String::new()),
            ("CLAUDE_CODE_USE_VERTEX".into(), String::new()),
            ("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()),
        ],
        ..Default::default()
    };
    let script = format!(
        r#"#!/usr/bin/env python3
import os, socket, sys
from pathlib import Path
if sys.argv[1:] == ["--version"]:
    print("2.1.348 (Claude Code)")
    sys.exit()
home = Path(os.environ["CLAUDE_CONFIG_DIR"])
if sys.argv[1:] == ["auth", "logout"]:
    (home / "logged-out").touch()
    sys.exit()
if not {control_py} and sys.argv[1:] != ["auth", "status"]:
    # Let probe_with_usage's speculative initialize exit quickly so only `auth status`
    # (which starts after `--version` completes) holds the rotation lock and signals `ready`.
    sys.exit(1)
if (home / "started").exists():
    print('{{"loggedIn":true}}' if (home / "saved").exists() else '{{"loggedIn":false}}')
    sys.exit()
(home / "started").touch()
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(30)
    s.connect(str(home / "ready"))
    if s.recv(1) == b'y':
        (home / "saved").touch()
        s.sendall(b's')
"#,
        control_py = if control { "True" } else { "False" },
    );
    install_fake_cli(&options.binary, &script);
    let first = options.clone();
    let task = tokio::spawn(async move {
        if control {
            let result =
                probe_control_initialize_and_usage(&first, true, PROBE_TIMEOUT, None).await;
            assert!(result.init.is_none());
            assert!(matches!(result.usage, Some(Err(UsageProbeError::TimedOut))));
        } else {
            let result = probe_with_usage(&first, &ProviderInstanceId::new("claudeAgent")).await;
            assert_eq!(result.probe.auth.status, ServerProviderAuthStatus::Unknown);
            assert_eq!(result.probe.status, ServerProviderState::Warning);
            assert!(matches!(result.usage, ProbeUsageUpdate::Unchanged));
            assert!(result.model_routes.is_none());
        }
    });
    let (mut signal, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .unwrap()
        .unwrap();

    // Start another check while the original caller is still waiting.
    let concurrent = run_output_with_timeout(&options, STATUS, Duration::from_millis(250)).await;
    tokio::time::pause();
    if cancel {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    } else {
        tokio::time::advance(PROBE_TIMEOUT + Duration::from_secs(2)).await;
        task.await.unwrap();
    }
    tokio::time::resume();

    // A second caller must exhaust its budget without running another status child.
    let blocked = run_output_with_timeout(&options, STATUS, Duration::from_millis(250)).await;
    let target = goat2_engine_api::ProviderTarget {
        instance_id: "claudeAgent".into(),
        launch: None,
        home: Some(home.path().to_owned()),
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let flows = crate::auth::AuthFlows::default();
    let logout =
        tokio::time::timeout(Duration::from_millis(250), flows.logout(&options, &target)).await;
    let release = signal.write_all(b"y").await;
    assert!(
        !matches!(logout, Ok(Ok(_))),
        "logout succeeded before persistence"
    );
    assert!(!home.path().join("logged-out").exists());
    assert!(concurrent.unwrap_err().contains("timed out"));
    assert!(blocked.unwrap_err().contains("timed out"));
    release.unwrap();
    assert_eq!(signal.read_u8().await.unwrap(), b's');
    let (_, stdout) = run(&options, STATUS).await.unwrap();
    assert_eq!(
        parse_auth_status(&stdout).status,
        ServerProviderAuthStatus::Authenticated
    );
    flows.logout(&options, &target).await.unwrap();
    assert!(home.path().join("logged-out").exists());
}

#[tokio::test]
async fn status_timeout_keeps_rotation_exclusive() {
    rotation(false, false).await;
}

#[tokio::test]
async fn cancelled_status_keeps_rotation_exclusive() {
    rotation(false, true).await;
}

#[tokio::test]
async fn control_timeout_keeps_rotation_exclusive() {
    rotation(true, false).await;
}

#[tokio::test]
async fn cancelled_control_keeps_rotation_exclusive() {
    rotation(true, true).await;
}

#[tokio::test]
async fn hung_control_child_releases_rotation_lock_after_drain_timeout() {
    let home = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(home.path().join("ready")).unwrap();
    let options = LaunchOptions {
        binary: home.path().join("claude"),
        env: vec![
            (
                "CLAUDE_CONFIG_DIR".into(),
                home.path().display().to_string(),
            ),
            ("HOME".into(), home.path().display().to_string()),
            ("CLAUDE_CODE_USE_BEDROCK".into(), String::new()),
            ("CLAUDE_CODE_USE_VERTEX".into(), String::new()),
            ("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()),
        ],
        ..Default::default()
    };
    install_fake_cli(
        &options.binary,
        r#"#!/usr/bin/env python3
import os, socket, sys
from pathlib import Path
if sys.argv[1:] == ["--version"]:
    print("2.1.348 (Claude Code)")
    sys.exit()
home = Path(os.environ["CLAUDE_CONFIG_DIR"])
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(30)
    s.connect(str(home / "ready"))
    # Ignore stdin EOF and hang until terminated by drain timeout.
    s.recv(1)
"#,
    );

    let first = options.clone();
    let task = tokio::spawn(async move {
        let result = probe_control_initialize_and_usage(&first, true, PROBE_TIMEOUT, None).await;
        assert!(result.init.is_none());
        assert!(matches!(result.usage, Some(Err(UsageProbeError::TimedOut))));
    });

    // Wait for child to prove startup via Unix socket before advancing virtual time.
    let (mut signal, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .unwrap()
        .unwrap();

    tokio::time::pause();
    tokio::time::advance(PROBE_TIMEOUT + Duration::from_secs(1)).await;
    task.await.unwrap();
    // Yield so the spawned drain task starts and arms its drain timeout.
    tokio::task::yield_now().await;
    tokio::time::advance(control::CONTROL_DRAIN_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();

    // Rotation lock must now be released and the hung child terminated (socket EOF).
    let permit = crate::probe::rotation::acquire(
        &options,
        tokio::time::Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert!(
        permit.is_some(),
        "rotation lock must be released after bounded drain timeout"
    );
    drop(permit);

    let eof = tokio::time::timeout(Duration::from_secs(3), signal.read_u8())
        .await
        .expect("hung child socket must close after cleanup");
    assert!(eof.is_err(), "hung child must be terminated (EOF)");
}
