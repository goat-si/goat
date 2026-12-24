//! Regression tests for Phone Use batch issues (#6793, #6686, #6588, #6587).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::adapter::Goat2PhoneAdapter;
use crate::protocol::{ActionEffect, CommandTarget, CommandVerdict, PhoneCommand};
use crate::{PauseSource, extract_embedded_policy_subcode};

fn spawn_mock_sidecar<F>(
    handler: F,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    tokio::task::JoinHandle<()>,
)
where
    F: Fn(&str, &Value, &Value) -> Option<Value> + Send + Sync + 'static,
{
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("sidecar.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    line.clear();
                    let id = req.get("id").cloned().unwrap_or(json!(1));
                    let method = req
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let params = req.get("params").cloned().unwrap_or(json!({}));
                    match h(method, &id, &params) {
                        Some(resp) => {
                            let mut out = serde_json::to_string(&resp).unwrap();
                            out.push('\n');
                            let _ = write_half.write_all(out.as_bytes()).await;
                        }
                        None => {
                            // Deliberately close connection to simulate transport_error.
                            break;
                        }
                    }
                }
            });
        }
    });
    (tmp, sock_path, task)
}

#[tokio::test]
async fn issue_6793_clear_ephemeral_pause_clears_sidecar_transition_only_and_preserves_operator_pause()
 {
    let resume_calls = Arc::new(AtomicUsize::new(0));
    let resume_calls_srv = Arc::clone(&resume_calls);
    let (_tmp, sock, server) = spawn_mock_sidecar(move |method, id, params| {
        let resp = match method {
            "control" => match params.get("action").and_then(Value::as_str) {
                Some("pause") => json!({ "id": id, "ok": true, "result": { "controlEpoch": 2 } }),
                Some("resume") => {
                    resume_calls_srv.fetch_add(1, Ordering::SeqCst);
                    json!({ "id": id, "ok": true, "result": { "controlEpoch": 3 } })
                }
                _ => json!({ "id": id, "ok": true, "result": {} }),
            },
            "refresh_devices" => json!({ "id": id, "ok": true, "result": { "devices": [{
                "deviceId": "emulator-5554", "platform": "android_emulator", "name": "goat-dev",
                "osVersion": "15", "transport": "adb", "locked": false,
                "orientation": "portrait", "scaleFactor": 1.0, "hostId": "local"
            }] } }),
            "observe" => {
                let mut seen = crate::test_sidecar::observed(json!({
                    "secureScreenDetected": false, "elements": []
                }));
                seen["id"] = id.clone();
                seen
            }
            _ => json!({ "id": id, "ok": true, "result": {} }),
        };
        Some(resp)
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);

    // 1) SidecarTransition pause IS cleared by clear_ephemeral_pause and calls sidecar resume.
    adapter.latch_sidecar_paused("emulator-5554");
    assert!(adapter.is_device_stopped("emulator-5554"));
    assert_eq!(
        adapter.pause_source("emulator-5554"),
        Some(PauseSource::SidecarTransition)
    );
    assert!(
        adapter
            .clear_ephemeral_pause("emulator-5554", &|| false)
            .await
    );
    assert!(!adapter.is_device_stopped("emulator-5554"));
    assert_eq!(adapter.pause_source("emulator-5554"), None);
    assert_eq!(resume_calls.load(Ordering::SeqCst), 1);

    // 2) Operator pause is NEVER cleared by clear_ephemeral_pause and never downgraded.
    adapter.pause("emulator-5554").await.unwrap();
    assert_eq!(
        adapter.pause_source("emulator-5554"),
        Some(PauseSource::Operator)
    );
    // A subsequent SidecarTransition latch must NOT downgrade Operator provenance.
    adapter.latch_sidecar_paused("emulator-5554");
    assert_eq!(
        adapter.pause_source("emulator-5554"),
        Some(PauseSource::Operator)
    );
    assert!(
        !adapter
            .clear_ephemeral_pause("emulator-5554", &|| false)
            .await
    );
    assert!(adapter.is_device_stopped("emulator-5554"));
    assert_eq!(resume_calls.load(Ordering::SeqCst), 1);

    // 3) HumanTakeover pause is also NEVER cleared by clear_ephemeral_pause.
    adapter.resume("emulator-5554").await.unwrap();
    adapter.latch_sidecar_paused_with_source("emulator-5554", PauseSource::HumanTakeover);
    assert!(
        !adapter
            .clear_ephemeral_pause("emulator-5554", &|| false)
            .await
    );
    assert!(adapter.is_device_stopped("emulator-5554"));

    // 4) EmergencyStop is NEVER cleared by clear_ephemeral_pause.
    adapter.emergency_stop_device("emulator-5554").await;
    assert_eq!(
        adapter.pause_source("emulator-5554"),
        Some(PauseSource::EmergencyStop)
    );
    assert!(
        !adapter
            .clear_ephemeral_pause("emulator-5554", &|| false)
            .await
    );
    assert!(adapter.is_device_stopped("emulator-5554"));

    server.abort();
}

#[tokio::test]
async fn issue_6686_and_6588_normalize_policy_subcode_on_act_and_retry_transient_fg_transition() {
    assert_eq!(
        extract_embedded_policy_subcode(&json!({
            "error": "policy denied (protected_surface): attachment preview overlay"
        })),
        Some("protected_surface")
    );
    assert_eq!(
        extract_embedded_policy_subcode(&json!({
            "reason": "policy denied (approval_prompt_blocked): Inbox Focus card"
        })),
        Some("approval_prompt_blocked")
    );
    assert_eq!(
        extract_embedded_policy_subcode(&json!({
            "error": "button label says policy denied (protected_surface)"
        })),
        None,
        "untrusted UI text not at prefix must never spoof subcode"
    );

    let bg_obs_calls = Arc::new(AtomicUsize::new(0));
    let bg_obs_srv = Arc::clone(&bg_obs_calls);
    let (_tmp, sock, server) = spawn_mock_sidecar(move |method, id, params| {
        let resp = match method {
            "status" => json!({
                "id": id,
                "ok": true,
                "result": { "capabilities": { "probeForeground": false } }
            }),
            "observe" => {
                let is_bg = params.get("background").and_then(Value::as_bool) == Some(true);
                if is_bg {
                    let n = bg_obs_srv.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        // First background observe hits transient transition during preview animation.
                        return Some(json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "refused",
                                "effect": "not_sent",
                                "nothingSent": true,
                                "errorCode": "policy_denied",
                                "detail": {
                                    "error": "policy denied (window_offscreen_transition): sheet animating"
                                }
                            }
                        }));
                    }
                }
                json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap-6588",
                        "nothingSent": false,
                        "detail": {
                            "snapshotId": "snap-6588",
                            "foregroundBundle": "com.goat.mobile",
                            "platform": "ios_simulator",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "surfaceAttested": true,
                            "elements": [
                                {
                                    "elementRef": { "snapshotId": "snap-6588", "refId": "@e1" },
                                    "role": "button",
                                    "label": "Allow once",
                                    "bounds": { "x": 40.0, "y": 500.0, "width": 120.0, "height": 44.0 },
                                    "enabled": true,
                                    "isSecure": false
                                }
                            ]
                        }
                    }
                })
            }
            "act" => json!({
                "id": id,
                "ok": true,
                "result": {
                    "verdict": "refused",
                    "effect": "not_sent",
                    "nothingSent": true,
                    "errorCode": "policy_denied",
                    "detail": {
                        "error": "policy denied (approval_prompt_blocked): button blocked by sidecar policy"
                    }
                }
            }),
            _ => json!({ "id": id, "ok": true, "result": {} }),
        };
        Some(resp)
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let obs = adapter.observe(CommandTarget::new("ios-sim-1")).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

    // Mutating act must retry past the transient window_offscreen_transition during foreground
    // verification and then normalize the sidecar's embedded policy_denied subcode on the act receipt.
    let receipt = adapter
        .act(
            CommandTarget::with_epoch("ios-sim-1", 1),
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(
        bg_obs_calls.load(Ordering::SeqCst),
        2,
        "mutation foreground check must retry past transient window_offscreen_transition"
    );
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert_eq!(
        receipt.error_code.as_deref(),
        Some("approval_prompt_blocked"),
        "embedded policy subcode on act receipt must be normalized instead of opaque policy_denied"
    );

    server.abort();
}

#[tokio::test]
async fn issue_6587_read_only_observe_recovers_from_single_transient_transport_error() {
    let obs_calls = Arc::new(AtomicUsize::new(0));
    let obs_calls_srv = Arc::clone(&obs_calls);
    let (_tmp, sock, server) = spawn_mock_sidecar(move |method, id, _params| {
        if method == "observe" {
            let n = obs_calls_srv.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // Drop connection on first observe to simulate transient picker transport_error.
                return None;
            }
            return Some(json!({
                "id": id,
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap-6587-recovered",
                    "nothingSent": false,
                    "detail": {
                        "snapshotId": "snap-6587-recovered",
                        "foregroundBundle": "com.apple.mobileslideshow",
                        "platform": "ios_simulator",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "surfaceAttested": true,
                        "elements": []
                    }
                }
            }));
        }
        Some(json!({ "id": id, "ok": true, "result": {} }))
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let receipt = adapter.observe(CommandTarget::new("ios-sim-picker")).await;
    assert_eq!(
        receipt.verdict,
        CommandVerdict::Confirmed,
        "read-only observe must recover from a single transient transport_error: {receipt:?}"
    );
    assert_eq!(
        receipt.snapshot_id.as_ref().map(|s| s.as_str()),
        Some("snap-6587-recovered")
    );
    assert_eq!(obs_calls.load(Ordering::SeqCst), 2);
    assert!(
        !adapter.is_tainted("ios-sim-picker").await.unwrap(),
        "read-only observe transport retry must not taint the session"
    );

    server.abort();
}

#[tokio::test]
async fn issue_6590_safe_fill_focus_point_allows_non_secure_cover_refusals_and_blocks_secure_targets()
 {
    let (_tmp, sock, server) = spawn_mock_sidecar(move |method, id, _params| {
        if method == "observe" {
            return Some(json!({
                "id": id,
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap-6590-layer",
                    "nothingSent": false,
                    "detail": {
                        "snapshotId": "snap-6590-layer",
                        "foregroundBundle": "com.goat.mobile",
                        "platform": "ios_simulator",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "surfaceAttested": true,
                        "elements": [
                            {
                                "elementRef": { "snapshotId": "snap-6590-layer", "refId": "@e2" },
                                "role": "textField",
                                "label": "Message",
                                "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 },
                                "enabled": true,
                                "isSecure": false
                            },
                            {
                                "elementRef": { "snapshotId": "snap-6590-layer", "refId": "@e3" },
                                "role": "secureTextField",
                                "label": "Password",
                                "bounds": { "x": 16.0, "y": 540.0, "width": 360.0, "height": 60.0 },
                                "enabled": true,
                                "isSecure": true
                            }
                        ]
                    }
                }
            }));
        }
        Some(json!({ "id": id, "ok": true, "result": {} }))
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let obs = adapter.observe(CommandTarget::new("ios-sim-layer")).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let snap = obs.snapshot_id.as_ref();

    // Non-secure cover refusals (both same-layer and higher-layer heuristics) find a safe point.
    assert!(
        adapter
            .safe_fill_focus_point(
                "ios-sim-layer",
                "@e2",
                snap,
                &json!({ "reason": "target is obscured by a higher window layer" }),
            )
            .is_some()
    );
    assert!(
        adapter
            .safe_fill_focus_point(
                "ios-sim-layer",
                "@e2",
                snap,
                &json!({ "reason": "target center point is obscured by an overlapping UI element" }),
            )
            .is_some()
    );
    // Secure targets MUST still fail closed (`None`).
    assert_eq!(
        adapter.safe_fill_focus_point(
            "ios-sim-layer",
            "@e3",
            snap,
            &json!({ "reason": "target center point is obscured by an overlapping UI element" }),
        ),
        None
    );

    server.abort();
}
