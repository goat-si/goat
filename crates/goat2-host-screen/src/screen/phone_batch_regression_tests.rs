//! Regression tests for Phone Use engine batch fixes (#6793, #6590).

use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use goat2_contracts::{RunId, ThreadId};
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::{
    AllowAllPhonePolicy, AppLimits, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx, PhoneEngine,
    PhoneMethod,
};

#[tokio::test]
async fn issue_6793_observe_and_describe_report_pause_truthfully_and_clear_ephemeral_pause_restores_taps()
 {
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("sidecar-6793.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let sidecar_paused = Arc::new(AtomicBool::new(true));
    let sidecar_paused_srv = Arc::clone(&sidecar_paused);
    let resume_count = Arc::new(AtomicUsize::new(0));
    let resume_count_srv = Arc::clone(&resume_count);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let paused_flag = Arc::clone(&sidecar_paused_srv);
            let resume_cnt = Arc::clone(&resume_count_srv);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    line.clear();
                    let id = req.get("id").cloned().unwrap_or(json!(1));
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = req.get("params").cloned().unwrap_or(json!({}));
                    let is_paused = paused_flag.load(Ordering::SeqCst);
                    let resp = match method {
                        "status" => {
                            json!({ "id": id, "ok": true, "result": { "capabilities": {} } })
                        }
                        // Sidecar describe omits `locks` to simulate stale/empty summary while
                        // control status accurately reports paused.
                        "describe" => json!({
                            "id": id,
                            "ok": true,
                            "result": { "devices": [] }
                        }),
                        "refresh_devices" => {
                            json!({ "id": id, "ok": true, "result": { "devices": [{
                            "deviceId": "emulator-5554", "platform": "android_emulator",
                            "name": "goat-dev", "osVersion": "15", "transport": "adb",
                            "locked": false, "orientation": "portrait", "scaleFactor": 1.0,
                            "hostId": "local"
                        }] } })
                        }
                        "control" => match params.get("action").and_then(Value::as_str) {
                            Some("status") => json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "deviceId": "emulator-5554",
                                    "owner": Value::Null,
                                    "controlEpoch": 2,
                                    "allowControl": !is_paused,
                                    "paused": is_paused
                                }
                            }),
                            Some("resume") => {
                                paused_flag.store(false, Ordering::SeqCst);
                                resume_cnt.fetch_add(1, Ordering::SeqCst);
                                json!({ "id": id, "ok": true, "result": { "controlEpoch": 3 } })
                            }
                            _ => json!({ "id": id, "ok": true, "result": {} }),
                        },
                        "observe" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": "snap-6793",
                                "nothingSent": false,
                                "detail": {
                                    "snapshotId": "snap-6793",
                                    "foregroundBundle": "com.goat.mobile",
                                    "platform": "android_emulator",
                                    "locked": false,
                                    "secureScreenDetected": false,
                                    "privacyCurtainActive": false,
                                    "surfaceAttested": true,
                                    // Sidecar observe falsely says paused: false while lock is paused.
                                    "control": { "paused": false, "allowControl": true },
                                    "elements": [
                                        {
                                            "elementRef": { "snapshotId": "snap-6793", "refId": "@e1" },
                                            "role": "button",
                                            "label": "Send",
                                            "bounds": { "x": 100.0, "y": 500.0, "width": 80.0, "height": 40.0 },
                                            "enabled": true,
                                            "isSecure": false
                                        }
                                    ]
                                }
                            }
                        }),
                        "act" => {
                            if is_paused {
                                json!({
                                    "id": id,
                                    "ok": true,
                                    "result": {
                                        "verdict": "refused",
                                        "effect": "not_sent",
                                        "nothingSent": true,
                                        "errorCode": "control_paused",
                                        "detail": { "reason": "paused during teardown" }
                                    }
                                })
                            } else {
                                json!({
                                    "id": id,
                                    "ok": true,
                                    "result": {
                                        "verdict": "confirmed",
                                        "effect": "done",
                                        "nothingSent": false,
                                        "detail": { "tapped": true }
                                    }
                                })
                            }
                        }
                        _ => json!({ "id": id, "ok": true, "result": {} }),
                    };
                    let mut out = serde_json::to_string(&resp).unwrap();
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                }
            });
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let mk_ctx = || PhoneCallCtx {
        thread: ThreadId::new("t-6793"),
        run_id: RunId::new("run-6793"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "emulator-5554".to_owned(),
            control_epoch: Some(2),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    // 1) describe() queries lock_state when summary lacks locks, latches pause, and reports paused.
    let desc = engine
        .call(mk_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .expect("describe must succeed");
    assert_eq!(desc.value["collabState"], "SOFT_PAUSE");
    assert_eq!(desc.value["lock"]["paused"], true);
    assert_eq!(desc.value["pauseSource"], "sidecar_transition");

    // 2) observe() must now also report control.paused: true and pauseSource rather than false.
    let obs = engine
        .call(mk_ctx(), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe must succeed");
    assert_eq!(obs.value["control"]["paused"], true);
    assert_eq!(obs.value["pauseSource"], "sidecar_transition");

    // 3) tap while paused names sidecar_transition in control_paused refusal.
    let tap_err = engine
        .call(mk_ctx(), PhoneMethod::PhoneTap, json!({ "ref": "@e1" }))
        .await
        .expect_err("tap while paused must fail with control_paused");
    assert_eq!(tap_err.code(), "control_paused");
    assert_eq!(
        tap_err.detail().map(|d| d.as_str()),
        Some("sidecar_transition")
    );

    // 4) Teardown calls clear_ephemeral_pause -> clears SidecarTransition + calls sidecar resume.
    engine.clear_ephemeral_pause("emulator-5554").await;
    assert_eq!(resume_count.load(Ordering::SeqCst), 1);
    assert!(!engine.is_device_stopped("emulator-5554"));

    // 5) Fresh observe + tap now succeed!
    let _ = engine
        .call(mk_ctx(), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe after ephemeral clear");
    let tap_ok = engine
        .call(mk_ctx(), PhoneMethod::PhoneTap, json!({ "ref": "@e1" }))
        .await
        .expect("tap after ephemeral clear must succeed");
    assert_eq!(tap_ok.value["tapped"], true);

    // 6) Explicit operator pause upgrades provenance and blocks clear_ephemeral_pause.
    engine.pause_device("emulator-5554").await;
    engine.clear_ephemeral_pause("emulator-5554").await;
    assert!(
        engine.is_device_stopped("emulator-5554"),
        "clear_ephemeral_pause must never clear an operator pause"
    );
    assert_eq!(
        resume_count.load(Ordering::SeqCst),
        1,
        "clear_ephemeral_pause must not call sidecar resume over an operator pause"
    );

    // 7) Neither does a recovery (#7070).
    assert!(!engine.recover_transition_pause("emulator-5554", true).await);
    assert!(engine.is_device_stopped("emulator-5554"));

    // 8) A pause that nobody made ends with a recovery, but never while a person uses the phone.
    engine.resume_device("emulator-5554").await;
    sidecar_paused.store(true, Ordering::SeqCst);
    let desc = engine
        .call(mk_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .expect("describe");
    assert_eq!(desc.value["pauseSource"], "sidecar_transition");
    engine.note_human_input(
        "emulator-5554",
        crate::screen::collab::HumanInputKind::Typing,
    );
    assert!(!engine.recover_transition_pause("emulator-5554", true).await);
    assert!(engine.is_device_stopped("emulator-5554"));
    engine.advance_collab_clock_for_test(3_100);
    assert!(engine.recover_transition_pause("emulator-5554", true).await);
    assert!(!engine.is_device_stopped("emulator-5554"));
    assert!(!sidecar_paused.load(Ordering::SeqCst));

    server.abort();
}

#[tokio::test]
async fn issue_6590_phone_type_uses_safe_focus_fallback_avoiding_inline_attachment_chip() {
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("sidecar-6590.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let recorded_tap: Arc<StdMutex<Option<(f64, f64)>>> = Arc::new(StdMutex::new(None));
    let recorded_tap_srv = Arc::clone(&recorded_tap);
    let recorded_text: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
    let recorded_text_srv = Arc::clone(&recorded_text);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let tap_slot = Arc::clone(&recorded_tap_srv);
            let text_slot = Arc::clone(&recorded_text_srv);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    line.clear();
                    let id = req.get("id").cloned().unwrap_or(json!(1));
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = req.get("params").cloned().unwrap_or(json!({}));
                    let resp = match method {
                        "status" => json!({
                            "id": id,
                            "ok": true,
                            "result": { "capabilities": { "tapPoint": true } }
                        }),
                        "observe" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": "snap-6590",
                                "nothingSent": false,
                                "detail": {
                                    "snapshotId": "snap-6590",
                                    "foregroundBundle": "com.goat.mobile",
                                    "platform": "ios_simulator",
                                    "locked": false,
                                    "secureScreenDetected": false,
                                    "privacyCurtainActive": false,
                                    "surfaceAttested": true,
                                    "elements": [
                                        {
                                            "elementRef": { "snapshotId": "snap-6590", "refId": "@e2" },
                                            "role": "textField",
                                            "label": "Message",
                                            "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 },
                                            "enabled": true,
                                            "isSecure": false
                                        },
                                        {
                                            "elementRef": { "snapshotId": "snap-6590", "refId": "@e3" },
                                            "role": "button",
                                            "label": "attachment-chip.png",
                                            "bounds": { "x": 140.0, "y": 700.0, "width": 110.0, "height": 40.0 },
                                            "enabled": true,
                                            "isSecure": false
                                        }
                                    ]
                                }
                            }
                        }),
                        "act" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "refused",
                                "effect": "not_sent",
                                "nothingSent": true,
                                "errorCode": "target_covered",
                                "detail": {
                                    "reason": "target center point is obscured by an overlapping UI element"
                                }
                            }
                        }),
                        "tap_point" => {
                            let x = params.get("x").and_then(Value::as_f64).unwrap_or(-1.0);
                            let y = params.get("y").and_then(Value::as_f64).unwrap_or(-1.0);
                            *tap_slot.lock().unwrap() = Some((x, y));
                            json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "verdict": "confirmed",
                                    "effect": "done",
                                    "nothingSent": false,
                                    "detail": { "x": x, "y": y }
                                }
                            })
                        }
                        "live_input" => {
                            if let Some(txt) = params
                                .get("event")
                                .and_then(|e| e.get("text"))
                                .and_then(Value::as_str)
                            {
                                *text_slot.lock().unwrap() = Some(txt.to_owned());
                            }
                            json!({ "id": id, "ok": true, "result": { "effect": "done" } })
                        }
                        _ => json!({ "id": id, "ok": true, "result": {} }),
                    };
                    let mut out = serde_json::to_string(&resp).unwrap();
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                }
            });
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let mk_ctx = || PhoneCallCtx {
        thread: ThreadId::new("t-6590"),
        run_id: RunId::new("run-6590"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "ios-sim-6590".to_owned(),
            control_epoch: Some(1),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    let _ = engine
        .call(mk_ctx(), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe must succeed");
    let reply = engine
        .call(
            mk_ctx(),
            PhoneMethod::PhoneType,
            json!({ "ref": "@e2", "text": "hello world" }),
        )
        .await
        .expect("phone.type must recover via safe focus fallback");
    assert_eq!(reply.value["verdict"], "delivered");
    assert_eq!(
        reply.value["focusFallback"]["sidecarRefusal"],
        "target_covered"
    );
    let (fx, fy) = recorded_tap
        .lock()
        .unwrap()
        .expect("fallback must tap safe point");
    assert!(
        !((140.0..=250.0).contains(&fx) && (700.0..=740.0).contains(&fy)),
        "fallback tap ({fx}, {fy}) must avoid inline attachment chip"
    );
    assert_eq!(
        recorded_text.lock().unwrap().as_deref(),
        Some("hello world")
    );

    server.abort();
}
