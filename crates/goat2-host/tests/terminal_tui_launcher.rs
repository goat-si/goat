//! The real `goat2-host --terminal-tui` launcher, as herdr-core runs it for a session's terminal
//! UI: it reads the relayed environment from the one-use socket and execs the CLI with it.
#![cfg(unix)]

use std::ffi::OsString;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

#[test]
fn launcher_reads_the_relayed_environment_and_execs_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let relay = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let env: Vec<(OsString, OsString)> = vec![
            ("GOAT2_TUI_RELAYED".into(), "relayed-value".into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];
        stream
            .write_all(&serde_json::to_vec(&env).unwrap())
            .unwrap();
    });
    // The argv goat2-host gives herdr-core: launcher flag, then the CLI and its arguments.
    let output = Command::new(env!("CARGO_BIN_EXE_goat2-host"))
        .args(["--terminal-tui", "/usr/bin/env"])
        .env("GOAT2_TERMINAL_LAUNCH_SOCKET", &socket)
        .env("GOAT2_TUI_PARENT_ONLY", "must-not-reach-the-cli")
        .env("TERM", "xterm-ghostty")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "launcher failed ({}): {stderr}",
        output.status
    );
    relay.join().unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        lines.contains(&"GOAT2_TUI_RELAYED=relayed-value"),
        "{stdout}"
    );
    assert!(lines.contains(&"PATH=/usr/bin:/bin"), "{stdout}");
    // The terminal's own variables come from hc's environment; nothing else from it does.
    assert!(lines.contains(&"TERM=xterm-ghostty"), "{stdout}");
    assert!(!stdout.contains("GOAT2_TUI_PARENT_ONLY"), "{stdout}");
    assert!(!stdout.contains("GOAT2_TERMINAL_LAUNCH_SOCKET"), "{stdout}");
}

#[test]
fn launcher_without_a_relay_fails_without_starting_a_host() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_goat2-host"))
        .args(["--terminal-tui", "/usr/bin/env"])
        .env("GOAT2_TERMINAL_LAUNCH_SOCKET", dir.path().join("absent"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(output.stdout.is_empty());
    assert!(
        stderr.contains("Could not launch the session's terminal UI"),
        "{stderr}"
    );
}
