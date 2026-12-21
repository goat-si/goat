#[cfg(unix)]
use super::*;

/// SIM-14: `emergency_stop_all()` -> `resume_all()` clears host privacy curtain, reports stopped
/// state accurately, and forwards daemon resume RPCs for all known/listed devices.
#[cfg(unix)]
#[tokio::test]
async fn sim14_adapter_resume_all_clears_global_estop_and_daemon_pause() {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("resume-all.sock");
    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "list_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [
                        {
                            "deviceId": "sim-ios-01",
                            "hostId": "local",
                            "platform": "ios_simulator",
                            "name": "iPhone 17e",
                            "osVersion": "27.0",
                            "transport": "simctl",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        },
                        {
                            "deviceId": "emulator-5554",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "goat-dev",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        }
                    ]
                }),
                "emergency_stop_all" | "estop" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "stoppedDevices": 2,
                        "elapsedMs": 1,
                        "privacyCurtainActive": true,
                        "errors": []
                    }
                }),
                "control" if params["action"] == "resume" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "controlEpoch": 9 }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    assert!(!adapter.is_emergency_stopped());
    let _ = adapter.emergency_stop_all().await;
    assert!(adapter.is_emergency_stopped());
    assert!(adapter.is_device_stopped("sim-ios-01"));
    assert!(adapter.is_device_stopped("emulator-5554"));

    let resumed = adapter.resume_all().await.expect("resume_all must succeed");
    assert!(
        resumed >= 2,
        "expected both sidecar devices resumed, got {resumed}"
    );
    assert!(!adapter.is_emergency_stopped());
    assert!(!adapter.is_device_stopped("sim-ios-01"));
    assert!(!adapter.is_device_stopped("emulator-5554"));
    let recorded = calls.lock().unwrap();
    assert!(
        recorded.iter().any(|(m, p)| m == "control"
            && p["action"] == "resume"
            && p["deviceId"] == "sim-ios-01"),
        "expected daemon resume for sim-ios-01: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|(m, p)| m == "control"
            && p["action"] == "resume"
            && p["deviceId"] == "emulator-5554"),
        "expected daemon resume for emulator-5554: {recorded:?}"
    );

    server.abort();
}

/// H2-05 + H2-07 + H2-09 + H3-06:
/// - `claim_control` falls back to `control { action: "claim" }` (never `"grant"`!) and preserves
///   `Paused` / `AlreadyHeld` lock errors instead of collapsing them into `ReadOnly`.
/// - `release_control` forwards `control { action: "release", owner, controlEpoch }` and honors
///   `owner_mismatch` instead of unconditionally revoking another owner's lease.
/// - `act_batch` refuses mutating batches fail-closed when `privacy_curtain` is active.
/// - `swipe_with_options` with `control_epoch: None` refuses with `control_locked` instead of
///   borrowing another owner's active epoch.
#[cfg(unix)]
#[tokio::test]
async fn h2_05_07_09_and_h3_06_claim_release_curtain_batch_and_swipe_epoch_security() {
    use crate::{DigitizerEdge, SwipeMotion, SwipeRequest};
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("security.sock");
    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "control" if params["action"] == "claim" && params["deviceId"] == "paused-dev" => {
                    json!({
                        "id": id,
                        "ok": false,
                        "error": { "code": "emergency_stopped", "message": "device is emergency stopped" }
                    })
                }
                "control" if params["action"] == "claim" && params["deviceId"] == "held-dev" => {
                    json!({
                        "id": id,
                        "ok": false,
                        "error": { "code": "already_held", "message": "control lock held by other" }
                    })
                }
                "control" if params["action"] == "release" => {
                    if params["owner"] == "wrong-owner" {
                        json!({
                            "id": id,
                            "ok": false,
                            "error": { "code": "owner_mismatch", "message": "not lock owner" }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": { "controlEpoch": 11 }
                        })
                    }
                }
                "control" if params["action"] == "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": params["deviceId"],
                        "allowControl": true,
                        "paused": false,
                        "owner": "other-thread",
                        "controlEpoch": 5
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // H2-05: paused/estopped device preserves Paused (not ReadOnly) and never sends action:"grant".
    let paused_err = adapter
        .claim_control("paused-dev", "agent-1")
        .await
        .expect_err("paused-dev claim must fail");
    assert_eq!(paused_err.error_code(), "control_paused", "{paused_err:?}");

    let held_err = adapter
        .claim_control("held-dev", "agent-1")
        .await
        .expect_err("held-dev claim must fail");
    assert_eq!(held_err.error_code(), "control_lock_denied", "{held_err:?}");

    // H2-07: release_control verifies owner/epoch instead of force-revoking.
    let mismatch_err = adapter
        .release_control("held-dev", Some("wrong-owner"), Some(5))
        .await
        .expect_err("wrong owner must not release another owner's lease");
    assert_eq!(
        mismatch_err.error_code(),
        "control_lock_denied",
        "{mismatch_err:?}"
    );
    let epoch = adapter
        .release_control("held-dev", Some("other-thread"), Some(5))
        .await
        .expect("matching owner releases cleanly");
    assert_eq!(epoch, 11);

    // H2-09: act_batch refuses mutating batch when privacy_curtain is active without hitting wire.
    adapter
        .privacy_curtain()
        .set_device_curtain("held-dev", true);
    let batch_before = calls.lock().unwrap().len();
    let batch_receipt = adapter
        .act_batch(
            CommandTarget::with_epoch("held-dev", 5),
            BatchActionRequest {
                steps: vec![PhoneCommand::Button {
                    button: "home".to_owned(),
                }],
                stop_on_failure: true,
            },
        )
        .await;
    assert_eq!(batch_receipt.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        batch_receipt.receipts[0].error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        batch_before,
        "nothing sent under curtain"
    );
    adapter
        .privacy_curtain()
        .set_device_curtain("held-dev", false);

    // H3-06: swipe_with_options(place/edge) without explicit control_epoch MUST fail closed!
    let swipe = adapter
        .swipe_with_options(
            CommandTarget::new("held-dev"),
            SwipeRequest {
                start_x: 100.0,
                start_y: 400.0,
                end_x: 100.0,
                end_y: 200.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(swipe.verdict, CommandVerdict::Refused);
    assert!(swipe.nothing_sent);
    assert_eq!(swipe.error_code.as_deref(), Some("control_locked"));

    let recorded = calls.lock().unwrap();
    assert!(
        !recorded
            .iter()
            .any(|(m, p)| m == "control" && p["action"] == "grant"),
        "claim_control must NEVER fall back to action:'grant': {recorded:?}"
    );
    assert!(
        !recorded.iter().any(|(m, _)| m == "live_input"),
        "read-only swipe must never transmit live_input: {recorded:?}"
    );

    server.abort();
}

/// Review R1 regressions:
/// - Neon P1-3: `release_control` on legacy daemon returning `invalid_argument` verifies
///   `owner` and `expected_epoch` via `lock_state` before calling `revoke_control`.
/// - Neon P1-2: `resume_all` fails closed (keeps `global_curtain` raised and returns `Err`)
///   when an active sidecar fails `list_devices` / `resume_all` with transport error.
/// - Neon P2-6: `act_batch` marks `adapter_tainted` when sidecar returns `Ok` with a tainting step.
#[cfg(unix)]
#[tokio::test]
async fn review_r1_legacy_release_owner_check_resume_all_fail_closed_and_batch_taint() {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("r1-regressions.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                // Older daemon rejects unknown `control.action: "release"` with `invalid_argument`.
                "control" if params["action"] == "release" => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "invalid_argument", "message": "unknown control action" }
                }),
                "control" if params["action"] == "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": params["deviceId"],
                        "allowControl": true,
                        "paused": false,
                        "owner": "owner-a",
                        "controlEpoch": 9
                    }
                }),
                "control" if params["action"] == "revoke" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "controlEpoch": 10 }
                }),
                "revoke_control" | "lock_state" => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_legacy_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": params["deviceId"],
                            "foregroundBundle": "com.example.app",
                            "locked": false,
                            "secureScreenDetected": false,
                            "elements": [],
                        }
                    }
                }),
                "batch" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "completedSteps": 0,
                        "totalSteps": 1,
                        "halted": true,
                        "finalVerdict": "unverifiable",
                        "receipts": [{
                            "verdict": "unverifiable",
                            "effect": "unknown",
                            "errorCode": "hid_timeout",
                            "nothingSent": false,
                            "detail": { "method": "phone.button" }
                        }]
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "internal_error", "message": "simulated transport failure" }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // 1. Legacy daemon lacking atomic `control.action:"release"` refuses scoped release fail-closed
    // without issuing an unconditional `revoke` (no TOCTOU takeover of a newer owner's lease),
    // while unscoped release (`owner: None, expected_epoch: None`) still falls back to `revoke`.
    let scoped_err = adapter
        .release_control("legacy-dev", Some("owner-a"), Some(9))
        .await
        .expect_err("scoped release must fail closed when daemon lacks atomic release");
    assert!(!scoped_err.error_code().is_empty());

    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "control" && p["action"] == "revoke"),
        "scoped release on legacy daemon must never fall back to unconditional revoke"
    );

    let new_epoch = adapter
        .release_control("legacy-dev", None, None)
        .await
        .expect("unscoped release may fall back to legacy revoke");
    assert_eq!(new_epoch, 10);

    // 2. act_batch returning Ok with ActionEffect::Unknown marks adapter_tainted.
    let batch_res = adapter
        .act_batch(
            CommandTarget::with_epoch("legacy-dev", 10),
            BatchActionRequest {
                steps: vec![PhoneCommand::Button {
                    button: "home".to_owned(),
                }],
                stop_on_failure: true,
            },
        )
        .await;
    assert_eq!(batch_res.final_verdict, CommandVerdict::Unverifiable);
    assert!(
        adapter.is_tainted("legacy-dev").await.unwrap(),
        "batch with ActionEffect::Unknown must taint adapter"
    );

    // 3. resume_all fails closed when sidecar list_devices/resume_all errors on empty targets.
    let empty_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    empty_adapter.privacy_curtain().set_global_curtain(true);
    let err = empty_adapter
        .resume_all()
        .await
        .expect_err("sidecar failure during resume_all must not silently clear global_curtain");
    assert!(matches!(err, PhoneError::Transport(_)));
    assert!(
        empty_adapter.is_emergency_stopped(),
        "global_curtain must stay raised on sidecar resume_all failure"
    );

    server.abort();
}

/// P0 parity: UDS `launch_rejected` maps to `PhoneError::PolicyDenied` with a static reason (never
/// echoing raw sidecar text), preserves `error_code = "launch_rejected"` without tainting, and
/// paced swipe events use `contact_id: 1`.
#[cfg(unix)]
#[tokio::test]
async fn launch_rejected_stays_untainted_with_static_reason_and_swipe_uses_contact_id_1() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("launch-rejected.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "act" => json!({
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "launch_rejected",
                        "message": "SECRET_RAW_DIAGNOSTIC_SHOULD_NOT_LEAK"
                    }
                }),
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let receipt = adapter
        .act(
            CommandTarget::with_epoch("sim-01", 3),
            PhoneCommand::OpenApp {
                bundle_id: "com.nonexistent.app".to_owned(),
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert!(receipt.nothing_sent);
    assert_eq!(receipt.error_code.as_deref(), Some("launch_rejected"));
    assert!(
        !receipt.detail.to_string().contains("SECRET_RAW_DIAGNOSTIC"),
        "raw sidecar error message must not leak into receipt detail: {}",
        receipt.detail
    );
    assert!(
        !adapter.is_tainted("sim-01").await.unwrap_or(true),
        "launch_rejected must not taint session"
    );

    let events = crate::swipe::build_paced_swipe_events(
        &crate::SwipeRequest {
            start_x: 100.0,
            start_y: 400.0,
            end_x: 100.0,
            end_y: 120.0,
            duration_ms: 160,
            motion: crate::SwipeMotion::Place,
            edge: crate::DigitizerEdge::None,
        },
        160,
    );
    assert!(!events.is_empty());
    for (_, ev) in events {
        match ev {
            crate::LiveInputEvent::TouchMove { contact_id, .. }
            | crate::LiveInputEvent::TouchEnd { contact_id, .. } => assert_eq!(contact_id, 1),
            other => panic!("unexpected swipe event: {other:?}"),
        }
    }

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn launch_rejected_surfaces_allowlisted_apple_domain_and_code_without_leaking_raw_paths() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("launch-rejected-domain.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let resp = json!({
                "id": id,
                "ok": false,
                "error": {
                    "code": "launch_rejected",
                    "message": "bundle_not_launchable: Error Domain=FBSOpenApplicationServiceErrorDomain Code=4 UserInfo={NSLocalizedDescription=/Users/private/secret.app}"
                }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let receipt = adapter
        .act(
            CommandTarget::with_epoch("sim-02", 4),
            PhoneCommand::OpenApp {
                bundle_id: "com.example.missing".to_owned(),
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert!(receipt.nothing_sent);
    assert_eq!(receipt.error_code.as_deref(), Some("launch_rejected"));
    let detail_str = receipt.detail.to_string();
    assert!(
        detail_str.contains("application launch rejected: bundle_not_launchable (FBSOpenApplicationServiceErrorDomain, code=4)"),
        "expected allowlisted domain/code in receipt detail, got: {detail_str}"
    );
    assert!(
        !detail_str.contains("/Users/private") && !detail_str.contains("NSLocalizedDescription"),
        "raw path/UserInfo must never leak into receipt detail: {detail_str}"
    );
    assert!(
        !adapter.is_tainted("sim-02").await.unwrap_or(true),
        "launch_rejected with allowlisted domain must not taint session"
    );

    // Direct parser checks for negative codes and unrecognized text.
    assert_eq!(
        crate::sanitize_launch_rejection_reason("NSOSStatusErrorDomain code=-10814 /tmp/leak"),
        "application launch rejected: (NSOSStatusErrorDomain, code=-10814)"
    );
    assert_eq!(
        crate::sanitize_launch_rejection_reason("unrecognized raw stderr /private/var/foo"),
        "application launch rejected"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn observe_capture_withholds_screenshot_on_password_signals_without_secure_elements() {
    use base64::Engine as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("obs-tierb.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let resp = json!({
                "id": id,
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_pw_sig",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "ios-obs-01",
                        "snapshotId": "snap_pw_sig",
                        "platform": "physical_ios",
                        "orientation": "portrait",
                        "foregroundBundle": "com.example.login",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "hasPasswordField": true,
                        "maskedRegions": [{ "x": 10.0, "y": 20.0, "width": 100.0, "height": 30.0 }],
                        "elements": [],
                        "screenshotBase64": base64::engine::general_purpose::STANDARD.encode(FAKE_PNG)
                    }
                }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let cap = adapter
        .physical_ios_driver()
        .observe_capture("ios-obs-01", true)
        .await
        .unwrap();
    assert_eq!(
        cap.screenshot_png, None,
        "direct observe_capture without host pixel redaction must withhold PNG when hasPasswordField/maskedRegions are present"
    );
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn unlocked_home_button_escapes_secure_screen_with_foreground_binding_and_keeps_other_paths_closed()
 {
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("home-escape.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    #[derive(Clone)]
    struct MockState {
        locked: Option<bool>,
        secure: bool,
        bundle: Option<String>,
        fg_binding_cap: bool,
    }
    let state = Arc::new(StdMutex::new(MockState {
        locked: Some(false),
        secure: true,
        bundle: Some("com.example.secure".to_owned()),
        fg_binding_cap: true,
    }));
    let seen_acts: Arc<StdMutex<Vec<(String, Value)>>> = Arc::new(StdMutex::new(Vec::new()));
    let (state_t, acts_t) = (Arc::clone(&state), Arc::clone(&seen_acts));
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let st = state_t.lock().unwrap().clone();
            let resp = match method {
                "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "capabilities": { "foregroundBinding": st.fg_binding_cap }
                    }
                }),
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_sec_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": "android-sec-01",
                            "platform": "physical_android",
                            "foregroundBundle": st.bundle,
                            "locked": st.locked,
                            "secureScreenDetected": st.secure,
                            "privacyCurtainActive": st.secure,
                            "elements": []
                        }
                    }
                }),
                "act" | "batch" => {
                    acts_t
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), req["params"].clone()));
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": null,
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": { "method": method }
                        }
                    })
                }
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let target = CommandTarget::with_epoch("android-sec-01", 5);
    let home_cmd = || PhoneCommand::Button {
        button: "home".to_owned(),
    };

    // 1) Unlocked FLAG_SECURE screen + foregroundBinding capability + non-denied foreground:
    //    single-action Button("home") succeeds and binds expectedForegroundBundle atomically.
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    adapter.guard_toggles().set_block_sensitive_apps(true);
    let ok = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed, "{ok:?}");
    let acts = seen_acts.lock().unwrap().clone();
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert_eq!(acts[0].0, "act");
    assert_eq!(
        acts[0].1["expectedForegroundBundle"],
        json!("com.example.secure")
    );
    seen_acts.lock().unwrap().clear();

    // 2) Button("back"), PressKey, and Button("home") inside any batch MUST stay refused.
    for cmd in [
        PhoneCommand::Button {
            button: "back".to_owned(),
        },
        PhoneCommand::PressKey {
            key: "enter".to_owned(),
        },
    ] {
        let r = adapter.act(target.clone(), cmd).await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{r:?}");
        assert_eq!(r.error_code.as_deref(), Some("secure_screen_detected"));
        assert!(r.nothing_sent);
    }
    let batch_plain = adapter
        .act_batch(
            target.clone(),
            crate::BatchActionRequest::new(vec![home_cmd()]),
        )
        .await;
    assert_eq!(batch_plain.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        batch_plain.receipts[0].error_code.as_deref(),
        Some("secure_screen_detected")
    );
    let batch_with_wait = adapter
        .act_batch(
            target.clone(),
            crate::BatchActionRequest::new(vec![
                home_cmd(),
                PhoneCommand::WaitFor {
                    text: "x".to_owned(),
                    timeout_ms: 200,
                },
            ]),
        )
        .await;
    assert_eq!(batch_with_wait.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        batch_with_wait.receipts[0].error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 3) Locked or unknown lock MUST stay refused for Button("home").
    state.lock().unwrap().locked = Some(true);
    let r_locked = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_locked.error_code.as_deref(), Some("device_locked"));

    state.lock().unwrap().locked = None;
    let r_unknown_lock = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(
        r_unknown_lock.error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 4) Hard-denied bundle MUST stay refused even when unlocked.
    {
        let mut s = state.lock().unwrap();
        s.locked = Some(false);
        s.bundle = Some("com.1password.1password".to_owned());
    }
    let r_denied = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_denied.error_code.as_deref(), Some("hard_denied_app"));

    // 5) Missing/blank foreground MUST stay refused even under a permissive custom PolicyGuard.
    {
        let mut s = state.lock().unwrap();
        s.locked = Some(false);
        s.bundle = None;
    }
    let neutral_adapter = Goat2PhoneAdapter::new(crate::Goat2PhoneConfig {
        sidecar: crate::SidecarConfig::attach_socket(&sock),
        policy_guard: Some(Arc::new(crate::guards::NeutralPolicyGuard)),
        ..crate::Goat2PhoneConfig::default()
    });
    let r_no_fg = neutral_adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_no_fg.verdict, CommandVerdict::Refused, "{r_no_fg:?}");
    assert_eq!(
        r_no_fg.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    // 6) Sidecar without foregroundBinding capability MUST stay refused.
    {
        let mut s = state.lock().unwrap();
        s.locked = Some(false);
        s.bundle = Some("com.example.secure".to_owned());
        s.fg_binding_cap = false;
    }
    let no_cap_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let r_no_cap = no_cap_adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_no_cap.verdict, CommandVerdict::Refused, "{r_no_cap:?}");
    assert_eq!(
        r_no_cap.error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 7) Explicit host privacy curtain MUST stay refused.
    state.lock().unwrap().fg_binding_cap = true;
    adapter
        .privacy_curtain()
        .set_device_curtain("android-sec-01", true);
    let r_curtain = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(
        r_curtain.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    adapter
        .privacy_curtain()
        .set_device_curtain("android-sec-01", false);

    assert!(
        seen_acts.lock().unwrap().is_empty(),
        "none of the refused cases may dispatch act/batch: {:?}",
        *seen_acts.lock().unwrap()
    );
    server.abort();
}
