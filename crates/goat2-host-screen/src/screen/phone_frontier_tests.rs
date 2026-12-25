//! Focused tests for 4-tier bottom-bar-preserving observe trimming, keyboardSummary propagation,
//! `coordSpace: "screenshot"` scaling, top-5 `@eN` candidate hints, recovery playbooks, secret-free
//! `lastActions` ring, busy-code `NotSent` mapping, and gesture/recording phone engine handlers.

use std::sync::Arc;

use goat2_contracts::{RunId, ThreadId};
use goat2_phone::{Goat2PhoneAdapter, MockPhoneDriver};
use serde_json::{Value, json};

use super::observe_image::fit_observe_elements;
use super::{
    AllowAllPhonePolicy, AppLimits, Effect, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx,
    PhoneEngine, PhoneMethod,
};

fn test_ctx(binding: Option<PhoneBinding>, return_bytes: u32) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("frontier-thread"),
        run_id: RunId::new("frontier-run"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding,
        target_ref: None,
        limits: AppLimits {
            return_bytes,
            ..AppLimits::default()
        },
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(30),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

fn make_el(idx: usize, role: &str, label: &str, y: f64, is_secure: bool) -> Value {
    json!({
        "elementRef": { "snapshotId": "snap_1", "refId": format!("@e{idx}") },
        "role": role,
        "label": label,
        "value": null,
        "bounds": { "x": 10.0, "y": y, "width": 100.0, "height": 40.0 },
        "enabled": true,
        "isSecure": is_secure
    })
}

#[test]
fn fit_observe_elements_preserves_4_tier_bottom_bar_and_restores_original_order() {
    let mut payload = json!({
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
        "viewportWidth": 400.0,
        "viewportHeight": 800.0,
        "keyboard_summary": {
            "visible": true,
            "omittedKeyCount": 26,
            "actionKeys": ["@e99"]
        },
        "elements": [
            make_el(1, "static_text", "Header Title", 20.0, false),          // Tier 3 (top 15%)
            make_el(2, "static_text", "Body paragraph 1", 300.0, false),     // Tier 4
            make_el(3, "static_text", "Body paragraph 2", 360.0, false),     // Tier 4
            make_el(4, "button", "Primary CTA", 420.0, false),               // Tier 2 (interactive)
            make_el(5, "secure_text_field", "Password", 480.0, true),        // Tier 1 (is_secure)
            make_el(6, "button", "Home Tab", 740.0, false),                  // Tier 1 (bottom 25%)
            make_el(7, "tab_bar", "Bottom Navigation", 750.0, false)         // Tier 1 (bottom bar)
        ]
    });

    // Limit to 4 elements: must keep all 3 Tier 1 elements (@e5, @e6, @e7) + 1 Tier 2 (@e4),
    // dropping Tier 3 (@e1) and Tier 4 (@e2, @e3), and restoring original @eN order: @e4, @e5, @e6, @e7!
    fit_observe_elements(&mut payload, Some(4), 64 * 1024);

    assert_eq!(payload["totalElements"], json!(7));
    assert_eq!(payload["returnedElements"], json!(4));
    assert_eq!(payload["elementsTruncated"], json!(true));
    assert_eq!(payload["keyboardSummary"]["visible"], json!(true));
    assert_eq!(payload["keyboardSummary"]["omittedKeyCount"], json!(26));

    let refs: Vec<&str> = payload["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|el| el["elementRef"]["refId"].as_str().unwrap())
        .collect();
    assert_eq!(refs, vec!["@e4", "@e5", "@e6", "@e7"]);
}

#[cfg(unix)]
#[tokio::test]
async fn coord_space_screenshot_scaling_candidate_hints_and_secret_free_last_actions() {
    use base64::Engine as _;
    use image::ImageEncoder as _;
    use image::codecs::png::PngEncoder;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let mut img = image::RgbaImage::new(780, 1688); // 2x logical 390x844
    for p in img.pixels_mut() {
        *p = image::Rgba([20, 40, 60, 255]);
    }
    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(img.as_raw(), 780, 1688, image::ExtendedColorType::Rgba8)
        .unwrap();
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let recorded_taps: Arc<std::sync::Mutex<Vec<(f64, f64)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let taps_ref = Arc::clone(&recorded_taps);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let png = png_b64.clone();
            let taps = Arc::clone(&taps_ref);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                if let Ok(n) = reader.read_line(&mut line).await
                    && n > 0
                    && let Ok(req) = serde_json::from_str::<Value>(&line)
                {
                    let id = req.get("id").cloned().unwrap_or(Value::Null);
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                    let mut resp = match method {
                        "status" => json!({
                            "ok": true,
                            "result": {
                                "capabilities": {
                                    "foregroundBinding": true,
                                    "atomicSwipeSecureScreening": true,
                                    "probeForeground": true,
                                    "tapPoint": true
                                }
                            }
                        }),
                        "probe_foreground" => json!({
                            "ok": true,
                            "result": {
                                "foregroundBundle": "com.example.shop",
                                "locked": false,
                                "secureScreenDetected": false,
                                "privacyCurtainActive": false,
                                "surfaceAttested": true
                            }
                        }),
                        "observe" => json!({
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": "snap_1",
                                "errorCode": null,
                                "nothingSent": false,
                                "detail": {
                                    "deviceId": "dev-1",
                                    "platform": "physical_ios",
                                    "orientation": "portrait",
                                    "foregroundBundle": "com.example.shop",
                                    "locked": false,
                                    "secureScreenDetected": false,
                                    "privacyCurtainActive": false,
                                    "hasPasswordField": true,
                                    "maskedRegions": [
                                        { "x": 10.0, "y": 220.0, "width": 100.0, "height": 40.0 }
                                    ],
                                    "viewportWidth": 390.0,
                                    "viewportHeight": 844.0,
                                    "screenshotBase64": png,
                                    "keyboardSummary": { "visible": true, "omittedKeyCount": 26, "actionKeys": ["@e7"] },
                                    "elements": [
                                        make_el(1, "text_field", "Email", 100.0, false),
                                        make_el(2, "text_field", "Username", 160.0, false),
                                        make_el(3, "secure_text_field", "SecretPasswordLabel", 220.0, true),
                                        make_el(4, "button", "Submit", 300.0, false),
                                        make_el(5, "button", "Cancel", 360.0, false),
                                        make_el(6, "button", "Help", 420.0, false),
                                        make_el(7, "keyboard_key", "Done", 780.0, false)
                                    ]
                                }
                            }
                        }),
                        "tap_point" => {
                            let x = params["x"].as_f64().unwrap_or(0.0);
                            let y = params["y"].as_f64().unwrap_or(0.0);
                            taps.lock().unwrap().push((x, y));
                            json!({
                                "ok": true,
                                "result": {
                                    "verdict": "confirmed",
                                    "effect": "done",
                                    "snapshotId": null,
                                    "errorCode": null,
                                    "nothingSent": false,
                                    "detail": { "method": "phone.tapPoint", "x": x, "y": y }
                                }
                            })
                        }
                        "act" => {
                            let cmd_type = params["command"]["type"].as_str().unwrap_or("");
                            if cmd_type == "fill" {
                                json!({
                                    "ok": false,
                                    "error": {
                                        "code": "no_focused_field",
                                        "message": "no focused text input"
                                    }
                                })
                            } else if cmd_type == "tap" {
                                json!({
                                    "ok": false,
                                    "error": {
                                        "code": "ambiguous_selector",
                                        "message": "multiple controls matched"
                                    }
                                })
                            } else {
                                json!({
                                    "ok": false,
                                    "error": {
                                        "code": "uiautomation_busy",
                                        "message": "UiAutomation busy"
                                    }
                                })
                            }
                        }
                        _ => {
                            json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
                        }
                    };
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert("id".to_owned(), id);
                    }
                    let mut out = serde_json::to_vec(&resp).unwrap();
                    out.push(b'\n');
                    let _ = write_half.write_all(&out).await;
                    let _ = write_half.flush().await;
                }
            });
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let binding = PhoneBinding {
        device_id: "dev-1".into(),
        control_epoch: Some(1),
        host: None,
    };

    // 1. Before any screenshot observe, coordSpace: "screenshot" fails closed.
    let uncal = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneTap,
            json!({ "x": 200.0, "y": 400.0, "coordSpace": "screenshot" }),
        )
        .await
        .unwrap_err();
    assert_eq!(uncal.code(), "coord_space_uncalibrated");
    assert_eq!(uncal.effect(), Effect::NotSent);

    // 2. Observe with screenshot calibrates 2x scale (780x1688 -> 390x844) and keeps keyboardSummary.
    let obs = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .unwrap();
    assert_eq!(obs.value["imageIncluded"], json!(true));
    assert_eq!(obs.value["keyboardSummary"]["visible"], json!(true));

    // 3. Screenshot tap at (200, 400) auto-scales to logical (100, 200) and uses atomic tap_point.
    let tap = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneTap,
            json!({ "x": 200.0, "y": 400.0, "coordSpace": "screenshot" }),
        )
        .await
        .unwrap();
    assert_eq!(tap.effect, Effect::Started);
    assert_eq!(*recorded_taps.lock().unwrap(), vec![(100.0, 200.0)]);

    // 4. no_focused_field returns top-5 input candidates with secure label redacted.
    let no_focus = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneType,
            json!({ "ref": "@e1", "text": "SUPER_SECRET_DRAFT_TEXT" }),
        )
        .await
        .unwrap_err();
    assert_eq!(no_focus.code(), "no_focused_field");
    assert_eq!(no_focus.effect(), Effect::NotSent);
    assert!(no_focus.next_step().unwrap().contains("suggested @eN"));
    let focus_cands = no_focus.candidates();
    assert_eq!(focus_cands.len(), 3);
    assert_eq!(focus_cands[0].ref_id, "@e1");
    assert_eq!(focus_cands[2].ref_id, "@e3");
    assert_eq!(focus_cands[2].label, "[REDACTED:secure_field]");
    assert!(!format!("{no_focus:?}").contains("SecretPasswordLabel"));

    // 5. ambiguous_selector returns at most top-5 candidates.
    let ambig = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneTap,
            json!({ "ref": "@e4" }),
        )
        .await
        .unwrap_err();
    assert_eq!(ambig.code(), "ambiguous_selector");
    assert_eq!(ambig.candidates().len(), 5);

    // 6. uiautomation_busy maps to Effect::NotSent (NOT Unknown) with retry playbook.
    let busy = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhonePress,
            json!({ "button": "home" }),
        )
        .await
        .unwrap_err();
    assert_eq!(busy.code(), "uiautomation_busy");
    assert_eq!(busy.effect(), Effect::NotSent);
    assert!(busy.nothing_sent());

    // 7. last_actions ring is bounded to 10 and strictly secret-free.
    for _ in 0..8 {
        let _ = engine
            .call(
                test_ctx(Some(binding.clone()), 64 * 1024),
                PhoneMethod::PhoneFillSecret,
                json!({ "handle": "vault_passcode", "mode": "keypad" }),
            )
            .await;
    }
    let actions = engine.last_actions("dev-1");
    assert_eq!(actions.len(), 10);
    let serialized = serde_json::to_string(&actions).unwrap();
    assert!(!serialized.contains("SUPER_SECRET_DRAFT_TEXT"));
    assert!(!serialized.contains("vault_passcode"));
    assert!(actions.last().unwrap().redacted);

    server.abort();
}

#[tokio::test]
async fn gesture_methods_pinch_rotate_and_scroll_until_visible_dispatch_on_mock_driver() {
    let driver = Arc::new(MockPhoneDriver::default());
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::default());
    let device_id = driver.descriptor().device_id;
    adapter
        .register_device_driver(driver.descriptor(), driver)
        .await;
    let lease = adapter
        .claim_control(&device_id, "gesture-test")
        .await
        .unwrap();
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let binding = PhoneBinding {
        device_id,
        control_epoch: Some(lease.control_epoch),
        host: None,
    };

    let _ = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneObserve,
            json!({}),
        )
        .await
        .unwrap();

    let pinch = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhonePinch,
            json!({ "centerX": 150.0, "centerY": 300.0, "scale": 1.8 }),
        )
        .await
        .unwrap();
    assert_eq!(pinch.effect, Effect::Started);

    let rotate = engine
        .call(
            test_ctx(Some(binding.clone()), 64 * 1024),
            PhoneMethod::PhoneRotate,
            json!({ "centerX": 150.0, "centerY": 300.0, "angleRadians": 0.785 }),
        )
        .await
        .unwrap();
    assert_eq!(rotate.effect, Effect::Started);

    let scroll = engine
        .call(
            test_ctx(Some(binding), 64 * 1024),
            PhoneMethod::PhoneScrollUntilVisible,
            json!({ "targetText": "Settings", "direction": "down", "maxSwipes": 4 }),
        )
        .await
        .unwrap();
    assert_eq!(scroll.effect, Effect::Started);
}
