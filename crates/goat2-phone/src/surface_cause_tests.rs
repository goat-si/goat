//! The cause a refused read names (Developer Disk Image, lock) and the bounded cold-start retry.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{
    ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, DenylistPolicyGuard,
    Goat2PhoneAdapter, PhoneCommand, detect_sensitive_surface_leak,
};

const DEVICE: &str = "dev-1";

struct Fake {
    adapter: Goat2PhoneAdapter,
    calls: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fake {
    fn new(reply: impl Fn(&str, &Value) -> Value + Send + 'static) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let method = req["method"].as_str().unwrap_or_default().to_owned();
                let mut resp = reply(&method, &req["params"]);
                resp["id"] = req["id"].clone();
                seen.lock().unwrap().push(method);
                let _ = write.write_all(format!("{resp}\n").as_bytes()).await;
            }
        });
        Self {
            adapter: Goat2PhoneAdapter::with_sidecar_socket(&path),
            calls,
            _dir: dir,
            server,
        }
    }

    fn count(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|m| *m == method)
            .count()
    }

    async fn observe(&self) -> CommandReceipt {
        self.adapter.observe(CommandTarget::new(DEVICE)).await
    }

    async fn press(&self, button: &str) -> CommandReceipt {
        let button = button.to_owned();
        self.adapter
            .act(
                CommandTarget::with_epoch(DEVICE, 1),
                PhoneCommand::Button { button },
            )
            .await
    }
}

fn frame(extra: Value) -> Value {
    let mut detail = json!({
        "deviceId": DEVICE, "platform": "physical_ios",
        "foregroundBundle": "com.example.notes", "locked": false,
        "secureScreenDetected": false, "privacyCurtainActive": false,
        "surfaceAttested": true, "elements": []
    });
    for (key, value) in extra.as_object().unwrap() {
        detail[key] = value.clone();
    }
    detail
}

fn observed(detail: Value) -> Value {
    json!({ "ok": true, "result": {
        "verdict": "confirmed", "effect": "done", "snapshotId": "snap_1",
        "errorCode": null, "nothingSent": false, "detail": detail
    } })
}

fn status(probe: bool) -> Value {
    json!({ "ok": true, "result": { "capabilities": {
        "foregroundBinding": true, "probeForeground": probe
    } } })
}

fn refused_with(receipt: &CommandReceipt, code: &str, name: &str) {
    assert_eq!(
        receipt.verdict,
        CommandVerdict::Refused,
        "{name}: {receipt:?}"
    );
    assert_eq!(receipt.effect, ActionEffect::NotSent, "{name}");
    assert_eq!(receipt.error_code.as_deref(), Some(code), "{name}");
}

#[test]
fn a_bad_surface_read_names_the_missing_image_or_the_lock() {
    let guard = DenylistPolicyGuard::default_sensitive();
    let code = |extra: Value| detect_sensitive_surface_leak(&guard, &frame(extra)).map(|l| l.code);
    for (name, extra, expected) in [
        (
            "ddi",
            json!({ "surfaceAttested": false, "ddiNotMounted": true }),
            Some("ddi_not_mounted"),
        ),
        (
            "ddi snake",
            json!({ "surfaceAttested": false, "ddi_not_mounted": true }),
            Some("ddi_not_mounted"),
        ),
        (
            "ddi before lock",
            json!({ "surfaceAttested": false, "ddiNotMounted": true, "locked": true }),
            Some("ddi_not_mounted"),
        ),
        (
            "locked",
            json!({ "surfaceAttested": false, "locked": true }),
            Some("device_locked"),
        ),
        (
            "malformed and locked",
            json!({ "windows": "bad", "locked": true }),
            Some("device_locked"),
        ),
        (
            "unattested",
            json!({ "surfaceAttested": false }),
            Some("surface_metadata_invalid"),
        ),
        (
            "flag of another type",
            json!({ "surfaceAttested": false, "ddiNotMounted": "yes" }),
            Some("surface_metadata_invalid"),
        ),
        // A real leak keeps its own refusal, whatever else the frame says.
        (
            "leak",
            json!({ "ddiNotMounted": true, "secureOverlayDetected": true }),
            Some("secure_overlay_detected"),
        ),
        (
            "leak behind an unattested frame",
            json!({ "surfaceAttested": false, "locked": true, "secureOverlayDetected": true }),
            Some("surface_metadata_invalid"),
        ),
        ("attested and locked", json!({ "locked": true }), None),
    ] {
        assert_eq!(code(extra), expected, "{name}");
    }
}

#[tokio::test]
async fn a_cold_unattested_read_retries_until_the_surface_is_attested() {
    let reads = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&reads);
    let fake = Fake::new(move |method, _| match method {
        "observe" => {
            let cold = seen.fetch_add(1, Ordering::SeqCst) < 2;
            observed(frame(json!({ "surfaceAttested": !cold })))
        }
        _ => status(false),
    });
    let receipt = fake.observe().await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
    assert_eq!(fake.count("observe"), 3);
}

#[tokio::test]
async fn a_cold_read_that_never_attests_stops_after_three_retries() {
    let fake = Fake::new(|method, _| match method {
        "observe" => observed(frame(json!({ "surfaceAttested": false }))),
        _ => status(false),
    });
    refused_with(&fake.observe().await, "surface_metadata_invalid", "cold");
    assert_eq!(fake.count("observe"), 4);
}

#[tokio::test]
async fn a_warm_device_or_an_unsafe_cold_frame_never_retries() {
    let reads = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&reads);
    let warm = Fake::new(move |method, _| match method {
        "observe" => {
            let first = seen.fetch_add(1, Ordering::SeqCst) == 0;
            observed(frame(json!({ "surfaceAttested": first })))
        }
        _ => status(false),
    });
    assert_eq!(warm.observe().await.verdict, CommandVerdict::Confirmed);
    refused_with(&warm.observe().await, "surface_metadata_invalid", "warm");
    assert_eq!(warm.count("observe"), 2);

    for (name, extra, code) in [
        ("locked", json!({ "locked": true }), "device_locked"),
        ("ddi", json!({ "ddiNotMounted": true }), "ddi_not_mounted"),
        (
            "lock unknown",
            json!({ "locked": null }),
            "surface_metadata_invalid",
        ),
        (
            "curtain",
            json!({ "privacyCurtainActive": true }),
            "surface_metadata_invalid",
        ),
        (
            "password",
            json!({ "hasPasswordField": true }),
            "surface_metadata_invalid",
        ),
        (
            "hard banner",
            json!({ "banners": ["lock_state_unknown"] }),
            "surface_metadata_invalid",
        ),
        (
            "hard signal",
            json!({ "curtainSignals": { "customPinKeypad": true } }),
            "surface_metadata_invalid",
        ),
    ] {
        let fake = Fake::new(move |method, _| match method {
            "observe" => {
                let mut detail = frame(extra.clone());
                detail["surfaceAttested"] = json!(false);
                observed(detail)
            }
            _ => status(false),
        });
        refused_with(&fake.observe().await, code, name);
        assert_eq!(fake.count("observe"), 1, "{name}");
    }
}

#[tokio::test]
async fn a_missing_image_reported_as_an_error_keeps_its_name() {
    for code in ["ddi_not_mounted", "ios.ddi.not_mounted"] {
        let error = move |_: &str, _: &Value| json!({ "ok": false, "error": { "code": code, "message": "image missing" } });
        refused_with(&Fake::new(error).observe().await, "ddi_not_mounted", code);

        // The read before an input fails with it, through the probe and the background read.
        for probe in [true, false] {
            let fake = Fake::new(move |method, params| match method {
                "status" => status(probe),
                _ => error(method, params),
            });
            for button in ["volume_up", "home"] {
                let name = format!("{code} {button} probe={probe}");
                refused_with(&fake.press(button).await, "ddi_not_mounted", &name);
            }
            assert_eq!(fake.count("act"), 0);
        }
    }
}

/// Input that failed with the code may have landed, unless the sidecar says it was never sent.
#[tokio::test]
async fn a_missing_image_on_input_is_unsent_only_when_the_sidecar_says_so() {
    for (dispatched, expected) in [
        (
            Some(false),
            (CommandVerdict::Refused, ActionEffect::NotSent),
        ),
        (None, (CommandVerdict::Unverifiable, ActionEffect::Unknown)),
    ] {
        let fake = Fake::new(move |method, _| match method {
            "observe" => observed(frame(json!({}))),
            "act" => {
                let mut error = json!({ "code": "ddi_not_mounted", "message": "image missing" });
                if let Some(sent) = dispatched {
                    error["dispatched"] = json!(sent);
                }
                json!({ "ok": false, "error": error })
            }
            _ => status(false),
        });
        let receipt = fake.press("volume_up").await;
        assert_eq!((receipt.verdict, receipt.effect), expected, "{receipt:?}");
    }
}

/// A flagged frame never reaches the hung-app Home escape.
#[tokio::test]
async fn a_flagged_frame_refuses_home_from_the_probe_and_the_background_read() {
    let hung = json!({
        "surfaceAttested": false, "privacyCurtainActive": true,
        "curtainTrigger": "ax_tree_timeout", "ddiNotMounted": true
    });
    for probe in [true, false] {
        let extra = hung.clone();
        let fake = Fake::new(move |method, _| match method {
            "status" => status(probe),
            "probe_foreground" => json!({ "ok": true, "result": frame(extra.clone()) }),
            "observe" => observed(frame(extra.clone())),
            _ => json!({ "ok": true, "result": {
                "verdict": "confirmed", "effect": "done", "snapshotId": null,
                "errorCode": null, "nothingSent": false, "detail": {}
            } }),
        });
        refused_with(
            &fake.press("home").await,
            "ddi_not_mounted",
            &format!("probe={probe}"),
        );
        assert_eq!(fake.count("act"), 0);
    }
}

/// A denied app named beside the lock is remembered, so a later read that hangs still refuses Home.
#[tokio::test]
async fn a_denied_app_on_a_locked_unattested_read_is_remembered() {
    let presses = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&presses);
    let fake = Fake::new(move |method, _| match method {
        "observe" if seen.fetch_add(1, Ordering::SeqCst) == 0 => observed(frame(json!({
            "surfaceAttested": false, "locked": true, "foregroundBundle": null,
            "allBundles": ["com.1password.android"]
        }))),
        "observe" => json!({ "ok": false, "error": { "code": "ax_timeout", "message": "hung" } }),
        "status" => status(false),
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "no" } }),
    });
    refused_with(&fake.press("home").await, "device_locked", "locked");
    refused_with(&fake.press("home").await, "hard_denied_app", "hung");
}
