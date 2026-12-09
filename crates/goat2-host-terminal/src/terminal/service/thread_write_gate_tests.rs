use super::hc_process::format_start_core_stderr;
use super::*;

/// #48: the TUI marker is created only through the thread store's write gate.
#[test]
fn the_tui_marker_is_created_only_through_the_thread_write_gate() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("threads").join("t");
    std::fs::create_dir_all(&folder).unwrap();
    let terminals = TerminalService::new(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: dir.path().join("hc.sock"),
        hc_program: None,
        history_lines: 10,
        history_bytes: 1024,
    });
    let allow = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let gate_allow = allow.clone();
    terminals.set_thread_write_gate(Arc::new(move |_thread: &str, write: &mut dyn FnMut()| {
        if gate_allow.load(std::sync::atomic::Ordering::SeqCst) {
            write();
            true
        } else {
            false
        }
    }));
    assert!(terminals.create_tui_marker("t").is_err());
    assert!(!folder.join(".terminal-tui").exists());
    allow.store(true, std::sync::atomic::Ordering::SeqCst);
    terminals.create_tui_marker("t").unwrap();
    assert!(folder.join(".terminal-tui").is_file());
    // Removal goes through the gate too: refused, the marker stays (review R1).
    allow.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(terminals.remove_tui_marker("t").is_err());
    assert!(folder.join(".terminal-tui").is_file());
    allow.store(true, std::sync::atomic::Ordering::SeqCst);
    terminals.remove_tui_marker("t").unwrap();
    assert!(!folder.join(".terminal-tui").exists());
    // A removed thread folder is never made again.
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(terminals.create_tui_marker("t").is_err());
    assert!(!folder.exists());
}

#[test]
fn format_start_core_stderr_extracts_json_message_and_hint() {
    assert_eq!(
        format_start_core_stderr(
            r#"{"error":{"message":"core is running elevated","hint":"restart GOAT 2 at matching elevation"}}"#
        ),
        "core is running elevated (restart GOAT 2 at matching elevation)"
    );
    assert_eq!(
        format_start_core_stderr(r#"{"error":{"message":"already running","hint":""}}"#),
        "already running"
    );
    assert_eq!(
        format_start_core_stderr(
            r#"{"jsonrpc":"2.0","error":{"code":-32000,"message":"bad session","data":{"hint":"use letters"}}}"#
        ),
        "bad session (use letters)"
    );
    assert_eq!(
        format_start_core_stderr("  plain stderr error\n"),
        "plain stderr error"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn permission_denied_propagates_without_pruning_sessions_or_spawning_hc() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("elevated.sock");
    let _listener = tokio::net::UnixListener::bind(&sock).unwrap();
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();

    let sentinel_marker = dir.path().join("hc-was-spawned");
    let fake_hc = dir.path().join("fake-hc");
    std::fs::write(
        &fake_hc,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", sentinel_marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake_hc, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Seed terminal-sessions.json to prove reap_orphan_terminals does NOT treat
    // PermissionDenied as "no daemon listening / rebooted" and prune persisted sessions.
    let persisted = serde_json::json!([{
        "address": "t1",
        "threadId": "thr_1",
        "cwd": dir.path().display().to_string(),
    }]);
    std::fs::write(
        dir.path().join(SESSIONS_FILE),
        serde_json::to_vec(&persisted).unwrap(),
    )
    .unwrap();

    let service = TerminalService::new(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: sock.clone(),
        hc_program: Some(fake_hc),
        history_lines: 100,
        history_bytes: 1024,
    });

    let reap_err = service.reap_orphan_terminals(|_| true).await.unwrap_err();
    assert!(
        matches!(reap_err, TerminalError::Core(HcError::PermissionDenied(_))),
        "reap_orphan_terminals must propagate PermissionDenied, got {reap_err:?}"
    );
    assert!(
        service.has_persisted_sessions(),
        "PermissionDenied must not prune terminal-sessions.json"
    );

    let under_err = service.terminals_under_path(dir.path()).await.unwrap_err();
    assert!(
        matches!(under_err, TerminalError::Core(HcError::PermissionDenied(_))),
        "terminals_under_path must propagate PermissionDenied, got {under_err:?}"
    );

    let open_err = service
        .open("thr_1", &dir.path().display().to_string(), vec![], 80, 24)
        .await
        .unwrap_err();
    assert!(
        matches!(open_err, TerminalError::Core(HcError::PermissionDenied(_))),
        "open must fail fast with PermissionDenied, got {open_err:?}"
    );
    assert!(
        !sentinel_marker.exists(),
        "PermissionDenied must not spawn hc server start"
    );

    let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
}
