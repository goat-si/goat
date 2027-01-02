//! Proof for first-run `npx`/`uvx` non-blocking startup grace replies in `lazy-stdio`.

#![cfg(unix)]

use std::ffi::OsString;
use std::time::Duration;

use goat2_acp_mcp_bridge::lazy_stdio::{DEFAULT_PACKAGE_STARTUP_GRACE, is_package_runner_launcher};

#[test]
fn package_runner_detection_and_eight_second_default_grace() {
    assert_eq!(DEFAULT_PACKAGE_STARTUP_GRACE, Duration::from_secs(8));
    assert!(is_package_runner_launcher(
        std::ffi::OsStr::new("npx"),
        &[
            OsString::from("-y"),
            OsString::from("@modelcontextprotocol/server")
        ]
    ));
    assert!(is_package_runner_launcher(
        std::ffi::OsStr::new("/usr/local/bin/uvx"),
        &[OsString::from("mcp-server-fetch")]
    ));
    assert!(is_package_runner_launcher(
        std::ffi::OsStr::new("uv"),
        &[
            OsString::from("tool"),
            OsString::from("run"),
            OsString::from("mcp-srv")
        ]
    ));
    assert!(!is_package_runner_launcher(
        std::ffi::OsStr::new("node"),
        &[OsString::from("server.js")]
    ));
    assert!(!is_package_runner_launcher(
        std::ffi::OsStr::new("python3"),
        &[OsString::from("server.py")]
    ));
}

#[tokio::test]
async fn first_run_npx_slow_start_replies_non_blockingly_and_keeps_download_alive() {
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::Command;

    let dir = tempfile::tempdir().unwrap();
    let gate_file = dir.path().join("download-done");
    let started_file = dir.path().join("child-started");
    let ready_file = dir.path().join("init-answered");
    // Name the fake script `npx` so `is_package_runner_launcher` classifies it as an npx launch.
    let fake_npx = dir.path().join("npx");
    let script = format!(
        r#"#!/bin/sh
touch "{}"
while [ ! -f "{}" ]; do
    sleep 0.01
done
while IFS= read -r line; do
    case "$line" in
        *'"method":"initialize"'*)
            id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
            printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"fake-npx","version":"1.0"}}}}}}\n' "$id"
            ;;
        *'"method":"notifications/initialized"'*)
            touch "{}"
            ;;
        *'"method":"tools/list"'*)
            id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
            printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"echo","inputSchema":{{"type":"object"}}}}]}}}}\n' "$id"
            ;;
        *'"method":"tools/call"'*)
            id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
            printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"ready-ok"}}],"isError":false}}}}\n' "$id"
            ;;
    esac
done
"#,
        started_file.display(),
        gate_file.display(),
        ready_file.display()
    );
    std::fs::write(&fake_npx, script).unwrap();
    std::fs::set_permissions(&fake_npx, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Seed an initialized cache so `tools/call` triggers `Phase::Starting` replay on cold download.
    let cache = dir.path().join("cache.json");
    let init_params = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}});
    let init_result = json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake-npx", "version": "1.0"}});
    std::fs::write(
        &cache,
        json!({
            "version": 2,
            "initializeParams": init_params,
            "initializeResult": init_result,
            "toolsList": {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}
        })
        .to_string(),
    )
    .unwrap();
    let spool = dir.path().join("events.jsonl");

    let mut child = Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"))
        .args([
            "lazy-stdio",
            "--idle-secs",
            "60",
            "--start-timeout-ms",
            "15000",
            "--startup-grace-ms",
            "200",
            "--cache",
            cache.to_str().unwrap(),
            "--server-name",
            "pkg-demo",
            "--events-spool",
            spool.to_str().unwrap(),
            "--",
            fake_npx.to_str().unwrap(),
            "-y",
            "demo-pkg",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    async fn send(stdin: &mut tokio::process::ChildStdin, v: Value) {
        let mut s = v.to_string();
        s.push('\n');
        stdin.write_all(s.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
    }

    // Cached initialize returns immediately.
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": init_params}),
    )
    .await;
    let init_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let init_reply: Value = serde_json::from_str(&init_line).unwrap();
    assert_eq!(init_reply["id"], 1);

    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;

    // First tools/call spawns `npx` which blocks on `gate_file` simulating a slow package download.
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "echo", "arguments": {}}}),
    )
    .await;

    // Wait for both the non-blocking notification AND the non-blocking grace reply for id=2.
    let mut saw_notice = false;
    let mut grace_reply: Option<Value> = None;
    for _ in 0..4 {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let msg: Value = serde_json::from_str(&line).unwrap();
        if msg.get("method").and_then(Value::as_str) == Some("notifications/message") {
            saw_notice = true;
        } else if msg.get("id") == Some(&json!(2)) {
            grace_reply = Some(msg);
            break;
        }
    }
    assert!(saw_notice, "expected non-blocking startup notification");
    let grace = grace_reply.expect("expected non-blocking grace reply for tools/call");
    assert_eq!(grace["result"]["isError"], false);
    assert_eq!(grace["result"]["structuredContent"]["status"], "starting");
    assert_eq!(grace["result"]["structuredContent"]["nonBlocking"], true);

    // Release the fake package download — the SAME child completes initialize and receives
    // `notifications/initialized`, proving it was NOT killed at the grace deadline.
    std::fs::write(&gate_file, b"ok").unwrap();
    let wait_ready = tokio::time::timeout(Duration::from_secs(10), async {
        while !ready_file.exists() {
            // discipline-allow: test-fixed-sleep bounded poll waiting for fake child ready file
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        wait_ready.is_ok(),
        "fake npx child did not finish initialize"
    );

    // Once background initialize completes, a subsequent tools/call runs normally against the warm child.
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "echo", "arguments": {}}}),
    )
    .await;
    let ready_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ready_msg: Value = serde_json::from_str(&ready_line).unwrap();
    assert_eq!(ready_msg["id"], 3);
    assert_eq!(
        ready_msg["result"]["content"][0]["text"], "ready-ok",
        "child must stay alive past startup grace and serve subsequent calls once ready"
    );

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}
