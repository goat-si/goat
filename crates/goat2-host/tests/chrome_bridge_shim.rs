//! Integration tests for `goat2-host --chrome-native-host` and `goat2-host chrome-bridge`.

use goat2_host_testkit as _;

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_host_screen::chrome_bridge::framing::read_frame_sync;
use goat2_host_screen::chrome_bridge::{MAX_HOST_FRAME_BYTES, NATIVE_HOST_FLAG};

const VALID_ORIGIN: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";

fn host_bin() -> &'static str {
    env!("CARGO_BIN_EXE_goat2-host")
}

#[test]
fn chrome_native_host_rejects_invalid_origin_immediately() {
    let out = Command::new(host_bin())
        .args([NATIVE_HOST_FLAG, "chrome-extension://invalid-origin/"])
        .env_remove("GOAT2_HOST_TOKEN")
        .env_remove("GOAT2_HOST_PORT")
        .output()
        .expect("run goat2-host --chrome-native-host");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stdout.is_empty(),
        "stdout must stay completely empty on error"
    );
}

#[test]
fn chrome_native_host_emits_host_status_false_and_exits_promptly_on_stdin_eof() {
    let tmp = tempfile::Builder::new()
        .prefix("g2shim-")
        .tempdir()
        .expect("tempdir");

    let mut child = Command::new(host_bin())
        .args([
            NATIVE_HOST_FLAG,
            "--data-dir",
            tmp.path().to_str().expect("utf8 path"),
            VALID_ORIGIN,
        ])
        .env("GOAT2_DATA_DIR", tmp.path())
        .env_remove("GOAT2_HOST_TOKEN")
        .env_remove("GOAT2_HOST_PORT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn shim");

    // Wait for the child to prove it started by emitting the initial 4B LE host_status frame.
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let frame = read_frame_sync(&mut stdout, MAX_HOST_FRAME_BYTES).expect("read host_status frame");
    let parsed: serde_json::Value = serde_json::from_slice(&frame).expect("parse host_status JSON");
    assert_eq!(parsed["v"], 1);
    assert_eq!(parsed["t"], "host_status");
    assert_eq!(parsed["running"], false);

    // Close stdin and verify prompt exit after child proved startup.
    drop(child.stdin.take());
    let close_at = Instant::now();
    let status = child.wait().expect("wait shim");
    let elapsed = close_at.elapsed();
    assert!(
        status.success(),
        "expected exit 0 on stdin EOF, got {status:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "shim took too long ({elapsed:?}) to exit after stdin EOF"
    );

    let mut trailing = Vec::new();
    let _ = stdout.read_to_end(&mut trailing);
}

#[test]
fn chrome_bridge_cli_doctor_and_status_json_work_on_scratch_data_dir() {
    let tmp = tempfile::Builder::new()
        .prefix("g2cli-")
        .tempdir()
        .expect("tempdir");

    let out = Command::new(host_bin())
        .args([
            "chrome-bridge",
            "doctor",
            "--data-dir",
            tmp.path().to_str().expect("utf8 path"),
            "--json",
        ])
        .env("HOME", tmp.path())
        .env("GOAT2_DATA_DIR", tmp.path())
        .env_remove("GOAT2_HOST_TOKEN")
        .env_remove("GOAT2_HOST_PORT")
        .output()
        .expect("run chrome-bridge doctor");

    let parsed: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("doctor emits valid JSON");
    assert_eq!(parsed["command"], "doctor");
    assert!(parsed["diagnostics"].is_array());
}
