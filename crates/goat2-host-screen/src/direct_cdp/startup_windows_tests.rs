//! Browser starts on Windows that never get ready end on time and leave nothing behind.

use super::*;
use crate::direct_cdp::browser::{Browser, BrowserOptions};
use crate::direct_cdp::egress::AgentPolicy;
use std::sync::Arc;

/// A batch file in the browser's place. It notes its profile folder and starts a child that keeps "held" open for as
/// long as it runs. "ready" is the port it says it listens on in the profile folder.
fn stuck_browser(dir: &Path, ready: Option<u16>) -> PathBuf {
    let mut lines = vec![
        "@echo off".to_owned(),
        ":next".to_owned(),
        r#"set "arg=%~1""#.to_owned(),
        r#"if "%arg:~0,16%"=="--user-data-dir=" goto found"#.to_owned(),
        // The first argument on, so that %0 stays this file.
        "shift /1".to_owned(),
        "goto next".to_owned(),
        ":found".to_owned(),
        r#"set "profile=%arg:~16%""#.to_owned(),
        r#"(echo %profile%)> "%~dp0profile""#.to_owned(),
    ];
    if let Some(port) = ready {
        lines.push(format!(
            r#"(echo {port}& echo /devtools/browser/stuck)> "%profile%\DevToolsActivePort""#
        ));
    }
    lines.push(r#"ping -n 300 127.0.0.1 > "%~dp0held""#.to_owned());
    let program = dir.join("browser.cmd");
    std::fs::write(&program, lines.join("\r\n") + "\r\n").unwrap();
    program
}

/// The whole tree is gone when nothing holds the child's file, and so is the profile folder.
async fn assert_nothing_is_left(dir: &Path) {
    let profile = std::fs::read_to_string(dir.join("profile")).expect("the fake browser ran");
    let profile = PathBuf::from(profile.trim());
    let name = profile.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("goat2-cdp-"), "{name}");
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let mut held = true;
    for _ in 0..200 {
        held = held && std::fs::remove_file(dir.join("held")).is_err();
        if !held && !profile.exists() {
            return;
        }
        tick.tick().await;
    }
    panic!("left: child {held}, profile {}", profile.exists());
}

#[tokio::test]
async fn a_browser_that_never_gets_ready_ends_after_25_seconds_with_its_tree() {
    let dir = tempfile::tempdir().unwrap();
    let options = BrowserOptions {
        executable: stuck_browser(dir.path(), None),
        sandbox: true,
        allow_loopback: false,
        policy: Arc::new(|| AgentPolicy {
            agent_access: true,
            blocked_hosts: Vec::new(),
            capture_redaction: None,
        }),
        max_tabs_per_thread: 1,
        max_tabs_total: 1,
        ws_guard: WsInstanceGuard::new(),
        origin_grants: crate::direct_cdp::origin_grants::OriginGrantTable::new(),
        state_seal_key: None,
        state_consents: crate::direct_cdp::state_handoff::StateHandoffConsentRegistry::new(),
        profile_mode: ProfileMode::Ephemeral,
        virtual_screen: false,
    };
    let started = std::time::Instant::now();
    // The caller would wait longer.
    let deadline = Instant::now() + Duration::from_secs(45);
    let launched = Browser::launch(&options, "test".to_owned(), deadline).await;
    let took = started.elapsed();
    let error = launched.unwrap_err();
    assert!(matches!(error, LaunchError::Timeout), "{error}");
    let expected = Duration::from_secs(20)..Duration::from_secs(30);
    assert!(expected.contains(&took), "{took:?}");
    assert_nothing_is_left(dir.path()).await;
}

/// The start of the program itself goes on when nobody waits for it any more. What it brought up by then is ended.
#[tokio::test]
async fn a_browser_that_starts_too_late_is_ended_as_well() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(stuck_browser(dir.path(), None));
    let held = dir.path().join("held");
    let (given_up, wait_for_it) = std::sync::mpsc::channel::<()>();
    let (tell, told) = tokio::sync::oneshot::channel();
    let start = move || {
        let process = BrowserProcess::start(&spec)?;
        let _ = wait_for_it.recv_timeout(Duration::from_secs(10));
        let _ = tell.send(());
        Ok(process)
    };
    let deadline = Instant::now() + Duration::from_secs(1);
    let error = BrowserProcess::started_by(deadline, start)
        .await
        .unwrap_err();
    assert!(matches!(error, LaunchError::Timeout), "{error}");
    // The caller is gone and the whole tree runs before the start is over.
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    for _ in 0..160 {
        if held.exists() {
            break;
        }
        tick.tick().await;
    }
    assert!(held.exists(), "the fake browser never ran");
    given_up.send(()).unwrap();
    told.await.unwrap();
    assert_nothing_is_left(dir.path()).await;
}

/// A start that waited for a thread until its time was over does not happen any more.
#[tokio::test]
async fn a_start_whose_turn_comes_too_late_does_not_happen() {
    let (tell, told) = tokio::sync::oneshot::channel::<()>();
    let start = move || {
        let _ = tell.send(());
        Err(LaunchError::Spawn)
    };
    let error = BrowserProcess::started_by(Instant::now(), start)
        .await
        .unwrap_err();
    assert!(matches!(error, LaunchError::Timeout), "{error}");
    assert!(told.await.is_err(), "it started");
}

/// Connecting to a browser that takes the connection and then says nothing is part of the start.
#[tokio::test]
async fn a_silent_devtools_port_does_not_extend_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = silent.local_addr().unwrap().port();
    let spec = spec(stuck_browser(dir.path(), Some(port)));
    let deadline = Instant::now() + Duration::from_secs(4);
    let error = BrowserProcess::launch(&spec, deadline).await.unwrap_err();
    let late = Instant::now().saturating_duration_since(deadline);
    assert!(matches!(error, LaunchError::Timeout), "{error}");
    assert!(late < Duration::from_millis(1500), "{late:?} late");
    assert_nothing_is_left(dir.path()).await;
}
