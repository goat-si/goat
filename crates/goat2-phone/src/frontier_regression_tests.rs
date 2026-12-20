//! Regression tests for scroll-fallback effect aggregation & per-step command IDs, Windows
//! named-pipe peer identity checks, `probeForeground` / cached-foreground multi-surface &
//! `secureOverlayDetected` fail-closed guards, and `scroll_until_visible` validation parity.

#[cfg(unix)]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(unix)]
use serde_json::Value;
use serde_json::json;

use crate::guards::detail_has_attested_surface_metadata;
use crate::sidecar::winpipe::verify_windows_peer_identity;
#[cfg(unix)]
use crate::{
    ActionEffect, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand, ScrollDirection,
};
use crate::{
    DenylistPolicyGuard, PhoneError, ScrollUntilVisibleOptions, detect_sensitive_surface_leak,
};

#[test]
fn scroll_until_visible_requires_target_text_or_ref_id() {
    let role_only = ScrollUntilVisibleOptions {
        target_role: Some("button".to_owned()),
        ..ScrollUntilVisibleOptions::default()
    };
    assert!(
        matches!(role_only.validate(), Err(PhoneError::InvalidArgument(_))),
        "targetRole alone must be rejected without targetText or targetRefId"
    );
    let with_text = ScrollUntilVisibleOptions {
        target_text: Some("Continue".to_owned()),
        ..ScrollUntilVisibleOptions::default()
    };
    assert!(with_text.validate().is_ok());

    let with_ref = ScrollUntilVisibleOptions {
        target_ref_id: Some("@e3".to_owned()),
        ..ScrollUntilVisibleOptions::default()
    };
    assert!(with_ref.validate().is_ok());
}

#[test]
fn windows_pipe_peer_identity_fails_closed_on_missing_or_mismatched_pid() {
    assert!(matches!(
        verify_windows_peer_identity(None, None),
        Err(PhoneError::ControlLocked(_))
    ));
    assert!(matches!(
        verify_windows_peer_identity(Some(0), None),
        Err(PhoneError::ControlLocked(_))
    ));
    let peer_a = verify_windows_peer_identity(Some(4242), None).expect("valid server pid");
    assert_eq!(peer_a.peer_pid, Some(4242));
    assert_eq!(
        verify_windows_peer_identity(Some(4242), Some(peer_a)).unwrap(),
        peer_a
    );
    assert!(matches!(
        verify_windows_peer_identity(Some(9999), Some(peer_a)),
        Err(PhoneError::ControlLocked(_))
    ));
}

#[test]
fn secure_overlay_detected_field_triggers_sensitive_surface_refusal() {
    let guard = DenylistPolicyGuard::default_sensitive();

    let camel = detect_sensitive_surface_leak(
        &guard,
        &json!({
            "foregroundBundle": "com.example.shop",
            "surfaceAttested": true,
            "secureOverlayDetected": true
        }),
    )
    .expect("secureOverlayDetected=true must trigger leak refusal");
    assert_eq!(camel.code, "secure_overlay_detected");

    let snake = detect_sensitive_surface_leak(
        &guard,
        &json!({
            "foreground_bundle": "com.example.shop",
            "secure_overlay_detected": true
        }),
    )
    .expect("secure_overlay_detected=true must trigger leak refusal");
    assert_eq!(snake.code, "secure_overlay_detected");

    assert!(
        detect_sensitive_surface_leak(
            &guard,
            &json!({
                "foregroundBundle": "com.example.shop",
                "surfaceAttested": true,
                "secureOverlayDetected": false
            })
        )
        .is_none()
    );

    // Typed surface-attestation validation rejects null and wrong JSON value types.
    assert!(!detail_has_attested_surface_metadata(&json!({
        "surfaceAttested": true,
        "secureOverlayDetected": null
    })));
    assert!(!detail_has_attested_surface_metadata(&json!({
        "surfaceAttested": true,
        "windows": "not-an-array"
    })));
    assert!(!detail_has_attested_surface_metadata(&json!({
        "visibleWindows": [],
        "recentsActive": false,
        "notificationShadeOpen": false,
        "secureOverlayDetected": null
    })));
    assert!(!detail_has_attested_surface_metadata(&json!({
        "surfaceAttested": true,
        "surface_attested": false
    })));
    for conflicting in [
        json!({ "surfaceAttested": true, "surface_attested": false }),
        json!({ "surfaceAttested": false, "surface_attested": true }),
    ] {
        assert!(
            crate::guards::detect_sensitive_surface_leak_excluding_unattested(&guard, &conflicting)
                .is_some_and(|leak| leak.code == "surface_metadata_invalid")
        );
    }
    assert!(detail_has_attested_surface_metadata(&json!({
        "visibleWindows": [],
        "recentsActive": false,
        "notificationShadeOpen": false,
        "secureOverlayDetected": false
    })));
}

#[cfg(unix)]
async fn spawn_sidecar<F>(
    handler: F,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    tokio::task::JoinHandle<()>,
)
where
    F: Fn(&str, &Value) -> Value + Send + Sync + 'static,
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let handler = Arc::new(handler);
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let h = Arc::clone(&handler);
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
                    let mut resp = h(method, &params);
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
    (dir, sock_path, handle)
}

#[cfg(unix)]
#[tokio::test]
async fn scroll_fallback_aggregates_post_first_swipe_error_and_uses_distinct_step_ids() {
    let swipe_cmd_ids: Arc<std::sync::Mutex<Vec<Option<String>>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let ids_ref = Arc::clone(&swipe_cmd_ids);
    let observe_count = Arc::new(AtomicUsize::new(0));
    let obs_ref = Arc::clone(&observe_count);

    let (_dir, sock_path, server) = spawn_sidecar(move |method, params| match method {
        "status" => json!({
            "ok": true,
            "result": { "capabilities": { "foregroundBinding": true } }
        }),
        "scroll_until_visible" => json!({
            "ok": false,
            "error": { "code": "method_not_found", "message": "not implemented" }
        }),
        "observe" => {
            let n = obs_ref.fetch_add(1, Ordering::SeqCst) + 1;
            if n <= 3 {
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": format!("snap_{n}"),
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "deviceId": "dev-1",
                            "foregroundBundle": "com.example.feed",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "viewportWidth": 390.0,
                            "viewportHeight": 844.0,
                            "elements": []
                        }
                    }
                })
            } else {
                // Fail observe AFTER swipe 2 already landed.
                json!({
                    "ok": false,
                    "error": { "code": "uiautomation_busy", "message": "busy after swipe" }
                })
            }
        }
        "act" => {
            let cid = params
                .get("commandId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            ids_ref.lock().unwrap().push(cid);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {}
                }
            })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let mut target = CommandTarget::with_epoch("dev-1", 1);
    target.command_id = Some("op-scroll-1".to_owned());

    let cmd = PhoneCommand::ScrollUntilVisible {
        options: ScrollUntilVisibleOptions {
            target_text: Some("Bottom Item".to_owned()),
            direction: ScrollDirection::Down,
            max_swipes: 3,
            ..ScrollUntilVisibleOptions::default()
        },
    };
    let first = adapter.act(target.clone(), cmd.clone()).await;
    assert_eq!(first.verdict, CommandVerdict::Refused);
    assert_eq!(
        first.effect,
        ActionEffect::Unknown,
        "post-swipe failure must never downgrade to NotSent"
    );
    assert!(!first.nothing_sent);
    assert_eq!(first.detail["swipesPerformed"], json!(2));

    let recorded_ids = swipe_cmd_ids.lock().unwrap().clone();
    assert_eq!(
        recorded_ids,
        vec![
            Some("op-scroll-1:step1".to_owned()),
            Some("op-scroll-1:step2".to_owned()),
        ]
    );

    // Retrying with the exact same operation_id must return the cached receipt (never replay swipes).
    let replay = adapter.act(target, cmd).await;
    assert_eq!(replay.effect, ActionEffect::Unknown);
    assert_eq!(swipe_cmd_ids.lock().unwrap().len(), 2);

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_probe_foreground_falls_back_to_observe_and_catches_split_screen_leak() {
    let observe_calls = Arc::new(AtomicUsize::new(0));
    let obs_ref = Arc::clone(&observe_calls);
    let (_dir, sock_path, server) = spawn_sidecar(move |method, _params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "probeForeground": true,
                    "tapPoint": true
                }
            }
        }),
        // Missing surfaceAttested / multi-window fields: must NOT bypass full background observe.
        "probe_foreground" => json!({
            "ok": true,
            "result": {
                "foregroundBundle": "com.example.notes",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false
            }
        }),
        "observe" => {
            obs_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_split",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "dev-1",
                        "foregroundBundle": "com.example.notes",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "visibleWindows": [
                            { "bundleId": "com.example.notes", "visible": true },
                            { "bundleId": "com.apple.Passwords", "visible": true }
                        ],
                        "elements": []
                    }
                }
            })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    adapter.guard_toggles().set_block_sensitive_apps(true);
    let target = CommandTarget::with_epoch("dev-1", 1);
    let receipt = adapter
        .act(
            target,
            PhoneCommand::Button {
                button: "volume_up".to_owned(),
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert_eq!(
        receipt.error_code.as_deref(),
        Some("sensitive_window_visible")
    );
    assert_eq!(
        observe_calls.load(Ordering::SeqCst),
        1,
        "unattested probe_foreground must fall back to full background observe"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn cached_observation_without_atomic_sidecar_guard_does_not_bypass_live_surface_screening() {
    let obs_calls = Arc::new(AtomicUsize::new(0));
    let obs_ref = Arc::clone(&obs_calls);
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_ref = Arc::clone(&probe_calls);
    let act_calls = Arc::new(AtomicUsize::new(0));
    let act_ref = Arc::clone(&act_calls);

    let (_dir, sock_path, server) = spawn_sidecar(move |method, _params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "dispatchSecurityGuard": true,
                    "atomicSwipeSecureScreening": true,
                    "atomicSurfaceLeakGuard": false,
                    "probeForeground": true
                }
            }
        }),
        "observe" => {
            let n = obs_ref.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // First observe omits multi-surface attestation -> `surface_screened` stays false.
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_unattested",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "deviceId": "dev-1",
                            "foregroundBundle": "com.example.notes",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": []
                        }
                    }
                })
            } else {
                // Second observe carries attested surface metadata -> `surface_screened` becomes true.
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_attested",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "deviceId": "dev-1",
                            "foregroundBundle": "com.example.notes",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "surfaceAttested": true,
                            "secureOverlayDetected": false,
                            "elements": []
                        }
                    }
                })
            }
        }
        // After observe was cached, a secure overlay appears while the same app remains foreground.
        "probe_foreground" => {
            probe_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "foregroundBundle": "com.example.notes",
                    "locked": false,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    "surfaceAttested": true,
                    "secureOverlayDetected": true
                }
            })
        }
        "act" => {
            act_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {}
                }
            })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let target = CommandTarget::with_epoch("dev-1", 1);

    // 1. Unattested observe must NOT mark `surface_screened = true`.
    let obs1 = adapter.observe(target.clone()).await;
    assert_eq!(obs1.verdict, CommandVerdict::Confirmed);
    assert!(!adapter.last_surface_screened_for_test("dev-1"));

    // 2. Attested observe marks `surface_screened = true`.
    let obs2 = adapter.observe(target.clone()).await;
    assert_eq!(obs2.verdict, CommandVerdict::Confirmed);
    assert!(adapter.last_surface_screened_for_test("dev-1"));

    // 3. Even with a clean attested cache, without `atomicSwipeSecureScreening` the subsequent
    // mutating action MUST NOT skip live screening; it probes live and catches the new overlay.
    let receipt = adapter
        .act(
            target,
            PhoneCommand::Button {
                button: "volume_up".to_owned(),
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert_eq!(
        receipt.error_code.as_deref(),
        Some("secure_overlay_detected")
    );
    assert_eq!(
        probe_calls.load(Ordering::SeqCst),
        1,
        "cached observation without atomic sidecar screening must still run live surface screening"
    );
    assert_eq!(act_calls.load(Ordering::SeqCst), 0);

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn observe_background_refuses_fail_closed_on_malformed_or_false_surface_metadata() {
    let cases = [
        (
            "null_secure_overlay",
            json!({ "secureOverlayDetected": null }),
        ),
        (
            "null_notification_center_active",
            json!({ "notificationCenterActive": null }),
        ),
        ("corrupt_windows", json!({ "windows": "corrupt" })),
        (
            "corrupt_overlay_bundles",
            json!({ "overlayBundles": "corrupt" }),
        ),
        (
            "explicit_false_attested",
            json!({ "surfaceAttested": false }),
        ),
        (
            "conflicting_surface_attested_aliases",
            json!({ "surfaceAttested": true, "surface_attested": false }),
        ),
    ];

    for (label, extra_fields) in cases {
        let act_calls = Arc::new(AtomicUsize::new(0));
        let act_ref = Arc::clone(&act_calls);
        let extra = extra_fields.clone();

        let (_dir, sock_path, server) = spawn_sidecar(move |method, _params| match method {
            "status" => json!({
                "ok": true,
                "result": {
                    "capabilities": {
                        "foregroundBinding": true
                    }
                }
            }),
            "observe" => {
                let mut detail = json!({
                    "deviceId": "dev-1",
                    "foregroundBundle": "com.example.notes",
                    "locked": false,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    "elements": []
                });
                if let (Some(dst), Some(src)) = (detail.as_object_mut(), extra.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_bad",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": detail
                    }
                })
            }
            "act" => {
                act_ref.fetch_add(1, Ordering::SeqCst);
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {}
                    }
                })
            }
            _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
        })
        .await;

        let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
        let receipt = adapter
            .act(
                CommandTarget::with_epoch("dev-1", 1),
                PhoneCommand::Button {
                    button: "volume_up".to_owned(),
                },
            )
            .await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{label}");
        assert_eq!(receipt.effect, ActionEffect::NotSent, "{label}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some("surface_metadata_invalid"),
            "{label}"
        );
        assert_eq!(act_calls.load(Ordering::SeqCst), 0, "{label}");

        server.abort();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_false_probe_foreground_falls_back_to_observe_and_confirms_tap() {
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_ref = Arc::clone(&probe_calls);
    let bg_observe_calls = Arc::new(AtomicUsize::new(0));
    let bg_obs_ref = Arc::clone(&bg_observe_calls);
    let act_calls = Arc::new(AtomicUsize::new(0));
    let act_ref = Arc::clone(&act_calls);

    let (_dir, sock_path, server) = spawn_sidecar(move |method, params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "probeForeground": true,
                    "tapPoint": true
                }
            }
        }),
        "probe_foreground" => {
            probe_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "foregroundBundle": "si.goat.goat2.native",
                    "locked": false,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    "surfaceAttested": false
                }
            })
        }
        "observe" => {
            if params.get("background").and_then(Value::as_bool) == Some(true) {
                bg_obs_ref.fetch_add(1, Ordering::SeqCst);
            }
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_ios_1",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "dev-ios-1",
                        "platform": "physical_ios",
                        "foregroundBundle": "si.goat.goat2.native",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "surfaceAttested": true,
                        "elements": [
                            { "refId": "@e1", "role": "button", "label": "Continue" }
                        ]
                    }
                }
            })
        }
        "act" => {
            act_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": { "method": "phone.tap" }
                }
            })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let target = CommandTarget::with_epoch("dev-ios-1", 1);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed, "{obs:?}");

    let tap = adapter
        .act(
            target,
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: Some(crate::SnapshotId("snap_ios_1".to_owned())),
            },
        )
        .await;
    assert_eq!(tap.verdict, CommandVerdict::Confirmed, "{tap:?}");
    assert_eq!(tap.effect, ActionEffect::Done, "{tap:?}");
    assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        bg_observe_calls.load(Ordering::SeqCst),
        1,
        "explicit surfaceAttested:false on probe_foreground must fall back to observe_background"
    );
    assert_eq!(act_calls.load(Ordering::SeqCst), 1);

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_false_probe_foreground_still_fails_closed_immediately_on_malformed_or_leak() {
    let cases = [
        (
            "malformed_visible_windows_null",
            json!({
                "foregroundBundle": "si.goat.goat2.native",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false,
                "visibleWindows": null
            }),
            "surface_metadata_invalid",
        ),
        (
            "malformed_secure_overlay_null",
            json!({
                "foregroundBundle": "si.goat.goat2.native",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false,
                "secureOverlayDetected": null
            }),
            "surface_metadata_invalid",
        ),
        (
            "denylisted_foreground_bundle",
            json!({
                "foregroundBundle": "com.1password.1password",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false
            }),
            "hard_denied_app",
        ),
        (
            "split_screen_sensitive_bundle",
            json!({
                "foregroundBundle": "si.goat.goat2.native",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false,
                "visibleWindows": [
                    { "bundleId": "si.goat.goat2.native", "visible": true },
                    { "bundleId": "com.apple.Passwords", "visible": true }
                ]
            }),
            "sensitive_window_visible",
        ),
        (
            "null_bundle_locked_unknown",
            json!({
                "foregroundBundle": null,
                "locked": null,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false
            }),
            "foreground_app_unknown",
        ),
        (
            "null_bundle_curtain_omitted",
            json!({
                "foregroundBundle": null,
                "locked": false,
                "secureScreenDetected": false,
                "surfaceAttested": false
            }),
            "foreground_app_unknown",
        ),
        (
            "null_bundle_secure_screen",
            json!({
                "foregroundBundle": null,
                "locked": false,
                "secureScreenDetected": true,
                "privacyCurtainActive": false,
                "surfaceAttested": false
            }),
            "secure_screen_detected",
        ),
        (
            "null_bundle_attested_true",
            json!({
                "foregroundBundle": null,
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": true
            }),
            "foreground_app_unknown",
        ),
    ];

    for (label, probe_result, expected_code) in cases {
        let observe_calls = Arc::new(AtomicUsize::new(0));
        let obs_ref = Arc::clone(&observe_calls);
        let act_calls = Arc::new(AtomicUsize::new(0));
        let act_ref = Arc::clone(&act_calls);
        let probe_body = probe_result.clone();

        let (_dir, sock_path, server) = spawn_sidecar(move |method, _params| match method {
            "status" => json!({
                "ok": true,
                "result": {
                    "capabilities": {
                        "foregroundBinding": true,
                        "probeForeground": true
                    }
                }
            }),
            "probe_foreground" => json!({ "ok": true, "result": probe_body }),
            "observe" => {
                obs_ref.fetch_add(1, Ordering::SeqCst);
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_should_not_run",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "deviceId": "dev-1",
                            "foregroundBundle": "si.goat.goat2.native",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "surfaceAttested": true,
                            "elements": []
                        }
                    }
                })
            }
            "act" => {
                act_ref.fetch_add(1, Ordering::SeqCst);
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {}
                    }
                })
            }
            _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
        })
        .await;

        let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
        adapter.guard_toggles().set_block_sensitive_apps(true);
        let receipt = adapter
            .act(
                CommandTarget::with_epoch("dev-1", 1),
                PhoneCommand::Button {
                    button: "volume_up".to_owned(),
                },
            )
            .await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{label}");
        assert_eq!(receipt.effect, ActionEffect::NotSent, "{label}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some(expected_code),
            "{label}: {receipt:?}"
        );
        assert_eq!(
            observe_calls.load(Ordering::SeqCst),
            0,
            "{label}: malformed or leaking probe_foreground must fail closed without observe_background"
        );
        assert_eq!(act_calls.load(Ordering::SeqCst), 0, "{label}");

        server.abort();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_false_probe_foreground_fails_closed_when_observe_fallback_is_also_unattested_or_unknown()
 {
    let cases = [
        (
            "observe_also_unattested",
            json!({
                "foregroundBundle": "si.goat.goat2.native",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false
            }),
            json!({
                "deviceId": "dev-1",
                "foregroundBundle": "si.goat.goat2.native",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false,
                "elements": []
            }),
            "surface_metadata_invalid",
        ),
        (
            "observe_also_null_foreground",
            json!({
                "foregroundBundle": null,
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false
            }),
            json!({
                "deviceId": "dev-1",
                "foregroundBundle": null,
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": true,
                "elements": []
            }),
            "foreground_app_unknown",
        ),
    ];

    for (label, probe_result, obs_detail, expected_code) in cases {
        let observe_calls = Arc::new(AtomicUsize::new(0));
        let obs_ref = Arc::clone(&observe_calls);
        let act_calls = Arc::new(AtomicUsize::new(0));
        let act_ref = Arc::clone(&act_calls);
        let probe_body = probe_result.clone();
        let detail_body = obs_detail.clone();

        let (_dir, sock_path, server) = spawn_sidecar(move |method, _params| match method {
            "status" => json!({
                "ok": true,
                "result": {
                    "capabilities": {
                        "foregroundBinding": true,
                        "probeForeground": true
                    }
                }
            }),
            "probe_foreground" => json!({ "ok": true, "result": probe_body }),
            "observe" => {
                obs_ref.fetch_add(1, Ordering::SeqCst);
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_fallback",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": detail_body
                    }
                })
            }
            "act" => {
                act_ref.fetch_add(1, Ordering::SeqCst);
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {}
                    }
                })
            }
            _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
        })
        .await;

        let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
        let receipt = adapter
            .act(
                CommandTarget::with_epoch("dev-1", 1),
                PhoneCommand::Button {
                    button: "volume_up".to_owned(),
                },
            )
            .await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{label}");
        assert_eq!(receipt.effect, ActionEffect::NotSent, "{label}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some(expected_code),
            "{label}: {receipt:?}"
        );
        assert_eq!(observe_calls.load(Ordering::SeqCst), 1, "{label}");
        assert_eq!(act_calls.load(Ordering::SeqCst), 0, "{label}");

        server.abort();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_false_probe_foreground_rejects_foreground_changed_without_observe_fallback() {
    let bg_observe_calls = Arc::new(AtomicUsize::new(0));
    let bg_obs_ref = Arc::clone(&bg_observe_calls);
    let act_calls = Arc::new(AtomicUsize::new(0));
    let act_ref = Arc::clone(&act_calls);

    let (_dir, sock_path, server) = spawn_sidecar(move |method, params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "probeForeground": true
                }
            }
        }),
        "observe" => {
            if params.get("background").and_then(Value::as_bool) == Some(true) {
                bg_obs_ref.fetch_add(1, Ordering::SeqCst);
            }
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_fg_1",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "dev-1",
                        "foregroundBundle": "si.goat.goat2.native",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "surfaceAttested": true,
                        "elements": [
                            { "refId": "@e1", "role": "button", "label": "Continue" }
                        ]
                    }
                }
            })
        }
        "probe_foreground" => json!({
            "ok": true,
            "result": {
                "foregroundBundle": "com.apple.mobilesafari",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": false
            }
        }),
        "act" => {
            act_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {}
                }
            })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let target = CommandTarget::with_epoch("dev-1", 1);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed, "{obs:?}");

    let tap = adapter
        .act(
            target,
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: Some(crate::SnapshotId("snap_fg_1".to_owned())),
            },
        )
        .await;
    assert_eq!(tap.verdict, CommandVerdict::Refused, "{tap:?}");
    assert_eq!(tap.effect, ActionEffect::NotSent, "{tap:?}");
    assert_eq!(
        tap.error_code.as_deref(),
        Some("foreground_changed"),
        "{tap:?}"
    );
    assert_eq!(
        bg_observe_calls.load(Ordering::SeqCst),
        0,
        "foreground_changed on unattested probe_foreground must fail closed immediately"
    );
    assert_eq!(act_calls.load(Ordering::SeqCst), 0);

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_false_probe_foreground_with_null_bundle_falls_back_to_observe_and_confirms_tap()
{
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_ref = Arc::clone(&probe_calls);
    let bg_observe_calls = Arc::new(AtomicUsize::new(0));
    let bg_obs_ref = Arc::clone(&bg_observe_calls);
    let act_calls = Arc::new(AtomicUsize::new(0));
    let act_ref = Arc::clone(&act_calls);

    let (_dir, sock_path, server) = spawn_sidecar(move |method, params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "probeForeground": true,
                    "tapPoint": true
                }
            }
        }),
        // Exact real iOS 27.3 FrontMostApp(4) 2s-timeout payload from agent-iphone.
        "probe_foreground" => {
            probe_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "foregroundBundle": null,
                    "locked": false,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    "surfaceAttested": false
                }
            })
        }
        "observe" => {
            if params.get("background").and_then(Value::as_bool) == Some(true) {
                bg_obs_ref.fetch_add(1, Ordering::SeqCst);
            }
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_ios_2",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "dev-ios-2",
                        "platform": "physical_ios",
                        "foregroundBundle": "si.goat.goat2.native",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "surfaceAttested": true,
                        "elements": [
                            { "refId": "@e1", "role": "button", "label": "Continue" }
                        ]
                    }
                }
            })
        }
        "act" => {
            act_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": { "method": "phone.tap" }
                }
            })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let target = CommandTarget::with_epoch("dev-ios-2", 1);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed, "{obs:?}");

    let tap = adapter
        .act(
            target,
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: Some(crate::SnapshotId("snap_ios_2".to_owned())),
            },
        )
        .await;
    assert_eq!(tap.verdict, CommandVerdict::Confirmed, "{tap:?}");
    assert_eq!(tap.effect, ActionEffect::Done, "{tap:?}");
    assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        bg_observe_calls.load(Ordering::SeqCst),
        1,
        "unattested probe_foreground with null bundle and unlocked+clear curtain must fall back to observe_background"
    );
    assert_eq!(act_calls.load(Ordering::SeqCst), 1);

    server.abort();
}
