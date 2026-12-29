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
use crate::test_sidecar::{DEVICE, Fake, observed, refused_with, status};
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
fn acted() -> Value {
    json!({"ok":true, "result":{
        "verdict":"confirmed", "effect":"done", "snapshotId":null,
        "errorCode":null, "nothingSent":false, "detail":{}
    }})
}

#[cfg(unix)]
#[tokio::test]
async fn scroll_fallback_aggregates_post_first_swipe_error_and_uses_distinct_step_ids() {
    let obs_ref = AtomicUsize::new(0);
    let fake = Fake::new(move |method, _| match method {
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
        "act" => acted(),
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    });
    let adapter = &fake.adapter;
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

    let swipes = fake.params("act");
    assert_eq!(swipes.len(), 2);
    assert_eq!(swipes[0]["commandId"], "op-scroll-1:step1");
    assert_eq!(swipes[1]["commandId"], "op-scroll-1:step2");

    // Retrying with the exact same operation_id must return the cached receipt (never replay swipes).
    let replay = adapter.act(target, cmd).await;
    assert_eq!(replay.effect, ActionEffect::Unknown);
    assert_eq!(fake.count("act"), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn unattested_probe_foreground_falls_back_to_observe_and_catches_split_screen_leak() {
    let fake = Fake::new(|method, _| match method {
        "status" => json!({"ok":true, "result":{"capabilities":{
            "foregroundBinding":true, "probeForeground":true, "tapPoint":true
        }}}),
        "probe_foreground" => json!({"ok":true, "result":{
            "foregroundBundle":"com.example.notes", "locked":false,
            "secureScreenDetected":false, "privacyCurtainActive":false
        }}),
        "observe" => observed(json!({
            "deviceId":DEVICE, "foregroundBundle":"com.example.notes", "locked":false,
            "secureScreenDetected":false, "privacyCurtainActive":false, "elements":[],
            "visibleWindows":[
                {"bundleId":"com.example.notes", "visible":true},
                {"bundleId":"com.apple.Passwords", "visible":true}
            ]
        })),
        _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
    });
    fake.adapter.guard_toggles().set_block_sensitive_apps(true);
    refused_with(
        &fake.press("volume_up").await,
        "sensitive_window_visible",
        "split screen",
    );
    assert_eq!(fake.count("observe"), 1);
    assert_eq!(fake.count("act"), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn cached_observation_without_atomic_sidecar_guard_does_not_bypass_live_surface_screening() {
    let reads = AtomicUsize::new(0);
    let fake = Fake::new(move |method, _| match method {
        "status" => json!({"ok":true, "result":{"capabilities":{
            "foregroundBinding":true, "dispatchSecurityGuard":true,
            "atomicSwipeSecureScreening":true, "atomicSurfaceLeakGuard":false, "probeForeground":true
        }}}),
        "observe" => {
            let mut detail = json!({
                "deviceId":DEVICE, "foregroundBundle":"com.example.notes", "locked":false,
                "secureScreenDetected":false, "privacyCurtainActive":false, "elements":[]
            });
            if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                observed(detail)
            } else {
                detail["surfaceAttested"] = json!(true);
                detail["secureOverlayDetected"] = json!(false);
                let mut reply = observed(detail);
                reply["result"]["snapshotId"] = json!("snap_attested");
                reply
            }
        }
        "probe_foreground" => json!({"ok":true, "result":{
            "foregroundBundle":"com.example.notes", "locked":false,
            "secureScreenDetected":false, "privacyCurtainActive":false,
            "surfaceAttested":true, "secureOverlayDetected":true
        }}),
        "act" => acted(),
        _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
    });
    let adapter = &fake.adapter;
    let target = CommandTarget::with_epoch("dev-1", 1);

    // 1. Unattested observe must NOT mark `surface_screened = true`.
    let obs1 = adapter.observe(target.clone()).await;
    assert_eq!(obs1.verdict, CommandVerdict::Confirmed);
    assert!(!adapter.last_surface_screened_for_test("dev-1"));

    // 2. Attested observe marks `surface_screened = true`.
    let obs2 = adapter.observe(target.clone()).await;
    assert_eq!(obs2.verdict, CommandVerdict::Confirmed);
    assert!(adapter.last_surface_screened_for_test("dev-1"));

    // Age past the 1.5s fresh unmutated window so live screening runs when atomicSurfaceLeakGuard is false.
    adapter.age_cached_observation_for_test("dev-1", std::time::Duration::from_secs(2));

    // 3. Even with a clean attested cache, once past the fresh window without `atomicSurfaceLeakGuard`,
    // the subsequent mutating action MUST NOT skip live screening; it probes live and catches the new overlay.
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
        fake.count("probe_foreground"),
        1,
        "cached observation without atomic sidecar screening must still run live surface screening"
    );
    assert_eq!(fake.count("act"), 0);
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

    for (label, extra) in cases {
        let mut detail = json!({
            "deviceId": DEVICE, "foregroundBundle": "com.example.notes", "locked": false,
            "secureScreenDetected": false, "privacyCurtainActive": false, "elements": []
        });
        detail
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let fake = Fake::new(move |method, _| match method {
            "status" => json!({"ok": true, "result": {"capabilities": {"foregroundBinding":true}}}),
            "observe" => observed(detail.clone()),
            "act" => acted(),
            _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
        });
        refused_with(
            &fake.press("volume_up").await,
            "surface_metadata_invalid",
            label,
        );
        assert_eq!(fake.count("act"), 0, "{label}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn aged_tap_rechecks_an_unattested_probe_unless_the_foreground_already_changed() {
    const APP: &str = "si.goat.goat2.native";
    for bundle in [Some(APP), None, Some("com.apple.mobilesafari")] {
        let changed = bundle.is_some_and(|id| id != APP);
        let fake = Fake::new(move |method, _| match method {
            "status" => {
                let mut reply = status(true);
                if !changed {
                    reply["result"]["capabilities"]["tapPoint"] = json!(true);
                }
                reply
            }
            "probe_foreground" => json!({"ok":true, "result":{
                "foregroundBundle":bundle, "locked":false, "secureScreenDetected":false,
                "privacyCurtainActive":false, "surfaceAttested":false
            }}),
            "observe" => observed(json!({
                "deviceId":DEVICE, "platform":"physical_ios", "foregroundBundle":APP,
                "locked":false, "secureScreenDetected":false, "privacyCurtainActive":false,
                "surfaceAttested":true,
                "elements":[{"refId":"@e1", "role":"button", "label":"Continue"}]
            })),
            "act" => acted(),
            _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
        });
        let target = CommandTarget::with_epoch(DEVICE, 1);
        let obs = fake.adapter.observe(target.clone()).await;
        assert_eq!(obs.verdict, CommandVerdict::Confirmed, "{obs:?}");
        fake.adapter
            .age_cached_observation_for_test(DEVICE, std::time::Duration::from_secs(2));
        let tap = fake
            .adapter
            .act(
                target,
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: Some(obs.snapshot_id.unwrap()),
                },
            )
            .await;
        assert_eq!(fake.count("probe_foreground"), 1, "{bundle:?}");
        let reads = fake
            .params("observe")
            .iter()
            .filter(|params| params["background"] == true)
            .count();
        if changed {
            refused_with(&tap, "foreground_changed", "changed app");
            assert_eq!(reads, 0);
            assert_eq!(fake.count("act"), 0);
        } else {
            assert_eq!(
                tap.verdict,
                CommandVerdict::Confirmed,
                "{bundle:?}: {tap:?}"
            );
            assert_eq!(tap.effect, ActionEffect::Done);
            assert_eq!(reads, 1);
            assert_eq!(fake.count("act"), 1);
        }
    }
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

    for (label, probe, expected_code) in cases {
        let fake = Fake::new(move |method, _| match method {
            "status" => status(true),
            "probe_foreground" => json!({"ok":true, "result":probe}),
            "observe" => observed(json!({
                "deviceId": DEVICE, "foregroundBundle": "si.goat.goat2.native",
                "locked":false, "secureScreenDetected":false, "privacyCurtainActive":false,
                "surfaceAttested":true, "elements":[]
            })),
            "act" => acted(),
            _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
        });
        fake.adapter.guard_toggles().set_block_sensitive_apps(true);
        refused_with(&fake.press("volume_up").await, expected_code, label);
        assert_eq!(fake.count("observe"), 0, "{label}");
        assert_eq!(fake.count("act"), 0, "{label}");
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
            2,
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
            1,
        ),
    ];

    for (label, probe, detail, expected_code, reads) in cases {
        let fake = Fake::new(move |method, _| match method {
            "status" => status(true),
            "probe_foreground" => json!({"ok":true, "result":probe}),
            "observe" => observed(detail.clone()),
            "act" => acted(),
            _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
        });
        refused_with(&fake.press("volume_up").await, expected_code, label);
        assert_eq!(fake.count("observe"), reads, "{label}");
        assert_eq!(fake.count("act"), 0, "{label}");
    }
}

/// A Home press may leave an app that cannot be read, unless a frame speaks against it. So the first
/// frame decides, and no second read can replace what it said.
#[cfg(unix)]
#[tokio::test]
async fn a_home_press_never_reads_past_an_unattested_frame() {
    let background = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(AtomicUsize::new(0));
    let (reads_ref, sent_ref) = (Arc::clone(&background), Arc::clone(&sent));
    let fake = Fake::new(move |method, _params| match method {
        "status" => json!({ "ok": true, "result": { "capabilities": {
            "foregroundBinding": true, "backgroundObserve": true
        } } }),
        "observe" if reads_ref.fetch_add(1, Ordering::SeqCst) == 0 => {
            crate::test_sidecar::observed(json!({
                "deviceId": "dev-1", "platform": "ios_simulator",
                "foregroundBundle": "si.goat.goat2.native", "locked": false,
                "secureScreenDetected": false, "privacyCurtainActive": false,
                "has_password_field": true, "surfaceAttested": false, "elements": []
            }))
        }
        "observe" => json!({ "ok": false, "error": { "code": "ax_timeout", "message": "slow" } }),
        "lock_state" => json!({ "ok": true, "result": { "lockState": "unlocked" } }),
        "act" => {
            sent_ref.fetch_add(1, Ordering::SeqCst);
            json!({ "ok": true, "result": {
                "verdict": "confirmed", "effect": "done", "snapshotId": null,
                "errorCode": null, "nothingSent": false, "detail": {}
            } })
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    });
    let adapter = &fake.adapter;
    let home = PhoneCommand::Button {
        button: "home".to_owned(),
    };
    let pressed = adapter
        .act(CommandTarget::with_epoch("dev-1", 1), home)
        .await;
    assert_eq!(pressed.verdict, CommandVerdict::Refused, "{pressed:?}");
    assert_eq!(background.load(Ordering::SeqCst), 1);
    assert_eq!(sent.load(Ordering::SeqCst), 0);
}

/// A page that keeps changing can leave one read unattested. A touch then reads once more, like
/// `observe()` does, and is sent only when that read is attested (#7028).
#[cfg(unix)]
#[tokio::test]
async fn a_touch_reads_once_more_after_one_unattested_frame() {
    let clear = json!({
        "deviceId": "dev-1", "platform": "ios_simulator",
        "foregroundBundle": "si.goat.goat2.native", "locked": false,
        "secureScreenDetected": false, "privacyCurtainActive": false,
        "hasPasswordField": false, "surfaceAttested": true,
        "elements": [
            { "refId": "@e1", "role": "search_field", "isSecure": false,
              "bounds": { "x": 16.0, "y": 530.0, "width": 370.0, "height": 40.0 } },
            { "refId": "@e2", "role": "keyboard_key", "isSecure": false,
              "bounds": { "x": 54.0, "y": 759.0, "width": 49.0, "height": 54.0 } }
        ],
        "keyboardSummary": { "visible": true, "omittedKeyCount": 31 }
    });
    let with = |changes: Value| {
        let mut detail = clear.clone();
        for (key, value) in changes.as_object().unwrap() {
            detail[key] = value.clone();
        }
        detail
    };
    // Recorded on an iOS 27.3 Simulator while an app was starting.
    let unattested = with(json!({
        "surfaceAttested": false, "truncated": true,
        "banners": ["ax_tree_truncated", "read_only"]
    }));
    // Recorded with sidecar v0.1.0-alpha.24: one text longer than 256 characters is on screen, and
    // that alone made it report the whole list as cut short.
    let long_text = with(json!({
        "truncated": true, "banners": ["ax_tree_truncated", "read_only"]
    }));
    let password = json!([{ "refId": "@e1", "role": "secure_text_field", "isSecure": true,
        "bounds": { "x": 100.0, "y": 380.0, "width": 200.0, "height": 100.0 } }]);
    // (case, first frame, every later frame, refusal, reads)
    let cases = [
        ("long text", long_text, clear.clone(), None, 1),
        ("one bad frame", unattested.clone(), clear.clone(), None, 2),
        (
            "still unattested",
            unattested.clone(),
            unattested.clone(),
            Some("surface_metadata_invalid"),
            2,
        ),
        (
            "password under the touch",
            unattested.clone(),
            with(json!({ "elements": password })),
            Some("policy_denied"),
            2,
        ),
        (
            "another app in front",
            unattested.clone(),
            with(json!({ "foregroundBundle": "com.example.mail" })),
            Some("foreground_changed"),
            2,
        ),
        (
            "password field",
            with(json!({ "surfaceAttested": false, "hasPasswordField": true })),
            clear.clone(),
            Some("surface_metadata_invalid"),
            1,
        ),
        (
            "malformed",
            with(json!({ "surfaceAttested": null })),
            clear.clone(),
            Some("surface_metadata_invalid"),
            1,
        ),
    ];
    for (case, first, later, refusal, reads) in cases {
        let background = Arc::new(AtomicUsize::new(0));
        let sent = Arc::new(AtomicUsize::new(0));
        let (reads_ref, sent_ref) = (Arc::clone(&background), Arc::clone(&sent));
        let clear = clear.clone();
        let fake = Fake::new(move |method, params| match method {
            "status" => json!({ "ok": true, "result": { "capabilities": {
                "foregroundBinding": true, "tapPoint": true, "backgroundObserve": true
            } } }),
            "observe" if params["background"] == json!(true) => {
                let detail = match reads_ref.fetch_add(1, Ordering::SeqCst) {
                    0 => first.clone(),
                    _ => later.clone(),
                };
                crate::test_sidecar::observed(detail)
            }
            "observe" => crate::test_sidecar::observed(clear.clone()),
            "act" | "tap_point" | "live_input" => {
                sent_ref.fetch_add(1, Ordering::SeqCst);
                json!({ "ok": true, "result": {
                    "verdict": "confirmed", "effect": "done", "snapshotId": null,
                    "errorCode": null, "nothingSent": false, "detail": {}
                } })
            }
            _ => {
                json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
            }
        });
        let adapter = &fake.adapter;
        let target = CommandTarget::with_epoch("dev-1", 1);
        let seen = adapter.observe(target.clone()).await;
        assert_eq!(seen.verdict, CommandVerdict::Confirmed, "{case}: {seen:?}");
        let tap = adapter
            .try_atomic_tap_point(target, 200.0, 430.0, None)
            .await
            .unwrap();
        assert_eq!(tap.error_code.as_deref(), refusal, "{case}: {tap:?}");
        assert_eq!(background.load(Ordering::SeqCst), reads, "{case}");
        assert_eq!(sent.load(Ordering::SeqCst) > 0, refusal.is_none(), "{case}");
        if refusal.is_none() {
            let flick = crate::SwipeRequest {
                start_x: 200.0,
                start_y: 440.0,
                end_x: 200.0,
                end_y: 340.0,
                duration_ms: 300,
                motion: crate::SwipeMotion::Flick,
                edge: crate::DigitizerEdge::None,
            };
            let target = CommandTarget::with_epoch("dev-1", 1);
            let swipe = adapter.swipe_with_options(target, flick).await;
            assert_eq!(
                swipe.verdict,
                CommandVerdict::Confirmed,
                "{case}: {swipe:?}"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn fresh_unmutated_observe_skips_redundant_pre_act_and_pre_observe_probes_then_reprobes_after_mutation()
 {
    let fake = Fake::new(|method, _| match method {
        "status" => json!({"ok":true, "result":{"capabilities":{
            "foregroundBinding":true, "probeForeground":true, "tapPoint":true
        }}}),
        "probe_foreground" => json!({"ok":true, "result":{
            "foregroundBundle":"si.goat.goat2.native", "locked":false,
            "secureScreenDetected":false, "privacyCurtainActive":false, "surfaceAttested":true
        }}),
        "observe" => observed(json!({
            "deviceId":"dev-ios-fast", "platform":"physical_ios", "foregroundBundle":"si.goat.goat2.native",
            "locked":false, "secureScreenDetected":false, "privacyCurtainActive":false, "surfaceAttested":true,
            "elements":[{"refId":"@e1", "role":"button", "label":"Continue", "isSecure":false}]
        })),
        "act" => acted(),
        _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
    });
    let adapter = &fake.adapter;
    let target = CommandTarget::with_epoch("dev-ios-fast", 1);

    // 1. Pre-observe context probe must NOT issue a separate probe_foreground UDS RPC for sidecars.
    assert!(
        adapter
            .probe_pre_capture_context("dev-ios-fast")
            .await
            .is_none()
    );
    assert_eq!(fake.count("probe_foreground"), 0);

    // 2. Confirmed attested observe followed immediately (< 1.5s) by tap takes the fast path:
    // 0 probe_foreground, 0 observe_background, and expectedForegroundBundle passed on act.
    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed, "{obs:?}");

    let tap1 = adapter
        .act(
            target.clone(),
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: obs.snapshot_id,
            },
        )
        .await;
    assert_eq!(tap1.verdict, CommandVerdict::Confirmed, "{tap1:?}");
    assert_eq!(fake.count("probe_foreground"), 0);
    assert!(
        fake.params("observe")
            .iter()
            .all(|p| p["background"] != true)
    );
    let acts = fake.params("act");
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["expectedForegroundBundle"], "si.goat.goat2.native");

    // 3. A second mutation without a fresh observe MUST run live foreground screening because
    // the cached observation is now mutated.
    let tap2 = adapter
        .act(
            target,
            PhoneCommand::Button {
                button: "volume_up".to_owned(),
            },
        )
        .await;
    assert_eq!(tap2.verdict, CommandVerdict::Confirmed, "{tap2:?}");
    assert_eq!(
        fake.count("probe_foreground"),
        1,
        "second mutation after prior mutation must run live screening"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn transient_ax_unknown_and_probe_timeout_fall_back_to_observe_background_fail_closed() {
    // 1. Slow (>3s) probe_foreground returning locked: null + curtainTrigger: "transient_ax_unknown"
    // with privacyCurtainActive: false falls back to observe_background with a reset timer and succeeds.
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_ref = Arc::clone(&probe_calls);
    let bg_observe_calls = Arc::new(AtomicUsize::new(0));
    let bg_obs_ref = Arc::clone(&bg_observe_calls);
    let act_calls = Arc::new(AtomicUsize::new(0));
    let act_ref = Arc::clone(&act_calls);

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("transient-ax-slow.sock");
    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let slow_server = tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        while let Ok((stream, _)) = listener.accept().await {
            let probe_ref = Arc::clone(&probe_ref);
            let bg_obs_ref = Arc::clone(&bg_obs_ref);
            let act_ref = Arc::clone(&act_ref);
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
                                    "probeForeground": true
                                }
                            }
                        }),
                        "probe_foreground" => {
                            probe_ref.fetch_add(1, Ordering::SeqCst);
                            // discipline-allow: test-fixed-sleep simulates >3s SLOW_FOREGROUND_READ probe_foreground stall to prove observe_background resets the slow-read timer
                            tokio::time::sleep(std::time::Duration::from_millis(3100)).await;
                            json!({
                                "ok": true,
                                "result": {
                                    "foregroundBundle": null,
                                    "locked": null,
                                    "secureScreenDetected": false,
                                    "privacyCurtainActive": false,
                                    "curtainTrigger": "transient_ax_unknown",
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
                                    "snapshotId": "snap_transient_ok",
                                    "errorCode": null,
                                    "nothingSent": false,
                                    "detail": {
                                        "deviceId": "dev-transient",
                                        "platform": "physical_ios",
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
                                    "detail": { "method": "phone.press" }
                                }
                            })
                        }
                        _ => {
                            json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
                        }
                    };
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert("id".to_owned(), id);
                    }
                    let mut out = serde_json::to_string(&resp).unwrap();
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                }
            });
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let receipt = adapter
        .act(
            CommandTarget::with_epoch("dev-transient", 1),
            PhoneCommand::Button {
                button: "volume_up".to_owned(),
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
    assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
    assert_eq!(bg_observe_calls.load(Ordering::SeqCst), 1);
    assert_eq!(act_calls.load(Ordering::SeqCst), 1);
    slow_server.abort();

    // 2. probe_foreground returning ax_timeout falls back to one bounded observe_background and succeeds.
    let recovered = Fake::new(|method, _| match method {
        "status" => status(true),
        "probe_foreground" => json!({
            "ok": false, "error": { "code": "ax_timeout", "message": "FrontMostApp(4) timed out" }
        }),
        "observe" => observed(json!({
            "deviceId": DEVICE, "foregroundBundle":"si.goat.goat2.native", "locked":false,
            "secureScreenDetected":false, "privacyCurtainActive":false, "surfaceAttested":true,
            "elements":[]
        })),
        "act" => acted(),
        _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
    });
    let receipt = recovered.press("volume_up").await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
    assert_eq!(
        recovered
            .params("observe")
            .iter()
            .filter(|params| params["background"] == true)
            .count(),
        1
    );
    assert_eq!(recovered.count("act"), 1);

    // 3. Fail-closed cases: locked: true, privacyCurtainActive: true, secureScreenDetected: true,
    // and double-timeout (both probe_foreground and observe_background time out -> app_unresponsive).
    for (label, probe_resp, obs_resp, expected_code, expect_bg) in [
        (
            "locked_true_blocks_transient_fallback",
            json!({
                "ok": true,
                "result": {
                    "foregroundBundle": null,
                    "locked": true,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    "curtainTrigger": "transient_ax_unknown",
                    "surfaceAttested": false
                }
            }),
            json!({ "ok": false, "error": { "code": "ax_timeout", "message": "unused" } }),
            "device_locked",
            0usize,
        ),
        (
            "curtain_true_blocks_transient_fallback",
            json!({
                "ok": true,
                "result": {
                    "foregroundBundle": null,
                    "locked": null,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": true,
                    "curtainTrigger": "transient_ax_unknown",
                    "surfaceAttested": false
                }
            }),
            json!({ "ok": false, "error": { "code": "ax_timeout", "message": "unused" } }),
            "privacy_curtain_active",
            0usize,
        ),
        (
            "double_timeout_returns_app_unresponsive",
            json!({
                "ok": false,
                "error": { "code": "ax_timeout", "message": "probe timed out" }
            }),
            json!({
                "ok": false,
                "error": { "code": "ax_timeout", "message": "observe_background timed out" }
            }),
            "app_unresponsive",
            1usize,
        ),
    ] {
        let fake = Fake::new(move |method, _| match method {
            "status" => status(true),
            "probe_foreground" => probe_resp.clone(),
            "observe" => obs_resp.clone(),
            "act" => acted(),
            _ => json!({"ok":false, "error":{"code":"method_not_found"}}),
        });
        refused_with(&fake.press("volume_up").await, expected_code, label);
        assert_eq!(fake.count("observe"), expect_bg, "{label}");
        assert_eq!(fake.count("act"), 0, "{label}");
    }
}
