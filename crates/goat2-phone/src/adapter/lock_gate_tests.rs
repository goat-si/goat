//! The lock gate over a scripted sidecar: a display that shows no interactive screen counts as locked
//! whatever the accessibility snapshot says, and a lock known only from an earlier read has to be
//! confirmed as gone by the driver.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::CachedLock;
use crate::protocol::{
    ClipboardAction, ClipboardCapabilityScope, SecretAccessScope, SecretAliasMeta, SecretHandle,
    SecretProvider, SecretValue, SnapshotId,
};
use crate::test_sidecar::{DEVICE, Fake, frame, observed, refused_with, status};
use crate::{
    ActionEffect, BatchActionRequest, CommandReceipt, CommandTarget, CommandVerdict,
    Goat2PhoneAdapter, LiveInputEvent, PhoneCommand, PhoneError,
};

/// Every display state in which nobody can use what the accessibility tree still lists.
const NOT_INTERACTIVE: [&str; 3] = ["InactiveOn", "ActiveDimmed", "Off"];

fn target() -> CommandTarget {
    CommandTarget::with_epoch(DEVICE, 1)
}

fn done() -> Value {
    json!({ "ok": true, "result": {
        "verdict": "confirmed", "effect": "done", "snapshotId": null,
        "errorCode": null, "nothingSent": false, "detail": {}
    } })
}

fn method_not_found() -> Value {
    json!({ "ok": false, "error": { "code": "method_not_found", "message": "no" } })
}

fn all_guards() -> Value {
    json!({ "ok": true, "result": { "capabilities": {
        "foregroundBinding": true, "probeForeground": true, "dispatchSecurityGuard": true,
        "atomicSurfaceLeakGuard": true, "atomicSwipeSecureScreening": true
    } } })
}

/// A phone whose live reads carry `extra`, and that would accept any input.
fn showing(extra: Value, probe: bool) -> Fake {
    let fake = Fake::new(move |method, _| match method {
        "status" => status(probe),
        "observe" => observed(frame(extra.clone())),
        "probe_foreground" => json!({ "ok": true, "result": frame(extra.clone()) }),
        "resolve_url_handler" => {
            json!({ "ok": true, "result": { "handlerBundleId": "com.example.browser" } })
        }
        "lock_state" => json!({ "ok": true, "result": { "lockState": "unlocked" } }),
        "live_input" => json!({ "ok": true, "result": { "effect": "done" } }),
        _ => done(),
    });
    fake.adapter
        .set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    fake
}

fn sent(fake: &Fake) -> usize {
    [
        "act",
        "batch",
        "live_input",
        "tap_point",
        "prepare_fill_secret",
    ]
    .iter()
    .map(|method| fake.count(method))
    .sum()
}

fn mutations() -> Vec<(&'static str, PhoneCommand)> {
    vec![
        (
            "key",
            PhoneCommand::PressKey {
                key: "enter".to_owned(),
            },
        ),
        (
            "home",
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        ),
        (
            "swipe",
            PhoneCommand::Swipe {
                start_x: 1,
                start_y: 1,
                end_x: 9,
                end_y: 9,
                duration_ms: 100,
                motion: Default::default(),
                edge: Default::default(),
            },
        ),
        (
            "url",
            PhoneCommand::OpenUrl {
                url: "https://example.com/".to_owned(),
                target_bundle_id: None,
            },
        ),
        (
            "clipboard read",
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: None,
            },
        ),
        (
            "clipboard write",
            PhoneCommand::Clipboard {
                action: ClipboardAction::Write,
                text: Some("hi".to_owned()),
                scope: None,
            },
        ),
    ]
}

/// Input that needs elements or more than one touch, with the snapshot it aims at.
fn touches() -> Vec<(&'static str, PhoneCommand)> {
    let snapshot_id = || SnapshotId::new("snap_1").ok();
    let options = json!({ "text": "Pay" });
    vec![
        (
            "tap",
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: snapshot_id(),
            },
        ),
        (
            "fill",
            serde_json::from_value(json!({
                "type": "fill", "refId": "@e1", "snapshotId": "snap_1", "text": "hi"
            }))
            .unwrap(),
        ),
        (
            "pinch",
            PhoneCommand::Pinch {
                center_x: 5.0,
                center_y: 5.0,
                scale: 2.0,
                span_pt: None,
                duration_ms: 100,
            },
        ),
        (
            "rotate",
            PhoneCommand::Rotate {
                center_x: 5.0,
                center_y: 5.0,
                angle_radians: 1.0,
                radius_pt: None,
                duration_ms: 100,
            },
        ),
        (
            "scroll",
            PhoneCommand::ScrollUntilVisible {
                options: serde_json::from_value(options).unwrap(),
            },
        ),
    ]
}

#[tokio::test]
async fn a_display_without_an_interactive_screen_overrides_an_unlocked_snapshot() {
    for state in NOT_INTERACTIVE {
        for probe in [true, false] {
            for (name, command) in mutations().into_iter().chain(touches()) {
                let fake = showing(json!({ "displayState": state }), probe);
                let receipt = fake.adapter.act(target(), command).await;
                let name = format!("{name} {state} probe={probe}");
                refused_with(&receipt, "device_locked", &name);
                assert!(receipt.nothing_sent, "{name}");
                assert_eq!(sent(&fake), 0, "{name}");
            }
            let fake = showing(json!({ "displayState": state }), probe);
            let steps = vec![PhoneCommand::PressKey {
                key: "enter".to_owned(),
            }];
            let batch = fake
                .adapter
                .act_batch(target(), BatchActionRequest::new(steps))
                .await;
            refused_with(&batch.receipts[0], "device_locked", "batch");
            let text = LiveInputEvent::Text {
                text: "hi".to_owned(),
            };
            let live = fake.adapter.send_live_input(DEVICE, 1, text).await;
            assert!(
                matches!(&live, Err(PhoneError::PolicyDenied { code, .. }) if code == "device_locked"),
                "{state} probe={probe}: {live:?}"
            );
            assert_eq!(sent(&fake), 0, "{state} probe={probe}");
        }
    }
}

#[tokio::test]
async fn every_spelling_of_the_display_state_is_read_and_a_strange_one_counts_as_locked() {
    for extra in [
        json!({ "display_state": "inactive_on" }),
        json!({ "backlightState": "ActiveDimmed" }),
        json!({ "backlight_state": "OFF" }),
        json!({ "lockStateSignals": { "backlightState": "InactiveOn" } }),
        json!({ "lock_state_signals": { "display_state": "off" } }),
        // One layer still says the screen is on.
        json!({ "displayState": "ActiveOn", "lockStateSignals": { "displayState": "Off" } }),
        json!({ "displayState": "SomethingNew" }),
        json!({ "displayState": 3 }),
        // Nothing else in the frame may hide it.
        json!({ "displayState": "Off", "surfaceAttested": false }),
        json!({ "displayState": "Off", "windows": "bad" }),
    ] {
        let fake = showing(extra.clone(), true);
        let receipt = fake.press("volume_up").await;
        refused_with(&receipt, "device_locked", &extra.to_string());
        refused_with(&fake.observe().await, "device_locked", &extra.to_string());
        assert_eq!(sent(&fake), 0, "{extra}");
    }
}

/// A passcode that is only configured, and a display that is on or unknown, lock nothing.
#[tokio::test]
async fn an_unlocked_phone_with_a_passcode_stays_usable() {
    for extra in [
        json!({ "displayState": "ActiveOn" }),
        json!({ "displayState": null }),
        json!({ "displayState": "unknown" }),
        json!({ "displayState": "" }),
        json!({ "passcodeConfigured": true, "displayState": "ActiveOn" }),
        json!({ "lockStateSignals": { "isPasscodeRequired": true, "backlightState": "ActiveOn" } }),
    ] {
        for probe in [true, false] {
            let fake = showing(extra.clone(), probe);
            let receipt = fake.press("volume_up").await;
            assert_eq!(
                receipt.verdict,
                CommandVerdict::Confirmed,
                "{extra}: {receipt:?}"
            );
            assert_eq!(fake.count("lock_state"), 0, "{extra}");
        }
    }
}

/// The ways a driver can say that the phone went dark or locked.
fn dark_answers() -> Vec<(&'static str, Value)> {
    let refused = |code: &str| {
        json!({ "ok": true, "result": {
            "verdict": "refused", "effect": "not_sent", "snapshotId": null,
            "errorCode": code, "nothingSent": true, "detail": {}
        } })
    };
    let error = |code: &str| json!({ "ok": false, "error": { "code": code, "message": "no" } });
    vec![
        (
            "dark frame",
            observed(frame(json!({ "displayState": "InactiveOn" }))),
        ),
        ("refusal", refused("device_locked")),
        (
            "refusal, unknown lock",
            refused("device_lock_state_unknown"),
        ),
        ("error", error("device_locked")),
        ("error, unknown lock", error("device_lock_state_unknown")),
    ]
}

/// A phone that was observed clean, and whose later observations answer `later`.
async fn clean_then(caps: fn() -> Value, later: Value) -> Fake {
    let changed = Arc::new(AtomicBool::new(false));
    let is_changed = Arc::clone(&changed);
    let fake = Fake::new(move |method, params| match method {
        "status" => caps(),
        "observe" if params["background"] != json!(true) && is_changed.load(Ordering::SeqCst) => {
            later.clone()
        }
        "observe" => observed(frame(json!({}))),
        "probe_foreground" => json!({ "ok": true, "result": frame(json!({})) }),
        "lock_state" => method_not_found(),
        _ => done(),
    });
    assert_eq!(fake.observe().await.verdict, CommandVerdict::Confirmed);
    changed.store(true, Ordering::SeqCst);
    fake
}

/// A driver with every guard of its own lets the host skip the live read. An observation refused
/// for the lock must not leave the older, unlocked one in charge, however the driver says it.
#[tokio::test]
async fn a_dark_observation_ends_the_unlocked_one_before_it() {
    for (name, answer) in dark_answers() {
        for (caps_name, caps) in [
            ("all guards", all_guards as fn() -> Value),
            ("binding only", || status(true)),
        ] {
            let name = format!("{name}, {caps_name}");
            let fake = clean_then(caps, answer.clone()).await;
            assert_eq!(
                fake.observe().await.verdict,
                CommandVerdict::Refused,
                "{name}"
            );
            refused_with(&fake.press("volume_up").await, "device_locked", &name);
            assert_eq!(sent(&fake), 0, "{name}");
        }
    }
}

/// Input that the driver itself refused for the lock is evidence as well.
#[tokio::test]
async fn an_input_refused_for_the_lock_is_remembered() {
    let locked = json!({ "ok": true, "result": {
        "verdict": "refused", "effect": "not_sent", "snapshotId": null,
        "errorCode": "device_locked", "nothingSent": true, "detail": {}
    } });
    let fake = Fake::new(move |method, _| match method {
        "status" => all_guards(),
        "observe" => observed(frame(json!({}))),
        "probe_foreground" => json!({ "ok": true, "result": frame(json!({})) }),
        "lock_state" => method_not_found(),
        _ => locked.clone(),
    });
    fake.observe().await;
    refused_with(&fake.press("volume_up").await, "device_locked", "first");
    assert_eq!(fake.count("act"), 1);
    refused_with(&fake.press("volume_up").await, "device_locked", "second");
    assert_eq!(fake.count("act"), 1);
}

/// A secret approved for one app never goes to another one, also when a read meanwhile made the host
/// know that other app.
#[tokio::test]
async fn a_secret_is_not_typed_into_another_app_after_the_approval() {
    let switched = Arc::new(AtomicBool::new(false));
    let is_switched = Arc::clone(&switched);
    let fake = Fake::new(move |method, _| match method {
        "status" => status(false),
        "observe" if is_switched.load(Ordering::SeqCst) => {
            observed(frame(json!({ "foregroundBundle": "com.example.other" })))
        }
        "observe" => observed(frame(json!({}))),
        "prepare_fill_secret" => json!({ "ok": true, "result": {
            "prepared": true, "prepareToken": "tok", "expiresAtMs": 9_999_999_999_u64,
            "observedSnapshotId": "snap_1", "controlEpoch": 1
        } }),
        _ => done(),
    });
    fake.observe().await;
    let provider = Arc::new(SlowApproval::default());
    let fill = PhoneCommand::FillSecret {
        handle: SecretHandle::new("secret-ref:0123456789abcdef0123456789abcdef").unwrap(),
        mode: Default::default(),
        snapshot_id: None,
        ref_id: Some("@e1".to_owned()),
    };
    let filled = fake
        .adapter
        .act_with_secret_provider(target(), fill, provider.clone());
    let approval = async {
        provider.asked.notified().await;
        switched.store(true, Ordering::SeqCst);
        fake.observe().await;
        // discipline-allow: test-fixed-sleep the wait itself is tested, nothing is awaited
        tokio::time::sleep(std::time::Duration::from_millis(1_600)).await;
        provider.approved.notify_one();
    };
    let (receipt, ()) = tokio::join!(filled, approval);
    refused_with(&receipt, "foreground_changed", "other app");
    assert_eq!(fake.count("commit_fill_secret"), 0);
}

/// Some answers carry the lock as the reason inside `policy_denied`, and the secret fill's first
/// phase answers with an error.
#[tokio::test]
async fn a_lock_named_inside_another_refusal_is_remembered() {
    let denied = json!({
        "verdict": "refused", "effect": "not_sent", "snapshotId": null,
        "errorCode": "policy_denied", "nothingSent": true, "detail": { "code": "device_locked" }
    });
    let fake = || {
        let denied = denied.clone();
        Fake::new(move |method, _| match method {
            "status" => all_guards(),
            "observe" => observed(frame(json!({}))),
            "probe_foreground" => json!({ "ok": true, "result": frame(json!({})) }),
            "lock_state" => method_not_found(),
            "batch" => json!({ "ok": true, "result": {
                "completedSteps": 0, "totalSteps": 1, "halted": true,
                "finalVerdict": "refused", "receipts": [denied.clone()]
            } }),
            "prepare_fill_secret" => {
                json!({ "ok": false, "error": { "code": "device_locked", "message": "no" } })
            }
            "act" => json!({ "ok": true, "result": denied.clone() }),
            _ => done(),
        })
    };

    // What a clipboard write answers is scrubbed, but not before the lock was read from it.
    let written = fake();
    written
        .adapter
        .set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    let write = PhoneCommand::Clipboard {
        action: ClipboardAction::Write,
        text: Some("hi".to_owned()),
        scope: None,
    };
    written.observe().await;
    written.adapter.act(target(), write).await;
    assert_eq!(written.count("act"), 1);
    refused_with(
        &written.press("volume_up").await,
        "device_locked",
        "clipboard",
    );
    assert_eq!(written.count("act"), 1);

    let batched = fake();
    batched.observe().await;
    let steps = vec![PhoneCommand::PressKey {
        key: "enter".to_owned(),
    }];
    let request = BatchActionRequest::new(steps);
    batched.adapter.act_batch(target(), request).await;
    assert_eq!(batched.count("batch"), 1);
    refused_with(&batched.press("volume_up").await, "device_locked", "batch");
    assert_eq!(batched.count("act"), 0);

    let filled = fake();
    filled.observe().await;
    let fill = PhoneCommand::FillSecret {
        handle: SecretHandle::new("secret-ref:0123456789abcdef0123456789abcdef").unwrap(),
        mode: Default::default(),
        snapshot_id: None,
        ref_id: Some("@e1".to_owned()),
    };
    let provider = Arc::new(SlowApproval::default());
    let receipt = filled
        .adapter
        .act_with_secret_provider(target(), fill, provider)
        .await;
    refused_with(&receipt, "device_locked", "prepare");
    refused_with(
        &filled.press("volume_up").await,
        "device_locked",
        "after prepare",
    );
    assert_eq!(filled.count("act"), 0);
}

/// A frame that cannot tell whether the phone is locked says nothing against the lock before it.
#[tokio::test]
async fn an_unknown_lock_state_does_not_end_a_remembered_lock() {
    let reads = AtomicUsize::new(0);
    let fake = Fake::new(move |method, _| match method {
        "status" => status(true),
        "observe" if reads.fetch_add(1, Ordering::SeqCst) == 0 => {
            observed(frame(json!({ "locked": true })))
        }
        "observe" => observed(frame(json!({ "locked": null }))),
        "probe_foreground" => json!({ "ok": true, "result": frame(json!({ "locked": null })) }),
        "lock_state" => method_not_found(),
        _ => done(),
    });
    fake.observe().await;
    fake.observe().await;
    refused_with(&fake.press("volume_up").await, "device_locked", "unknown");
    assert_eq!(fake.count("lock_state"), 1);
    assert_eq!(sent(&fake), 0);
}

/// The app that asked for the purchase stays the foreground app, so its older, clean observation
/// must not vouch for the screen any more once the sheet was seen.
#[tokio::test]
async fn a_sheet_seen_once_ends_the_clean_observation_before_it() {
    let sheet = || frame(json!({ "allBundles": ["com.apple.ios.StoreKitUIService"] }));
    for caps in [
        all_guards as fn() -> Value,
        || status(true),
        || status(false),
    ] {
        let open = Arc::new(AtomicBool::new(false));
        let is_open = Arc::clone(&open);
        let fake = Fake::new(move |method, _| {
            let screen = if is_open.load(Ordering::SeqCst) {
                sheet()
            } else {
                frame(json!({}))
            };
            match method {
                "status" => caps(),
                "observe" => observed(screen),
                "probe_foreground" => json!({ "ok": true, "result": screen }),
                _ => done(),
            }
        });
        fake.observe().await;
        open.store(true, Ordering::SeqCst);
        refused_with(&fake.observe().await, "hard_denied_app", "observe");
        refused_with(&fake.press("volume_up").await, "hard_denied_app", "press");
        assert_eq!(sent(&fake), 0);
    }
}

/// The same when the sheet is first seen by the check of `openUrl` or of the clipboard.
#[tokio::test]
async fn a_sheet_seen_by_another_input_ends_the_clean_observation_too() {
    for (name, command) in mutations() {
        if !(name.contains("url") || name.contains("clipboard")) {
            continue;
        }
        // Only that check sees the sheet, so the press has to look for itself.
        let looks = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&looks);
        let sheet = || frame(json!({ "allBundles": ["com.apple.ios.StoreKitUIService"] }));
        let fake = Fake::new(move |method, _| match method {
            "status" => all_guards(),
            "observe" if count.fetch_add(1, Ordering::SeqCst) == 0 => observed(frame(json!({}))),
            "observe" => observed(sheet()),
            "probe_foreground" => json!({ "ok": true, "result": sheet() }),
            "resolve_url_handler" => {
                json!({ "ok": true, "result": { "handlerBundleId": "com.example.browser" } })
            }
            _ => done(),
        });
        fake.adapter
            .set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
        fake.observe().await;
        refused_with(
            &fake.adapter.act(target(), command).await,
            "hard_denied_app",
            name,
        );
        refused_with(&fake.press("volume_up").await, "hard_denied_app", name);
        assert_eq!(sent(&fake), 0, "{name}");
    }
}

/// Resolves only when the test says so, as a person who has to approve it would.
#[derive(Debug, Default)]
struct SlowApproval {
    asked: tokio::sync::Notify,
    approved: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl SecretProvider for SlowApproval {
    fn provider_id(&self) -> &'static str {
        "slow"
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        Ok(Vec::new())
    }

    async fn resolve(
        &self,
        _handle: &SecretHandle,
        _scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        self.asked.notify_one();
        self.approved.notified().await;
        Ok(SecretValue::new("hunter2".to_owned()))
    }
}

/// The phone can lock itself while a person decides about a secret.
#[tokio::test]
async fn a_secret_is_not_typed_into_a_phone_that_went_dark_during_the_approval() {
    // Either another read sees it meanwhile, or the host looks again after a long wait.
    for (probe, seen_meanwhile) in [(true, false), (false, false), (false, true)] {
        for goes_dark in [true, false] {
            let dark = Arc::new(AtomicBool::new(false));
            let is_dark = Arc::clone(&dark);
            let fake = Fake::new(move |method, _| {
                let screen = if is_dark.load(Ordering::SeqCst) {
                    frame(json!({ "displayState": "ActiveDimmed" }))
                } else {
                    frame(json!({}))
                };
                match method {
                    "status" => status(probe),
                    "observe" => observed(screen),
                    "probe_foreground" => json!({ "ok": true, "result": screen }),
                    "prepare_fill_secret" => json!({ "ok": true, "result": {
                        "prepared": true, "prepareToken": "tok", "expiresAtMs": 9_999_999_999_u64,
                        "observedSnapshotId": "snap_1", "controlEpoch": 1
                    } }),
                    _ => done(),
                }
            });
            fake.observe().await;
            let provider = Arc::new(SlowApproval::default());
            let fill = PhoneCommand::FillSecret {
                handle: SecretHandle::new("secret-ref:0123456789abcdef0123456789abcdef").unwrap(),
                mode: Default::default(),
                snapshot_id: None,
                ref_id: Some("@e1".to_owned()),
            };
            let filled = fake
                .adapter
                .act_with_secret_provider(target(), fill, provider.clone());
            let approval = async {
                provider.asked.notified().await;
                dark.store(goes_dark, Ordering::SeqCst);
                if seen_meanwhile {
                    fake.observe().await;
                } else {
                    // Long enough that the check before the question is old.
                    // discipline-allow: test-fixed-sleep the wait itself is tested, nothing is awaited
                    tokio::time::sleep(std::time::Duration::from_millis(1_600)).await;
                }
                provider.approved.notify_one();
            };
            let (receipt, ()) = tokio::join!(filled, approval);
            let name = format!("probe={probe} seen={seen_meanwhile} dark={goes_dark}");
            if goes_dark {
                refused_with(&receipt, "device_locked", &name);
                assert_eq!(fake.count("commit_fill_secret"), 0, "{name}");
                assert_eq!(
                    fake.adapter.is_tainted(DEVICE).await.ok(),
                    Some(false),
                    "{name}"
                );
            } else {
                assert_eq!(
                    receipt.verdict,
                    CommandVerdict::Confirmed,
                    "{name}: {receipt:?}"
                );
            }
        }
    }
}

/// Observes a locked phone, then sends one input while live reads look unlocked and `lock_state`
/// answers `answer`.
async fn after_a_cached_lock(
    caps: fn() -> Value,
    answer: Value,
    command: PhoneCommand,
) -> (Fake, CommandReceipt) {
    let locked = Arc::new(AtomicBool::new(true));
    let is_locked = Arc::clone(&locked);
    let fake = Fake::new(move |method, _| match method {
        "status" => caps(),
        "observe" => observed(frame(json!({ "locked": is_locked.load(Ordering::SeqCst) }))),
        "probe_foreground" => json!({ "ok": true, "result": frame(json!({})) }),
        "resolve_url_handler" => {
            json!({ "ok": true, "result": { "handlerBundleId": "com.example.browser" } })
        }
        "lock_state" => answer.clone(),
        _ => done(),
    });
    fake.adapter
        .set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    fake.observe().await;
    locked.store(false, Ordering::SeqCst);
    let receipt = fake.adapter.act(target(), command).await;
    (fake, receipt)
}

fn lock_answer(state: &str) -> Value {
    json!({ "ok": true, "result": { "lockState": state } })
}

#[tokio::test]
async fn one_live_answer_ends_a_cached_lock() {
    for caps in [
        all_guards as fn() -> Value,
        || status(true),
        || status(false),
    ] {
        for (name, command) in mutations() {
            let (fake, receipt) = after_a_cached_lock(caps, lock_answer("unlocked"), command).await;
            assert_eq!(
                receipt.verdict,
                CommandVerdict::Confirmed,
                "{name}: {receipt:?}"
            );
            assert_eq!(fake.count("lock_state"), 1, "{name}");
            assert_eq!(sent(&fake), 1, "{name}");
        }
    }
}

#[tokio::test]
async fn a_cached_lock_that_no_live_answer_ends_stays() {
    for caps in [
        all_guards as fn() -> Value,
        || status(true),
        || status(false),
    ] {
        for (answer_name, answer) in [
            ("locked", lock_answer("locked")),
            ("unknown", lock_answer("unknown")),
            ("no method", method_not_found()),
        ] {
            let mut commands = mutations();
            let bundle_id = "com.example.shop".to_owned();
            commands.push(("open app", PhoneCommand::OpenApp { bundle_id }));
            for (name, command) in commands {
                let name = format!("{name} {answer_name}");
                let (fake, receipt) =
                    after_a_cached_lock(caps, answer.clone(), command.clone()).await;
                refused_with(&receipt, "device_locked", &name);
                assert_eq!(fake.count("lock_state"), 1, "{name}");
                // A refusal does not use the lock up.
                refused_with(
                    &fake.adapter.act(target(), command).await,
                    "device_locked",
                    &name,
                );
                assert_eq!(sent(&fake), 0, "{name}");
            }
        }
    }
}

/// A driver that takes the question and stays silent. This waits out the real limit.
#[tokio::test]
async fn a_lock_answer_that_never_comes_counts_as_locked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("silent.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let server = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            open.push(stream);
        }
    });
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&path);
    adapter.note_lock_evidence(DEVICE, &json!({ "locked": true }));
    let started = std::time::Instant::now();
    let answer = adapter.confirm_cached_lock(DEVICE).await;
    assert_eq!(answer, CachedLock::Unconfirmed);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(asked.load(Ordering::SeqCst) >= 1);
    // Still remembered, for the next input.
    let again = adapter.confirm_cached_lock(DEVICE);
    let again = tokio::time::timeout(std::time::Duration::from_millis(50), again).await;
    assert!(again.is_err(), "the lock was forgotten: {again:?}");
    server.abort();
}

#[tokio::test]
async fn raw_taps_and_paced_swipes_stop_at_a_dark_display() {
    for state in NOT_INTERACTIVE {
        let fake = Fake::new(move |method, _| match method {
            "status" => json!({ "ok": true, "result": { "capabilities": {
                "foregroundBinding": true, "probeForeground": true, "tapPoint": true
            } } }),
            "observe" => observed(frame(json!({ "displayState": state }))),
            "probe_foreground" => {
                json!({ "ok": true, "result": frame(json!({ "displayState": state })) })
            }
            "control" => json!({ "ok": true, "result": {
                "deviceId": DEVICE, "controlEpoch": 1, "allowControl": true, "paused": false,
                "owner": "test"
            } }),
            _ => done(),
        });
        let tap = fake
            .adapter
            .try_atomic_tap_point(target(), 5.0, 5.0, None)
            .await;
        refused_with(
            &tap.expect("the driver has tapPoint"),
            "device_locked",
            state,
        );
        let swipe = serde_json::from_value(json!({
            "startX": 1.0, "startY": 1.0, "endX": 9.0, "endY": 9.0, "durationMs": 100,
            "motion": "place"
        }));
        let swiped = fake
            .adapter
            .swipe_with_options(target(), swipe.unwrap())
            .await;
        refused_with(&swiped, "device_locked", state);
        assert_eq!(sent(&fake), 0, "{state}");
    }
}

/// Opening an app leaves whatever is in front, so its check reads no screen, but a dark display
/// still stops it.
#[tokio::test]
async fn open_app_stops_at_a_dark_display() {
    let open = || PhoneCommand::OpenApp {
        bundle_id: "com.example.shop".to_owned(),
    };
    for state in NOT_INTERACTIVE {
        let fake = showing(json!({ "displayState": state }), true);
        refused_with(
            &fake.adapter.act(target(), open()).await,
            "device_locked",
            state,
        );
        assert_eq!(sent(&fake), 0, "{state}");
    }
    for (name, answer) in dark_answers() {
        if answer["ok"] == json!(false) {
            let fake = Fake::new(move |method, _| match method {
                "status" => status(true),
                "probe_foreground" => answer.clone(),
                _ => done(),
            });
            refused_with(
                &fake.adapter.act(target(), open()).await,
                "device_locked",
                name,
            );
            assert_eq!(sent(&fake), 0, "{name}");
        }
    }
    // A protected app in front is no reason to stay in it.
    let fake = showing(
        json!({ "foregroundBundle": "com.1password.1password" }),
        true,
    );
    let receipt = fake.adapter.act(target(), open()).await;
    assert_eq!(receipt.effect, ActionEffect::Done, "{receipt:?}");
}

/// The purchase sheet is drawn by its own process over the app that asked for it.
#[tokio::test]
async fn a_purchase_or_payment_sheet_over_an_allowed_app_stops_input() {
    for host in [
        "com.apple.ios.StoreKitUIService",
        "com.apple.PassbookUIService",
    ] {
        for extra in [
            json!({ "foregroundBundle": host }),
            json!({ "allBundles": ["com.example.notes", host] }),
            json!({ "all_bundles": [host] }),
            json!({ "visibleWindows": [{ "bundleId": host }] }),
        ] {
            for probe in [true, false] {
                let fake = showing(extra.clone(), probe);
                // The protected-app choice is off by default: this floor does not depend on it.
                let receipt = fake.press("volume_up").await;
                assert_eq!(
                    receipt.verdict,
                    CommandVerdict::Refused,
                    "{extra}: {receipt:?}"
                );
                assert!(receipt.nothing_sent, "{extra}");
                assert_eq!(sent(&fake), 0, "{extra}");
                assert_eq!(
                    fake.observe().await.verdict,
                    CommandVerdict::Refused,
                    "{extra}"
                );
            }
        }
    }
}
