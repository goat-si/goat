//! Issue #4777: a ref tap the `agent-iphone` sidecar refuses with `target_covered` because a
//! full-screen container (an iOS `tab` element, 0,0 402x874) encloses the target lands as a point
//! tap at the element's center, while a target that really sits under the keyboard stays refused
//! with nothing sent.

use std::sync::{Arc, Mutex};

use goat2_contracts::ThreadId;
use goat2_phone::{ActionEffect, CommandReceipt, CommandVerdict, Goat2PhoneAdapter, SnapshotId};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;

const DEVICE: &str = "sim-iphone-17";
const SNAPSHOT: &str = "snap_4777";
const SAME_WINDOW: Option<&str> =
    Some("target center point is obscured by an overlapping UI element");
const HIGHER_LAYER: Option<&str> =
    Some("target center point is obscured by a higher-layer window element");

fn element(ref_id: &str, role: &str, label: &str, bounds: [f64; 4]) -> Value {
    let [x, y, width, height] = bounds;
    json!({
        "elementRef": { "snapshotId": SNAPSHOT, "refId": ref_id },
        "role": role,
        "label": label,
        "value": null,
        "bounds": { "x": x, "y": y, "width": width, "height": height },
        "enabled": true,
        "isSecure": false
    })
}

/// The #4777 screen: the "Pair a machine" header with its confirm button (@e3, 346,66 36x36),
/// a focused code field, a "Send" button that the software keyboard hides, the full-screen `tab`
/// container (0,0 402x874) and the keyboard with its keys at the bottom.
fn issue_4777_elements() -> Value {
    json!([
        element(
            "@e1",
            "navigation_bar",
            "Pair a machine",
            [0.0, 54.0, 402.0, 60.0]
        ),
        element(
            "@e2",
            "static_text",
            "Pair a machine",
            [140.0, 74.0, 122.0, 20.0]
        ),
        element("@e3", "button", "Confirm", [346.0, 66.0, 36.0, 36.0]),
        element(
            "@e4",
            "text_field",
            "Pairing code",
            [16.0, 140.0, 370.0, 44.0]
        ),
        element("@e5", "button", "Send", [160.0, 700.0, 80.0, 40.0]),
        element("@e6", "tab", "", [0.0, 0.0, 402.0, 874.0]),
        element("@e7", "keyboard", "", [0.0, 538.0, 402.0, 336.0]),
        element("@e8", "key", "q", [4.0, 546.0, 36.0, 44.0]),
        element("@e9", "key", "space", [100.0, 700.0, 200.0, 44.0]),
    ])
}

fn receipt(
    verdict: CommandVerdict,
    effect: ActionEffect,
    code: Option<&str>,
    detail: Value,
) -> Value {
    serde_json::to_value(CommandReceipt {
        verdict,
        effect,
        snapshot_id: Some(SnapshotId::new(SNAPSHOT).unwrap()),
        error_code: code.map(str::to_owned),
        nothing_sent: effect == ActionEffect::NotSent,
        detail,
    })
    .unwrap()
}

/// Fake sidecar: `observe` returns the #4777 tree, every ref `tap` is refused with
/// `target_covered` (what the pinned sidecar answers on that screen), and `live_input` events
/// are recorded and acknowledged.
fn spawn_fake_sidecar(
    sock: &std::path::Path,
    reason: Option<&'static str>,
) -> (tokio::task::JoinHandle<()>, Arc<Mutex<Vec<Value>>>) {
    let listener = UnixListener::bind(sock).unwrap();
    let live = Arc::new(Mutex::new(Vec::new()));
    let live_in_task = Arc::clone(&live);
    let task = tokio::spawn(async move {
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
            let id = req["id"].clone();
            let result = match req["method"].as_str().unwrap_or("") {
                "observe" => receipt(
                    CommandVerdict::Confirmed,
                    ActionEffect::Done,
                    None,
                    json!({
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "snapshotId": SNAPSHOT,
                        "platform": "ios_simulator",
                        "orientation": "portrait",
                        "foregroundBundle": "si.goat.goat2.mobile",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": issue_4777_elements(),
                    }),
                ),
                "act" if req["params"]["command"]["type"] == "tap" => receipt(
                    CommandVerdict::Refused,
                    ActionEffect::NotSent,
                    Some("target_covered"),
                    match reason {
                        Some(reason) => json!({ "method": "phone.tap", "reason": reason }),
                        None => json!({ "method": "phone.tap" }),
                    },
                ),
                "live_input" => {
                    live_in_task
                        .lock()
                        .unwrap()
                        .push(req["params"]["event"].clone());
                    json!({ "effect": "done" })
                }
                _ => json!({}),
            };
            let mut out = json!({ "id": id, "ok": true, "result": result }).to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    (task, live)
}

fn ctx(call_id: u64) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("t-4777"),
        run_id: RunId::new("run-4777"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id,
        binding: Some(PhoneBinding {
            device_id: DEVICE.to_owned(),
            control_epoch: Some(7),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

async fn engine_after_observe(
    sock: &std::path::Path,
) -> (Goat2PhoneEngine, Arc<Goat2PhoneAdapter>) {
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(sock));
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    engine
        .call(ctx(1), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe succeeds");
    (engine, adapter)
}

#[tokio::test]
async fn ref_tap_on_header_button_above_keyboard_lands_despite_full_screen_tab_container() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cover-4777.sock");
    let (server, live) = spawn_fake_sidecar(&sock, SAME_WINDOW);
    let (engine, adapter) = engine_after_observe(&sock).await;

    let reply = engine
        .call(ctx(2), PhoneMethod::PhoneTap, json!({ "ref": "@e3" }))
        .await
        .expect("a visible header button above the keyboard is tappable by ref");

    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["verdict"], "delivered", "{}", reply.value);
    assert_eq!(reply.value["screenVerified"], false);
    assert_eq!(reply.value["refId"], "@e3");
    assert_eq!(reply.value["x"], 364.0);
    assert_eq!(reply.value["y"], 84.0);
    assert_eq!(
        reply.value["coverRecheck"],
        json!({ "sidecarRefusal": "target_covered", "ignoredContainers": ["navigation_bar", "tab"] }),
        "{}",
        reply.value
    );
    let sent = live.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "touch begin + touch end: {sent:?}");
    for (event, kind) in sent.iter().zip(["touchBegin", "touchEnd"]) {
        assert_eq!(event["type"], kind, "{event}");
        assert_eq!(event["x"], 364.0, "{event}");
        assert_eq!(event["y"], 84.0, "{event}");
    }
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
    server.abort();
}

#[tokio::test]
async fn ref_tap_on_button_overlapping_non_secure_keyboard_lands_while_secure_overlay_stays_refused()
 {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cover-kbd.sock");
    let (server, live) = spawn_fake_sidecar(&sock, SAME_WINDOW);
    let (engine, adapter) = engine_after_observe(&sock).await;

    // Non-secure keyboard overlay no longer blocks taps at host cover recheck.
    let reply = engine
        .call(ctx(2), PhoneMethod::PhoneTap, json!({ "ref": "@e5" }))
        .await
        .expect("non-secure keyboard overlay must not block ref tap");

    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["refId"], "@e5");
    assert_eq!(reply.value["x"], 200.0);
    assert_eq!(reply.value["y"], 720.0);
    let sent = live.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "touch begin + touch end: {sent:?}");
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
    server.abort();

    // A secure/password element covering the target center MUST still fail closed with nothing sent.
    let sec_sock = dir.path().join("cover-secure.sock");
    let listener = UnixListener::bind(&sec_sock).unwrap();
    let sec_live = Arc::new(Mutex::new(Vec::new()));
    let sec_live_in_task = Arc::clone(&sec_live);
    let sec_server = tokio::spawn(async move {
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
            let id = req["id"].clone();
            let result = match req["method"].as_str().unwrap_or("") {
                "observe" => receipt(
                    CommandVerdict::Confirmed,
                    ActionEffect::Done,
                    None,
                    json!({
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "snapshotId": SNAPSHOT,
                        "platform": "ios_simulator",
                        "orientation": "portrait",
                        "foregroundBundle": "si.goat.goat2.mobile",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": [
                            element("@e1", "button", "Submit", [100.0, 200.0, 120.0, 44.0]),
                            {
                                "elementRef": { "snapshotId": SNAPSHOT, "refId": "@e2" },
                                "role": "secure_text_field",
                                "label": "Password",
                                "value": null,
                                "bounds": { "x": 80.0, "y": 190.0, "width": 200.0, "height": 64.0 },
                                "enabled": true,
                                "isSecure": true
                            }
                        ],
                    }),
                ),
                "act" if req["params"]["command"]["type"] == "tap" => receipt(
                    CommandVerdict::Refused,
                    ActionEffect::NotSent,
                    Some("target_covered"),
                    json!({ "method": "phone.tap", "reason": SAME_WINDOW }),
                ),
                "live_input" => {
                    sec_live_in_task
                        .lock()
                        .unwrap()
                        .push(req["params"]["event"].clone());
                    json!({ "effect": "done" })
                }
                _ => json!({}),
            };
            let mut out = json!({ "id": id, "ok": true, "result": result }).to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    let (sec_engine, _sec_adapter) = engine_after_observe(&sec_sock).await;
    let err = sec_engine
        .call(ctx(3), PhoneMethod::PhoneTap, json!({ "ref": "@e1" }))
        .await
        .expect_err("a secure element covering the target must fail closed");
    assert_eq!(err.effect, Effect::NotSent);
    assert_eq!(
        err.raw_code.as_ref().map(|c| c.as_str()),
        Some("target_covered")
    );
    assert!(
        sec_live.lock().unwrap().is_empty(),
        "nothing may reach the phone when a secure element covers the target"
    );
    sec_server.abort();
}

#[tokio::test]
async fn ref_tap_against_an_older_snapshot_keeps_the_sidecar_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cover-stale.sock");
    let (server, live) = spawn_fake_sidecar(&sock, SAME_WINDOW);
    let (engine, _adapter) = engine_after_observe(&sock).await;

    let err = engine
        .call(
            ctx(2),
            PhoneMethod::PhoneTap,
            json!({ "ref": "@e3", "snapshotId": "snap_older" }),
        )
        .await
        .expect_err("GOAT cannot recheck cover on a snapshot it does not hold");

    assert_eq!(err.effect, Effect::NotSent);
    assert_eq!(
        err.raw_code.as_ref().map(|c| c.as_str()),
        Some("target_covered")
    );
    assert!(live.lock().unwrap().is_empty());
    server.abort();
}

/// Non-secure higher-layer or unexplained AX cover refusals fall back to a point tap on the
/// target center instead of blocking normal app usage with an AX geometry heuristic.
#[tokio::test]
async fn higher_layer_and_unexplained_non_secure_cover_refusals_fall_back_to_point_tap() {
    for (name, reason) in [("layer", HIGHER_LAYER), ("none", None)] {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join(format!("cover-{name}.sock"));
        let (server, live) = spawn_fake_sidecar(&sock, reason);
        let (engine, _adapter) = engine_after_observe(&sock).await;

        let reply = engine
            .call(ctx(2), PhoneMethod::PhoneTap, json!({ "ref": "@e3" }))
            .await
            .expect("non-secure cover refusal must fall back to point tap");

        assert_eq!(reply.effect, Effect::Started, "{name}");
        assert_eq!(reply.value["refId"], "@e3", "{name}");
        assert_eq!(reply.value["x"], 364.0, "{name}");
        assert_eq!(reply.value["y"], 84.0, "{name}");
        assert_eq!(live.lock().unwrap().len(), 2, "{name}");
        server.abort();
    }
}

#[tokio::test]
async fn ref_tap_on_ios_system_alert_button_recovers_from_5point_scrollbar_occlusion() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cover-6586.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let live = Arc::new(Mutex::new(Vec::new()));
    let live_in_task = Arc::clone(&live);
    let server = tokio::spawn(async move {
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
            let id = req["id"].clone();
            let result = match req["method"].as_str().unwrap_or("") {
                "observe" => receipt(
                    CommandVerdict::Confirmed,
                    ActionEffect::Done,
                    None,
                    json!({
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "snapshotId": SNAPSHOT,
                        "platform": "ios_simulator",
                        "orientation": "portrait",
                        "foregroundBundle": "com.apple.springboard",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": [
                            element("@e1", "tab", "", [0.0, 0.0, 402.0, 874.0]),
                            element("@e2", "table", "Allow “Maps” to use your location?", [41.0, 278.0, 320.0, 346.0]),
                            element("@e8", "tab", "", [41.0, 432.0, 320.0, 192.0]),
                            element("@e9", "button", "Allow Once", [57.0, 448.0, 288.0, 48.0]),
                            element("@e10", "button", "Allow While Using App", [57.0, 504.0, 288.0, 48.0]),
                            element("@e11", "button", "Don’t Allow", [57.0, 560.0, 288.0, 48.0]),
                            element("@e12", "slider", "Vertical scroll bar, 1 page", [328.0, 432.0, 30.0, 192.0]),
                            element("@e13", "slider", "Horizontal scroll bar, 1 page", [41.0, 591.0, 320.0, 30.0]),
                        ],
                    }),
                ),
                "act" if req["params"]["command"]["type"] == "tap" => receipt(
                    CommandVerdict::Refused,
                    ActionEffect::NotSent,
                    Some("target_covered"),
                    json!({
                        "method": "phone.tap",
                        "reason": "target is majority-occluded across 5-point sampling",
                    }),
                ),
                "live_input" => {
                    live_in_task
                        .lock()
                        .unwrap()
                        .push(req["params"]["event"].clone());
                    json!({ "effect": "done" })
                }
                _ => json!({}),
            };
            let mut out = json!({ "id": id, "ok": true, "result": result }).to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let (engine, adapter) = engine_after_observe(&sock).await;
    let reply = engine
        .call(ctx(2), PhoneMethod::PhoneTap, json!({ "ref": "@e11" }))
        .await
        .expect(
            "system alert button overlapped only by scroll bar indicators must be tappable by ref",
        );
    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["refId"], "@e11");
    assert_eq!(reply.value["x"], 201.0);
    assert_eq!(reply.value["y"], 584.0);
    let sent = live.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "touch begin + touch end: {sent:?}");
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
    server.abort();
}

#[tokio::test]
async fn cover_recheck_tap_point_fallback_skips_redundant_foreground_probes() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cover-tap-point-fast.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let bg_observe_calls = Arc::new(AtomicUsize::new(0));
    let tap_point_calls = Arc::new(AtomicUsize::new(0));
    let probe_ref = Arc::clone(&probe_calls);
    let bg_ref = Arc::clone(&bg_observe_calls);
    let tap_ref = Arc::clone(&tap_point_calls);

    let server = tokio::spawn(async move {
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
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let result = match method {
                "status" => json!({
                    "capabilities": {
                        "foregroundBinding": true,
                        "probeForeground": true,
                        "tapPoint": true
                    }
                }),
                "probe_foreground" => {
                    probe_ref.fetch_add(1, Ordering::SeqCst);
                    json!({
                        "foregroundBundle": "si.goat.goat2.native",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "surfaceAttested": true
                    })
                }
                "observe" => {
                    if req["params"]["background"] == true {
                        bg_ref.fetch_add(1, Ordering::SeqCst);
                    }
                    json!({
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_backdrop_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": DEVICE,
                            "platform": "physical_ios",
                            "foregroundBundle": "si.goat.goat2.native",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "surfaceAttested": true,
                            "elements": [
                                { "elementRef": { "snapshotId": "snap_backdrop_1", "refId": "@e1" }, "role": "window", "label": "", "bounds": { "x": 0.0, "y": 0.0, "width": 430.0, "height": 932.0 }, "enabled": true, "isSecure": false },
                                { "elementRef": { "snapshotId": "snap_backdrop_1", "refId": "@e2" }, "role": "button", "label": "닫기", "bounds": { "x": 0.0, "y": 59.0, "width": 430.0, "height": 839.0 }, "enabled": true, "isSecure": false },
                                { "elementRef": { "snapshotId": "snap_backdrop_1", "refId": "@e3" }, "role": "button", "label": "Continue", "bounds": { "x": 40.0, "y": 200.0, "width": 160.0, "height": 44.0 }, "enabled": true, "isSecure": false }
                            ]
                        }
                    })
                }
                "act" => json!({
                    "verdict": "refused",
                    "effect": "not_sent",
                    "snapshotId": null,
                    "errorCode": "target_covered",
                    "nothingSent": true,
                    "detail": { "reason": SAME_WINDOW }
                }),
                "tap_point" => {
                    tap_ref.fetch_add(1, Ordering::SeqCst);
                    json!({
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.tapPoint",
                            "x": req["params"]["x"],
                            "y": req["params"]["y"]
                        }
                    })
                }
                _ => json!({}),
            };
            let mut out = json!({ "id": id, "ok": true, "result": result }).to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let (engine, _adapter) = engine_after_observe(&sock).await;
    let mut tap_ctx = ctx(2);
    tap_ctx.deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let reply = engine
        .call(tap_ctx, PhoneMethod::PhoneTap, json!({ "ref": "@e3" }))
        .await
        .expect("backdrop-covered ref tap should fall back to atomic tap_point");
    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["refId"], "@e3");
    assert_eq!(reply.value["x"], 120.0);
    assert_eq!(reply.value["y"], 222.0);
    assert_eq!(tap_point_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        probe_calls.load(Ordering::SeqCst),
        0,
        "fresh observe + coverRecheck tap_point fallback must not issue redundant probe_foreground RPCs"
    );
    assert_eq!(
        bg_observe_calls.load(Ordering::SeqCst),
        0,
        "coverRecheck tap_point fallback must not repeat full observe_background RPCs"
    );
    server.abort();
}
