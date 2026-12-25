//! Companion phones next to a running sidecar: it never hears about them.

use std::sync::Mutex as StdMutex;

use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;
use crate::{CommandTarget, MockPhoneDriver, is_companion_id};

const COMPANION: &str = "bridge-0123456789abcdef";

type Heard = Arc<StdMutex<Vec<String>>>;

/// A sidecar that lists `devices` and remembers every request it got.
fn sidecar(dir: &std::path::Path, devices: Value) -> (Goat2PhoneAdapter, Heard) {
    let sock = dir.join("sidecar.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let heard = Heard::default();
    let log = heard.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            log.lock().unwrap().push(line.clone());
            let request: Value = serde_json::from_str(&line).unwrap();
            let result = match request["method"].as_str().unwrap_or_default() {
                "devices" | "list_devices" => json!({ "devices": devices }),
                _ => json!({ "controlEpoch": 1, "stopped": true }),
            };
            let answer = json!({ "id": request["id"], "ok": true, "result": result });
            let _ = write.write_all(format!("{answer}\n").as_bytes()).await;
        }
    });
    (Goat2PhoneAdapter::with_sidecar_socket(&sock), heard)
}

async fn connect(adapter: &Goat2PhoneAdapter) -> Arc<MockPhoneDriver> {
    let driver = Arc::new(MockPhoneDriver::new(COMPANION));
    driver.set_locked(false);
    adapter
        .register_companion(driver.descriptor(), driver.clone())
        .await;
    driver
}

#[test]
fn only_the_hosts_own_ids_are_companion_ids() {
    assert!(is_companion_id(COMPANION));
    for other in [
        "bridge-0123",
        "bridge-0123456789abcdeg",
        "R5CT12345AB",
        "emulator-5554",
        "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB",
    ] {
        assert!(!is_companion_id(other), "{other}");
    }
}

#[tokio::test]
async fn an_observation_without_a_picture_says_why_and_keeps_its_elements() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, _) = sidecar(dir.path(), json!([]));
    let driver = connect(&adapter).await;
    for (code, reason) in [
        ("screen_covered", "screen_covered"),
        ("screenshot_unsupported", "screenshot_unsupported"),
        ("anything else", "screenshot_failed"),
    ] {
        driver.refuse_pictures(code);
        let mut detail = json!({ "locked": false, "secureScreenDetected": false, "elements": [1] });
        adapter
            .attach_in_process_image(COMPANION, &mut detail)
            .await;
        assert_eq!(detail["screenshotUnavailable"], reason);
        assert_eq!(detail["elements"], json!([1]));
        assert!(detail.get("screenshotBase64").is_none());
    }
}

#[tokio::test]
async fn the_sidecar_is_told_nothing_about_a_companion_phone() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, heard) = sidecar(dir.path(), json!([]));
    // Not connected since this host started, then connected.
    for connected in [false, true] {
        if connected {
            connect(&adapter).await;
        }
        let _ = adapter.revoke_control(COMPANION).await;
        let _ = adapter.pause(COMPANION).await;
        let _ = adapter.resume(COMPANION).await;
        let _ = adapter.resume_device_best_effort(COMPANION).await;
        let _ = adapter.clear_ephemeral_pause(COMPANION, &|| false).await;
        let _ = adapter.stop_streams(Some(COMPANION)).await;
        let _ = adapter.observe(CommandTarget::new(COMPANION)).await;
        adapter.record_operator_pause(COMPANION);
        let _ = adapter.resume_all().await;
        assert!(!adapter.is_device_stopped(COMPANION));
    }
    let heard = heard.lock().unwrap().clone();
    assert!(
        heard.iter().all(|line| !line.contains(COMPANION)),
        "{heard:?}"
    );
}

#[tokio::test]
async fn a_companion_phone_hides_no_other_phone_and_is_the_last_default() {
    let dir = tempfile::tempdir().unwrap();
    let usb = MockPhoneDriver::new("R5CT12345AB").descriptor();
    let (adapter, _) = sidecar(dir.path(), json!([usb]));
    connect(&adapter).await;
    let listed = adapter.try_list_devices().await.unwrap();
    let ids: Vec<_> = listed.iter().map(|d| d.device_id.as_str()).collect();
    assert_eq!(ids, ["R5CT12345AB", COMPANION]);
    assert_eq!(adapter.default_device_id().await.unwrap(), "R5CT12345AB");

    let alone = tempfile::tempdir().unwrap();
    let (adapter, _) = sidecar(alone.path(), json!([]));
    connect(&adapter).await;
    assert_eq!(adapter.default_device_id().await.unwrap(), COMPANION);
}

#[tokio::test]
async fn a_new_connection_ends_the_lease_of_the_old_one() {
    let (adapter, _) = Goat2PhoneAdapter::with_mock_default();
    connect(&adapter).await;
    let lease = adapter.claim_control(COMPANION, "a").await.unwrap();
    assert_eq!(
        adapter.admit_companion_control(COMPANION, "a").await,
        Ok(lease.control_epoch)
    );
    connect(&adapter).await;
    assert_eq!(
        adapter.admit_companion_control(COMPANION, "a").await,
        Err("control_locked")
    );
}
