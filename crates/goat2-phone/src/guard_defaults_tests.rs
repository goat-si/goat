//! Phone Use guard defaults over a fake `agent-iphone` socket (owner 2026-12-19): an Android
//! screen whose only finding is `FLAG_SECURE` is usable by default, and stays curtained when the
//! person opts in to the privacy curtain.

use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand};

type Seen = Arc<StdMutex<Vec<String>>>;

fn flag_secure_detail(extra_banner: Option<&str>) -> Value {
    let mut banners = vec![json!("flag_secure_window")];
    banners.extend(extra_banner.map(|b| json!(b)));
    json!({
        "method": "phone.observe",
        "deviceId": "fold4",
        "platform": "physical_android",
        "foregroundBundle": "com.example.secure",
        "locked": false,
        "secureScreenDetected": true,
        "privacyCurtainActive": true,
        "banners": banners,
        "curtainSignals": { "s1WindowManagerFlagSecure": true },
        "elements": []
    })
}

async fn fake_sidecar(dir: &std::path::Path, detail: Value) -> (std::path::PathBuf, Seen) {
    let sock = dir.join("fold4.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let seen: Seen = Arc::default();
    let seen_srv = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .unwrap_or(0)
                == 0
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            seen_srv.lock().unwrap().push(method.clone());
            let result = match method.as_str() {
                "status" => json!({ "capabilities": { "foregroundBinding": false } }),
                "observe" => json!({
                    "verdict": "confirmed", "effect": "done", "snapshotId": "snap_fold4",
                    "errorCode": null, "nothingSent": false, "detail": detail.clone()
                }),
                "act" => json!({
                    "verdict": "confirmed", "effect": "done", "snapshotId": null,
                    "errorCode": null, "nothingSent": false, "detail": { "method": "phone.button" }
                }),
                _ => json!({}),
            };
            let resp = json!({ "id": req["id"].clone(), "ok": true, "result": result });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    (sock, seen)
}

fn back() -> PhoneCommand {
    PhoneCommand::Button {
        button: "back".to_owned(),
    }
}

#[tokio::test]
async fn flag_secure_screen_is_usable_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let (sock, seen) = fake_sidecar(dir.path(), flag_secure_detail(None)).await;
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    assert!(!adapter.guard_toggles().secure_screen_curtain());
    let target = CommandTarget::with_epoch("fold4", 3);
    let observed = adapter.observe(target.clone()).await;
    assert_eq!(observed.verdict, CommandVerdict::Confirmed, "{observed:?}");
    assert_eq!(observed.detail["secureScreenDetected"], json!(false));
    assert_eq!(observed.detail["privacyCurtainActive"], json!(false));
    assert_eq!(observed.detail["flagSecureWindow"], json!(true));
    let pressed = adapter.act(target, back()).await;
    assert_eq!(pressed.verdict, CommandVerdict::Confirmed, "{pressed:?}");
    assert!(seen.lock().unwrap().iter().any(|m| m == "act"));
}

#[tokio::test]
async fn opted_in_curtain_still_refuses_flag_secure_screens() {
    let dir = tempfile::tempdir().unwrap();
    let (sock, seen) = fake_sidecar(dir.path(), flag_secure_detail(None)).await;
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    adapter.guard_toggles().set_secure_screen_curtain(true);
    let target = CommandTarget::with_epoch("fold4", 3);
    let observed = adapter.observe(target.clone()).await;
    assert_eq!(observed.detail["secureScreenDetected"], json!(true));
    assert_eq!(observed.detail["privacyCurtainActive"], json!(true));
    let pressed = adapter.act(target, back()).await;
    assert_eq!(pressed.verdict, CommandVerdict::Refused, "{pressed:?}");
    assert_eq!(
        pressed.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert!(pressed.nothing_sent);
    assert!(!seen.lock().unwrap().iter().any(|m| m == "act"));
}

#[tokio::test]
async fn other_security_findings_keep_the_curtain_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let detail = flag_secure_detail(Some("secure_pin_keypad_detected"));
    let (sock, seen) = fake_sidecar(dir.path(), detail).await;
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let target = CommandTarget::with_epoch("fold4", 3);
    let observed = adapter.observe(target.clone()).await;
    assert_eq!(observed.detail["secureScreenDetected"], json!(true));
    let pressed = adapter.act(target, back()).await;
    assert_eq!(pressed.verdict, CommandVerdict::Refused, "{pressed:?}");
    assert!(!seen.lock().unwrap().iter().any(|m| m == "act"));
}

/// What an alpha.19 sidecar started with `--allow-flag-secure` reports for a `FLAG_SECURE` screen.
fn allowed_by_host_detail() -> Value {
    let mut detail = flag_secure_detail(None);
    detail["secureScreenDetected"] = json!(false);
    detail["privacyCurtainActive"] = json!(false);
    detail["curtainSignals"]["flagSecureAllowedByHost"] = json!(true);
    detail
}

#[tokio::test]
async fn a_sidecar_started_without_the_curtain_is_refused_once_the_person_opts_in() {
    let dir = tempfile::tempdir().unwrap();
    let (sock, _seen) = fake_sidecar(dir.path(), allowed_by_host_detail()).await;
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let target = CommandTarget::with_epoch("fold4", 3);
    let observed = adapter.observe(target.clone()).await;
    assert_eq!(observed.verdict, CommandVerdict::Confirmed, "{observed:?}");
    adapter.guard_toggles().set_secure_screen_curtain(true);
    let observed = adapter.observe(target).await;
    assert_ne!(observed.verdict, CommandVerdict::Confirmed, "{observed:?}");
    assert!(observed.detail.get("elements").is_none(), "{observed:?}");
}
