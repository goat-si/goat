//! P3-U slice 1 acceptance on a real Mac: the host's typed goat-cu adapter drives TextEdit end
//! to end with the pinned driver, in the background, and the effect is checked on disk.
//!
//! Ignored by default: it needs a desktop session, the pinned driver at GOAT2_CUA_DRIVER
//! (scripts/fetch-cua-driver.sh) and Accessibility for the app that runs the test. Run with
//! `GOAT2_CUA_DRIVER=<path> cargo test -p goat2-host --test cua_live_textedit -- --ignored`.
//!
//! It never touches a TextEdit the person has open: it opens its own instance (`open -n`, no
//! window restoration) on a temp file, and quits only that pid.
#![cfg(target_os = "macos")]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use cua_driver_contract::{
    GetWindowStateInput, ListAppsInput, ListAppsOutput, ListWindowsInput, ListWindowsOutput,
    WindowStateOutput,
};
use goat2_host::cua::manifest::{ALLOWED_TOOLS, AdmittedApp, capability_manifest};
use goat2_host::cua::{CuaDriver, CuaError, DriverLaunch, PermissionStatus, pin};
use serde_json::{Value, json};

const TYPED: &str = "typed by GOAT 2 P3-U ";

/// The pid of the TextEdit instance started on `file`, polled for up to 10 s. Opened with
/// `open -n`, not the driver's launch_app: in 0.69.0-goat.1 launch_app keeps the driver's
/// desktop-input lease, so every later background input in that session is refused
/// desktop_busy (goat-si/goat-cu#338).
fn open_textedit(file: &Path) -> u32 {
    let status = Command::new("open")
        .args(["-n", "-g", "-a", "TextEdit"])
        .arg(file)
        .args(["--args", "-ApplePersistenceIgnoreState", "YES"])
        .status()
        .expect("open");
    assert!(status.success(), "open -n TextEdit failed: {status}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let out = Command::new("pgrep")
            .args(["-n", "-f", "TextEdit -ApplePersistenceIgnoreState YES"])
            .output()
            .expect("pgrep");
        if let Ok(pid) = String::from_utf8_lossy(&out.stdout).trim().parse() {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "TextEdit did not start within 10 s"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

/// Quits this test's TextEdit whatever happened (SIGTERM; the document is already saved or the
/// test failed anyway).
struct Reap(u32);
impl Drop for Reap {
    fn drop(&mut self) {
        if alive(self.0) {
            let _ = Command::new("kill").arg(self.0.to_string()).status();
        }
    }
}

/// Wait (up to 10 s) until the driver attests `pid` as TextEdit: before that, the manifest
/// cannot match the new process and the driver refuses it as outside the manifest.
async fn attested(driver: &CuaDriver, pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let apps: ListAppsOutput = driver.call(&ListAppsInput {}).await.expect("list_apps");
        if apps
            .apps
            .iter()
            .any(|a| a.pid == pid && a.bundle_id.as_deref() == Some("com.apple.TextEdit"))
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the driver never listed TextEdit {pid}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The window of `pid` whose accessibility tree has the document's text area, and the element
/// token of that text area (`<snapshot_id>:<row>`), polled for up to 10 s.
async fn text_area(driver: &CuaDriver, pid: u32) -> (u64, String, WindowStateOutput) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let windows: ListWindowsOutput = driver
            .call(&ListWindowsInput {
                pid: Some(pid),
                on_screen_only: None,
            })
            .await
            .expect("list_windows");
        for window in windows.windows {
            let input: GetWindowStateInput = serde_json::from_value(json!({
                "pid": pid, "window_id": window.window_id, "include_screenshot": false
            }))
            .unwrap();
            let Ok(state) = driver.call::<_, WindowStateOutput>(&input).await else {
                continue;
            };
            let tree = state.tree_markdown.clone().unwrap_or_default();
            let row = tree.lines().find_map(|line| {
                let rest = line.trim_start().strip_prefix("- [")?;
                let (row, tail) = rest.split_once(']')?;
                tail.trim_start()
                    .starts_with("AXTextArea")
                    .then(|| row.to_owned())
            });
            if let (Some(row), Some(snapshot)) = (row, state.snapshot_id.clone()) {
                return (window.window_id, format!("{snapshot}:{row}"), state);
            }
        }
        assert!(
            Instant::now() < deadline,
            "no TextEdit window with a text area within 10 s"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn effect(reply: &goat2_host::cua::ToolReply) -> &str {
    reply
        .structured
        .as_ref()
        .and_then(|s| s.get("effect"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// A background hotkey, retried (3 tries) only while the driver says nothing was sent
/// (`dispatched: false`, `keys_sent: false`): its menu read can come back incomplete right
/// after an edit, and it then asks to retry.
async fn hotkey(
    driver: &CuaDriver,
    pid: u32,
    window_id: u64,
    keys: [&str; 2],
) -> goat2_host::cua::ToolReply {
    let args =
        json!({"pid": pid, "window_id": window_id, "keys": keys, "delivery_mode": "background"});
    let mut tries = 0;
    loop {
        tries += 1;
        match driver.call_raw("hotkey", args.clone()).await {
            Ok(reply) => return reply,
            Err(CuaError::Tool {
                structured: Some(s),
                ..
            }) if tries < 3
                && s.get("dispatched") == Some(&json!(false))
                && s.get("keys_sent") == Some(&json!(false)) =>
            {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(error) => panic!("hotkey {keys:?} after {tries} tries: {error:?}"),
        }
    }
}

#[tokio::test]
#[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
async fn textedit_types_and_saves_in_the_background_through_the_typed_adapter() {
    let state = tempfile::tempdir().unwrap();
    let launch = DriverLaunch::from_env(state.path().join("cua"))
        .expect("set GOAT2_CUA_DRIVER to the pinned cua-driver (scripts/fetch-cua-driver.sh)");
    // This probe calls the driver's hotkey directly; GOAT itself sends chords with press_key, so
    // its own manifest leaves hotkey out.
    let tools: Vec<&str> = ALLOWED_TOOLS.iter().copied().chain(["hotkey"]).collect();
    let manifest = capability_manifest(
        &[AdmittedApp::BundleId("com.apple.TextEdit".into())],
        Some(&tools),
    );
    let driver = CuaDriver::start(&launch, &manifest)
        .await
        .expect("driver starts");
    assert_eq!(driver.version(), pin::DRIVER_VERSION);

    // Accessibility is all this test needs (no screenshots are asked for). Run from a terminal or
    // an agent shell, the driver is often its own responsible process, so the grants it reports
    // are not provably an app's (the product refuses that case: permissions.rs); the test only
    // records it.
    let permissions: PermissionStatus = serde_json::from_value(
        driver
            .call_raw("check_permissions", json!({}))
            .await
            .expect("check_permissions")
            .structured
            .expect("structured permissions"),
    )
    .unwrap();
    let host = goat2_host::cua::HostTcc::current();
    eprintln!(
        "host-attributed grants: {} (this process: {host:?}, driver responsible: {:?})",
        permissions.host_attributed(&host),
        permissions
            .source
            .as_ref()
            .and_then(|s| s.get("responsible_pid"))
    );
    assert!(
        permissions.accessibility,
        "grant Accessibility to the app running this test"
    );

    // A tool outside the manifest is refused by the host before anything is sent.
    assert!(matches!(
        driver.call_raw("clipboard_read", json!({})).await,
        Err(CuaError::NotAllowed { .. })
    ));

    let file = state.path().join("goat2-cua-slice1.txt");
    std::fs::write(&file, "before\n").unwrap();
    let pid = open_textedit(&file);
    let _reap = Reap(pid);
    attested(&driver, pid).await;

    let (window_id, token, before) = text_area(&driver, pid).await;
    assert_eq!(before.pid, pid);

    // No ui_tree_revision: 0.69.0-goat.1 refuses the revision get_window_state just returned
    // as stale_revision/no_revision (goat-si/goat-cu#339); the field is optional.
    let typed = driver
        .call_raw(
            "type_text",
            json!({"pid": pid, "window_id": window_id, "element_token": token,
                   "text": TYPED, "delivery_mode": "background"}),
        )
        .await
        .expect("type_text");
    assert_eq!(effect(&typed), "confirmed", "{:?}", typed.structured);

    let saved = hotkey(&driver, pid, window_id, ["cmd", "s"]).await;
    assert_eq!(effect(&saved), "confirmed", "{:?}", saved.structured);

    // The effect, on disk: the driver's confirmation is checked against the file itself.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(&file).unwrap();
        if text.contains(TYPED) {
            assert!(text.contains("before"), "{text:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "saved file never got the text: {text:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Quit cooperatively; the document is saved, so no prompt can appear.
    hotkey(&driver, pid, window_id, ["cmd", "q"]).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(
            Instant::now() < deadline,
            "TextEdit {pid} did not quit within 10 s"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    driver.shutdown().await;
}
