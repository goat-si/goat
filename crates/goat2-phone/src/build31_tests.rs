//! Field reports from iOS Build 31: a healthy screen refused as `surface_metadata_invalid`, a tainted
//! session without a way out, and a Home press refused as `foreground_changed`.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use serde_json::{Value, json};

use crate::test_sidecar::{DEVICE, Fake, frame, observed, refused_with, status};
use crate::{
    ActionEffect, ClipboardAction, ClipboardCapabilityScope, CommandReceipt, CommandTarget,
    CommandVerdict, InputBudget, PhoneCommand, scope_input_budget,
};

const APP: &str = "com.example.notes";

fn unattested(extra: Value) -> Value {
    let mut detail = frame(extra);
    detail["surfaceAttested"] = json!(false);
    detail
}

/// What the iOS Simulator driver reports when it could not finish looking for a system dialog.
fn system_layer_unread() -> Value {
    unattested(json!({
        "truncated": true, "banners": ["ax_tree_truncated", "read_only"],
        "allBundles": [APP, "com.apple.springboard"]
    }))
}

/// Answers `observe` with these frames in turn, and with the last one from then on.
fn reading(frames: Vec<Value>, probe: Option<Value>) -> Fake {
    let next = AtomicUsize::new(0);
    Fake::new(move |method, _| match method {
        "observe" => {
            let at = next.fetch_add(1, Ordering::SeqCst).min(frames.len() - 1);
            observed(frames[at].clone())
        }
        "probe_foreground" => {
            json!({ "ok": true, "result": probe.clone().unwrap_or_else(|| frame(json!({}))) })
        }
        "clear_taint" => json!({ "ok": true, "result": true }),
        _ => status(probe.is_some()),
    })
}

fn cause(receipt: &CommandReceipt) -> &str {
    receipt.detail["surfaceCause"].as_str().unwrap_or("none")
}

#[tokio::test]
async fn a_warm_device_refreshes_the_app_in_front_and_reads_again() {
    let fake = reading(
        vec![frame(json!({})), system_layer_unread(), frame(json!({}))],
        Some(frame(json!({}))),
    );
    assert_eq!(fake.observe().await.verdict, CommandVerdict::Confirmed);
    let again = fake.observe().await;
    assert_eq!(again.verdict, CommandVerdict::Confirmed, "{again:?}");
    assert_eq!(
        (fake.count("observe"), fake.count("probe_foreground")),
        (3, 1)
    );
    assert_eq!(fake.count("act"), 0);
}

#[tokio::test]
async fn a_moving_simulator_window_needs_a_fresh_position_after_sheet_dismissal() {
    let window = |y| {
        frame(json!({
            "platform":"ios_simulator", "viewportWidth":1024,"viewportHeight":1366,
            "elements":[{"role":"button","bounds":{"x":130,"y":y,"width":250,"height":44}}]
        }))
    };
    let mut stale = window(1050);
    stale["surfaceGaps"] = json!(["window_position_unproven"]);
    let hidden = unattested(json!({
        "platform":"ios_simulator", "locked":false,"secureScreenDetected":true,
        "privacyCurtainActive":true, "hasPasswordField":false, "maskedRegions":[],
        "imageIncluded":false, "curtainTrigger":"secure_screen",
        "banners":["unidentified_pane_fail_closed","privacy_curtain_active","secure_screen_detected","wait_auth_recommended"],
        "curtainSignals":{"platform":{"unidentifiedRootRemaining":true}},
        "surfaceGaps":["window_position_unproven"]
    }));
    for interrupted in [stale, hidden.clone()] {
        let moved = reading(vec![window(922), interrupted, window(922)], None);
        moved.observe().await;
        let fresh = moved.observe().await;
        assert_eq!(fresh.verdict, CommandVerdict::Confirmed);
        assert_eq!(fresh.detail["elements"][0]["bounds"]["y"], 922);
        assert_eq!(moved.count("observe"), 3);
        assert_eq!(moved.count("act"), 0);
    }
    let stuck = reading(vec![window(922), hidden.clone()], None);
    stuck.observe().await;
    let refusal = stuck.observe().await;
    refused_with(&refusal, "surface_metadata_invalid", "unresolved origin");
    assert_eq!(refusal.detail["elements"], json!([]));
    assert_eq!(stuck.count("observe"), 3);
    assert!(!stuck.adapter.last_surface_screened_for_test(DEVICE));
    for (key, value) in [
        ("hasPasswordField", json!(true)),
        ("surfaceGaps", json!(["other_apps_unproven"])),
        ("locked", json!(true)),
        ("curtainTrigger", json!("secret_entry_hold")),
        ("banners", json!(["device_locked"])),
        ("foregroundBundle", json!("other.app")),
        ("securityMetadataUnavailable", json!(true)),
        ("control", json!({"paused": true})),
    ] {
        let mut hard = hidden.clone();
        hard[key] = value;
        let fake = reading(vec![window(922), hard, window(922)], None);
        fake.observe().await;
        let refused = fake.observe().await;
        assert_eq!(refused.verdict, CommandVerdict::Refused, "{key}");
        assert_eq!(fake.count("observe"), 2, "{key}");
    }
}

#[tokio::test]
async fn a_screen_that_stays_unattested_is_refused_with_its_cause() {
    let fake = reading(
        vec![frame(json!({})), system_layer_unread()],
        Some(frame(json!({}))),
    );
    fake.observe().await;
    let refused = fake.observe().await;
    refused_with(&refused, "surface_metadata_invalid", "never attested");
    assert_eq!(cause(&refused), "system_layer_unread");
    assert_eq!(refused.detail["elements"], json!([]));
    assert_eq!(refused.detail["privacyCurtainActive"], json!(true));
    assert!(fake.count("observe") <= 5, "{}", fake.count("observe"));
    assert_eq!(fake.count("probe_foreground"), 1);
}

#[tokio::test]
async fn a_finding_in_the_refresh_or_in_the_frame_stops_the_second_read() {
    for (name, probe) in [
        ("locked", json!({ "locked": true })),
        ("password", json!({ "hasPasswordField": true })),
        ("secure", json!({ "secureScreenDetected": true })),
        (
            "denied",
            json!({ "foregroundBundle": "com.1password.android" }),
        ),
        ("overlay", json!({ "secureOverlayDetected": true })),
    ] {
        let fake = reading(
            vec![frame(json!({})), system_layer_unread(), frame(json!({}))],
            Some(frame(probe)),
        );
        fake.observe().await;
        let receipt = fake.observe().await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{name}");
        assert_eq!(fake.count("observe"), 2, "{name}");
    }
    for (name, extra, expected) in [
        (
            "password",
            json!({ "hasPasswordField": true }),
            "security_finding_reported",
        ),
        (
            "curtain",
            json!({ "privacyCurtainActive": true }),
            "security_finding_reported",
        ),
        (
            "lock unknown",
            json!({ "locked": null }),
            "lock_state_unknown",
        ),
        (
            "keypad",
            json!({ "curtainSignals": { "customPinKeypad": true } }),
            "security_finding_reported",
        ),
    ] {
        let fake = reading(
            vec![frame(json!({})), unattested(extra), frame(json!({}))],
            Some(frame(json!({}))),
        );
        fake.observe().await;
        let receipt = fake.observe().await;
        refused_with(&receipt, "surface_metadata_invalid", name);
        assert_eq!(cause(&receipt), expected, "{name}");
        assert_eq!(fake.count("observe"), 2, "{name}");
    }
}

#[tokio::test]
async fn a_refusal_names_what_was_wrong_with_the_frame() {
    for (expected, extra) in [
        (
            "foreground_bundle_missing",
            json!({ "foregroundBundle": null }),
        ),
        (
            "surface_attestation_conflict",
            json!({ "surface_attested": true }),
        ),
        ("accessibility_tree_truncated", json!({ "truncated": true })),
        (
            "accessibility_tree_timeout",
            json!({ "privacyCurtainActive": true, "curtainTrigger": "ax_tree_timeout" }),
        ),
        ("attestation_missing", json!({"surfaceGaps":["unknown"]})),
        ("attestation_missing", json!({})),
    ] {
        let receipt = reading(vec![unattested(extra)], None).observe().await;
        refused_with(&receipt, "surface_metadata_invalid", expected);
        assert_eq!(cause(&receipt), expected);
    }
    for gap in [
        "window_position_unproven",
        "window_size_unknown",
        "other_apps_unproven",
    ] {
        let frame = unattested(json!({"surfaceGaps":[gap]}));
        let receipt = reading(vec![frame], None).observe().await;
        refused_with(&receipt, "surface_metadata_invalid", gap);
        assert_eq!(cause(&receipt), gap);
    }
    for field in ["windows", "surfaceGaps"] {
        let malformed = reading(vec![frame(json!({ (field): "bad" }))], None);
        let receipt = malformed.observe().await;
        assert_eq!(cause(&receipt), "surface_field_malformed");
        assert_eq!(receipt.detail["surfaceField"], field);
    }

    let moved = reading(
        vec![frame(json!({})), unattested(json!({}))],
        Some(frame(json!({ "foregroundBundle": "com.example.mail" }))),
    );
    moved.observe().await;
    assert_eq!(cause(&moved.observe().await), "foreground_bundle_mismatch");
}

#[tokio::test]
async fn a_cell_that_is_nearly_over_gets_its_answer_without_a_second_read() {
    let fake = reading(vec![system_layer_unread(), frame(json!({}))], None);
    let budget = InputBudget {
        deadline: tokio::time::Instant::now() + Duration::from_secs(1),
        min_remaining: Duration::ZERO,
    };
    let receipt = scope_input_budget(budget, fake.observe()).await;
    refused_with(&receipt, "surface_metadata_invalid", "no time");
    assert_eq!(cause(&receipt), "system_layer_unread");
    assert_eq!(fake.count("observe"), 1);
}

/// Something covered the app right after the clipboard was read. A clear frame that follows does not
/// undo that, so the text stays with the host.
#[tokio::test]
async fn clipboard_text_is_withheld_after_one_unattested_frame() {
    let reads = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&reads);
    let fake = Fake::new(move |method, _| match method {
        "observe" => {
            let covered = seen.fetch_add(1, Ordering::SeqCst) == 1;
            observed(frame(
                json!({ "surfaceAttested": !covered, "hasPasswordField": false }),
            ))
        }
        "act" => json!({ "ok": true, "result": {
            "verdict": "confirmed", "effect": "done", "snapshotId": null, "errorCode": null,
            "nothingSent": false, "detail": { "text": "copied words" }
        } }),
        _ => status(false),
    });
    fake.adapter
        .set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    let receipt = fake
        .adapter
        .act(
            CommandTarget::with_epoch(DEVICE, 1),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: Some(ClipboardCapabilityScope::ReadWrite),
            },
        )
        .await;
    assert_eq!(fake.count("act"), 1, "{receipt:?}");
    refused_with(&receipt, "surface_metadata_invalid", "covered");
    assert!(!format!("{receipt:?}").contains("copied words"));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_tainted_session_recovers_through_the_next_accepted_observation() {
    let acts = AtomicUsize::new(0);
    let reads = AtomicUsize::new(0);
    let fake = Fake::new(move |method, _| match method {
        "observe" => {
            let at = reads.fetch_add(1, Ordering::SeqCst);
            let mut reply = observed(if at == 1 {
                system_layer_unread()
            } else {
                frame(json!({}))
            });
            reply["result"]["snapshotId"] = json!(format!("snap_{at}"));
            reply
        }
        "act" if acts.fetch_add(1, Ordering::SeqCst) == 0 => {
            json!({ "ok": false, "error": { "code": "driver_error", "message": "lost" } })
        }
        "act" | "release_hid" => json!({ "ok": true, "result": {
            "verdict": "confirmed", "effect": "done", "snapshotId": null, "errorCode": null,
            "nothingSent": false, "detail": {}
        } }),
        "probe_foreground" => json!({ "ok": true, "result": frame(json!({})) }),
        "clear_taint" => json!({ "ok": true, "result": true }),
        _ => status(true),
    });
    fake.observe().await;
    assert_eq!(fake.press("volume_up").await.effect, ActionEffect::Unknown);
    refused_with(&fake.press("volume_up").await, "tainted_session", "tainted");

    let target = CommandTarget::with_epoch(DEVICE, 1);
    let released = fake.adapter.act(target, PhoneCommand::ReleaseHid).await;
    assert_ne!(released.error_code.as_deref(), Some("tainted_session"));
    refused_with(
        &fake.press("volume_up").await,
        "tainted_session",
        "released",
    );

    let seen = fake.observe().await;
    assert_eq!(seen.verdict, CommandVerdict::Confirmed, "{seen:?}");
    let snapshot = seen.snapshot_id.expect("snapshot");
    fake.adapter.clear_taint(DEVICE, &snapshot).await.unwrap();
    let pressed = fake.press("volume_up").await;
    assert_eq!(pressed.verdict, CommandVerdict::Confirmed, "{pressed:?}");
}

/// A driver that sends a press only when the caller names the app in front. The app changes to the
/// next one in `later` after the first observation, and a `restless` one after every other read too.
fn moving(later: &[&str], restless: bool, as_error: Option<Option<bool>>) -> Fake {
    let apps: Vec<String> = later.iter().map(|app| (*app).to_owned()).collect();
    let state = Mutex::new((APP.to_owned(), apps.into_iter()));
    Fake::new(move |method, params| {
        let mut state = state.lock().unwrap();
        let app = state.0.clone();
        match method {
            "observe" => {
                if (app == APP || restless)
                    && let Some(next) = state.1.next()
                {
                    state.0 = next;
                }
                observed(frame(json!({ "foregroundBundle": app })))
            }
            "probe_foreground" => {
                if restless && let Some(next) = state.1.next() {
                    state.0 = next;
                }
                json!({ "ok": true, "result": frame(json!({ "foregroundBundle": app })) })
            }
            "act" if params["expectedForegroundBundle"] == json!(app) => {
                json!({ "ok": true, "result": {
                    "verdict": "confirmed", "effect": "done", "snapshotId": null,
                    "errorCode": null, "nothingSent": false, "detail": {}
                } })
            }
            "act" => match as_error {
                None => json!({ "ok": true, "result": {
                        "verdict": "refused", "effect": "not_sent", "snapshotId": null,
                        "errorCode": "foreground_changed", "nothingSent": true, "detail": {}
                    } }),
                Some(dispatched) => {
                    let mut error = json!({ "code": "foreground_changed", "message": "moved" });
                    if let Some(sent) = dispatched {
                        error["dispatched"] = json!(sent);
                    }
                    json!({ "ok": false, "error": error })
                }
            },
            _ => status(true),
        }
    })
}

#[tokio::test]
async fn home_leaves_the_app_that_came_to_the_front() {
    for as_error in [None, Some(Some(false))] {
        for in_batch in [false, true] {
            let fake = moving(&["com.example.mail"], false, as_error);
            fake.observe().await;
            let target = CommandTarget::with_epoch(DEVICE, 1);
            let button = "home".to_owned();
            let press = PhoneCommand::Button { button };
            let pressed = if in_batch {
                fake.adapter.act_batch_step(target, press).await
            } else {
                fake.adapter.act(target, press).await
            };
            let name = format!("error={as_error:?} batch={in_batch}: {pressed:?}");
            assert_eq!(pressed.verdict, CommandVerdict::Confirmed, "{name}");
            let bound = fake.params("act").pop().unwrap();
            assert_eq!(
                bound["expectedForegroundBundle"], "com.example.mail",
                "{name}"
            );
        }
    }
}

#[tokio::test]
async fn home_gives_up_after_one_more_try_and_other_buttons_never_retry() {
    let restless = moving(
        &["com.example.a", "com.example.b", "com.example.c"],
        true,
        None,
    );
    restless.observe().await;
    refused_with(
        &restless.press("home").await,
        "foreground_changed",
        "restless",
    );
    assert_eq!(restless.count("act"), 2);

    let volume = moving(&["com.example.mail"], false, None);
    volume.observe().await;
    refused_with(
        &volume.press("volume_up").await,
        "foreground_changed",
        "volume",
    );
    assert_eq!(volume.count("act"), 1);

    // Without `dispatched: false` the press may have landed.
    let unclear = moving(&["com.example.mail"], false, Some(None));
    unclear.observe().await;
    assert_eq!(unclear.press("home").await.effect, ActionEffect::Unknown);
    assert_eq!(unclear.count("act"), 1);
}

#[tokio::test]
async fn home_never_leaves_a_denied_app_that_came_to_the_front() {
    let fake = moving(&["com.1password.android"], false, None);
    fake.observe().await;
    let pressed = fake.press("home").await;
    assert_eq!(pressed.verdict, CommandVerdict::Refused, "{pressed:?}");
    assert_ne!(pressed.error_code.as_deref(), Some("foreground_changed"));
    assert_eq!(fake.count("act"), 1);
}

async fn wait_stable(fake: &Fake, stable_ms: u64, timeout_ms: u64) -> CommandReceipt {
    let wait = PhoneCommand::WaitStable {
        stable_ms,
        timeout_ms,
        ignore: Default::default(),
    };
    fake.adapter.act(CommandTarget::new(DEVICE), wait).await
}

fn page() -> Value {
    frame(json!({ "elements": [{
        "refId": "@e1", "role": "static_text", "label": "Hello", "isSecure": false,
        "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 }
    }] }))
}

/// A wait takes the next frame itself, so a dialog that flashed between two equal screens restarts it.
#[tokio::test]
async fn a_wait_sees_the_unattested_frame_and_names_its_cause_at_the_end() {
    let flashed = reading(vec![page(), system_layer_unread(), page()], None);
    let settled = wait_stable(&flashed, 60, 5_000).await;
    assert_eq!(settled.verdict, CommandVerdict::Confirmed, "{settled:?}");
    assert!(
        flashed.count("observe") >= 4,
        "{}",
        flashed.count("observe")
    );

    let stuck = reading(vec![page(), system_layer_unread()], None);
    let refused = wait_stable(&stuck, 60, 400).await;
    refused_with(&refused, "surface_metadata_invalid", "stuck");
    assert_eq!(cause(&refused), "system_layer_unread");

    let password = reading(vec![unattested(json!({ "hasPasswordField": true }))], None);
    refused_with(
        &wait_stable(&password, 60, 5_000).await,
        "surface_metadata_invalid",
        "password",
    );
    assert_eq!(password.count("observe"), 1);
}
