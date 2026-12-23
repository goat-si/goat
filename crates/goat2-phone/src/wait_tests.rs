//! Tests for the shared wait loop (crate::wait), the shared batch stepping (crate::batch) and the
//! engine / adapter wiring of PhoneCommand::WaitFor and PhoneCommand::WaitGone.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::batch::run_batch_steps;
use crate::wait::{WaitMode, wait_for_text};
use crate::{
    ActionEffect, BoundingBox, CommandReceipt, CommandTarget, CommandVerdict, ElementRef,
    Goat2PhoneAdapter, ObservedElement, PhoneCommand, PrivacyCurtainGate, SnapshotId,
};

fn element(snapshot: &str, ref_id: &str, label: &str) -> ObservedElement {
    ObservedElement {
        element_ref: ElementRef::new(SnapshotId::new(snapshot).unwrap(), ref_id).unwrap(),
        role: "button".to_owned(),
        label: label.to_owned(),
        value: None,
        bounds: BoundingBox {
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 40.0,
        },
        enabled: true,
        is_secure: false,
    }
}

/// A confirmed observation receipt with explicit safe flags and the given elements.
fn observation(elements: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id: Some(SnapshotId::new("snap-w1").unwrap()),
        error_code: None,
        nothing_sent: false,
        detail: json!({
            "method": "phone.observe",
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "elements": elements,
        }),
    }
}

fn labelled(label: &str) -> Value {
    json!([{ "elementRef": { "snapshotId": "snap-w1", "refId": "@e4" }, "role": "text", "label": label }])
}

fn curtain() -> Arc<PrivacyCurtainGate> {
    Arc::new(PrivacyCurtainGate::new())
}

/// When each observation of a wait for text that never shows began, in ms from its start.
async fn observation_times(timeout_ms: u64) -> Vec<u128> {
    let gate = curtain();
    let started = tokio::time::Instant::now();
    let times = std::sync::Mutex::new(Vec::new());
    let out = wait_for_text(
        "phone.waitFor",
        "Done",
        WaitMode::Appear,
        timeout_ms,
        || async {
            times.lock().unwrap().push(started.elapsed().as_millis());
            observation(labelled("Loading"))
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
    assert_eq!(started.elapsed().as_millis(), u128::from(timeout_ms));
    times.into_inner().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_wait_looks_again_soon_and_then_every_quarter_second() {
    assert_eq!(
        observation_times(1_100).await,
        [0, 50, 125, 250, 500, 750, 1_000]
    );
    // The deadline cuts a pause short, and nothing is observed at or after it.
    assert_eq!(observation_times(60).await, [0, 50]);
    assert_eq!(observation_times(40).await, [0]);
}

#[tokio::test(start_paused = true)]
async fn wait_for_returns_the_matching_ref_and_snapshot() {
    let gate = curtain();
    let out = wait_for_text(
        "phone.waitFor",
        "  continue ",
        WaitMode::Appear,
        2_000,
        || async { observation(labelled("Tap to Continue")) },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["refId"], json!("@e4"));
    assert_eq!(out.detail["snapshotId"], json!("snap-w1"));
    assert_eq!(out.detail["polls"], json!(1));
}

#[tokio::test(start_paused = true)]
async fn wait_gone_confirms_only_after_a_complete_observation_without_the_text() {
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_for_text(
        "phone.waitGone",
        "loading",
        WaitMode::Gone,
        5_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if n < 2 {
                    observation(labelled("Loading..."))
                } else {
                    observation(labelled("Inbox"))
                }
            }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["gone"], json!(true));
    assert_eq!(out.detail["polls"], json!(3));
}

/// Observations that cannot prove absence: the wait never confirms WaitGone on them and ends
/// wait_inconclusive, nothing sent.
#[tokio::test(start_paused = true)]
async fn wait_gone_never_confirms_on_incomplete_observations() {
    let malformed = {
        let mut r = observation(json!([]));
        r.detail["elementsMalformed"] = json!(true);
        r
    };
    let missing_flags = {
        let mut r = observation(labelled("Inbox"));
        r.detail.as_object_mut().unwrap().remove("locked");
        r
    };
    let null_flag = {
        let mut r = observation(labelled("Inbox"));
        r.detail["secureScreenDetected"] = Value::Null;
        r
    };
    let locked = {
        let mut r = observation(labelled("Inbox"));
        r.detail["locked"] = json!(true);
        r
    };
    let empty = observation(json!([]));
    for (name, receipt) in [
        ("malformed", malformed),
        ("missing_flags", missing_flags),
        ("null_flag", null_flag),
        ("locked", locked),
        ("empty", empty),
    ] {
        let gate = curtain();
        let out = wait_for_text(
            "phone.waitGone",
            "loading",
            WaitMode::Gone,
            1_000,
            || {
                let receipt = receipt.clone();
                async move { receipt }
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(out.verdict, CommandVerdict::Refused, "{name}: {out:?}");
        assert_eq!(out.effect, ActionEffect::NotSent, "{name}");
        assert!(out.nothing_sent, "{name}");
        assert_eq!(
            out.error_code.as_deref(),
            Some("wait_inconclusive"),
            "{name}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn wait_stops_on_an_active_curtain_even_when_the_text_is_on_screen() {
    let gate = curtain();
    gate.set_global_curtain(true);
    let out = wait_for_text(
        "phone.waitFor",
        "continue",
        WaitMode::Appear,
        1_000,
        || async { observation(labelled("Continue")) },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));
    assert_eq!(out.effect, ActionEffect::NotSent);
    assert!(out.detail.get("refId").is_none());

    // The daemon's own curtain flag on the observation counts too.
    let gate = curtain();
    let out = wait_for_text(
        "phone.waitFor",
        "continue",
        WaitMode::Appear,
        1_000,
        || async {
            let mut r = observation(labelled("Continue"));
            r.detail["privacyCurtainActive"] = json!(true);
            r
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));
}

/// A curtain that turns on and back off while one observation runs changes the epoch: the
/// observation is discarded and the wait stops.
#[tokio::test(start_paused = true)]
async fn wait_discards_an_observation_taken_across_a_curtain_transition() {
    let gate = curtain();
    let out = wait_for_text(
        "phone.waitFor",
        "continue",
        WaitMode::Appear,
        1_000,
        || {
            gate.set_global_curtain(true);
            gate.set_global_curtain(false);
            async { observation(labelled("Continue")) }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));
    assert!(out.detail.get("refId").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_hung_observation_cannot_outlive_the_wait() {
    let gate = curtain();
    let started = tokio::time::Instant::now();
    let out = wait_for_text(
        "phone.waitFor",
        "continue",
        WaitMode::Appear,
        1_500,
        std::future::pending::<CommandReceipt>,
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(started.elapsed(), Duration::from_millis(1_500));
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"));
    assert_eq!(out.effect, ActionEffect::NotSent);
}

#[tokio::test(start_paused = true)]
async fn secure_values_never_match_and_bad_arguments_are_refused_unsent() {
    let gate = curtain();
    let out = wait_for_text(
        "phone.waitFor",
        "hunter2",
        WaitMode::Appear,
        600,
        || async {
            observation(json!([{ "label": "Password", "value": "hunter2", "isSecure": true }]))
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"));

    for (text, timeout) in [("", 1_000), ("   ", 1_000), ("ok", 0), ("ok", 60_001)] {
        let out = wait_for_text(
            "phone.waitFor",
            text,
            WaitMode::Appear,
            timeout,
            || async { observation(labelled("ok")) },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(
            out.error_code.as_deref(),
            Some("invalid_argument"),
            "{text:?} {timeout}"
        );
        assert!(out.nothing_sent);
    }
    let long = "x".repeat(257);
    let out = wait_for_text(
        "phone.waitFor",
        &long,
        WaitMode::Appear,
        1_000,
        || async { observation(labelled("ok")) },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("invalid_argument"));
}

#[tokio::test(start_paused = true)]
async fn a_refused_observation_ends_the_wait_unsent() {
    let gate = curtain();
    let out = wait_for_text(
        "phone.waitGone",
        "x",
        WaitMode::Gone,
        5_000,
        || async {
            CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("device_not_found".to_owned()),
                nothing_sent: true,
                detail: json!({}),
            }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Refused);
    assert_eq!(out.error_code.as_deref(), Some("device_not_found"));
    assert_eq!(out.effect, ActionEffect::NotSent);
    assert_eq!(out.detail["method"], json!("phone.waitGone"));
}

fn receipt(verdict: CommandVerdict) -> CommandReceipt {
    CommandReceipt {
        verdict,
        effect: match verdict {
            CommandVerdict::Confirmed => ActionEffect::Done,
            CommandVerdict::Refused => ActionEffect::NotSent,
            CommandVerdict::Unverifiable => ActionEffect::Unknown,
        },
        snapshot_id: None,
        error_code: None,
        nothing_sent: verdict == CommandVerdict::Refused,
        detail: json!({}),
    }
}

fn steps(n: usize) -> Vec<PhoneCommand> {
    (0..n).map(|_| PhoneCommand::Observe).collect()
}

#[tokio::test]
async fn batch_steps_keep_the_engine_batch_rules() {
    // Refused with stop_on_failure: halts after the refused step.
    let mut script = vec![CommandVerdict::Refused, CommandVerdict::Confirmed].into_iter();
    let out = run_batch_steps(steps(2), true, |_| {
        let v = script.next().unwrap();
        async move { receipt(v) }
    })
    .await;
    assert_eq!(
        (
            out.halted,
            out.final_verdict,
            out.completed_steps,
            out.receipts.len(),
            out.total_steps
        ),
        (true, CommandVerdict::Refused, 0, 1, 2)
    );

    // Refused without stop_on_failure: keeps going, not halted, still refused.
    let mut script = vec![CommandVerdict::Refused, CommandVerdict::Confirmed].into_iter();
    let out = run_batch_steps(steps(2), false, |_| {
        let v = script.next().unwrap();
        async move { receipt(v) }
    })
    .await;
    assert_eq!(
        (
            out.halted,
            out.final_verdict,
            out.completed_steps,
            out.receipts.len()
        ),
        (false, CommandVerdict::Refused, 1, 2)
    );

    // Unverifiable always halts, whatever stop_on_failure says.
    let mut script = vec![CommandVerdict::Unverifiable, CommandVerdict::Confirmed].into_iter();
    let out = run_batch_steps(steps(2), false, |_| {
        let v = script.next().unwrap();
        async move { receipt(v) }
    })
    .await;
    assert_eq!(
        (
            out.halted,
            out.final_verdict,
            out.completed_steps,
            out.receipts.len()
        ),
        (true, CommandVerdict::Unverifiable, 0, 1)
    );
}

/// The in-process engine really waits: on origin the WaitFor/WaitGone arm confirmed at once without
/// looking at the screen.
#[tokio::test(start_paused = true)]
async fn engine_wait_for_times_out_when_the_text_never_shows() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let out = adapter
        .command_engine()
        .execute_one(
            CommandTarget::new("mock-ios-01"),
            PhoneCommand::WaitFor {
                text: "this text is not on screen".to_owned(),
                timeout_ms: 1_000,
            },
        )
        .await;
    assert_eq!(out.verdict, CommandVerdict::Refused, "{out:?}");
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"));
    assert_eq!(out.effect, ActionEffect::NotSent);
}

/// A direct engine wait returns the engine's current snapshot and ref, so the next action on that
/// ref is accepted (not stale).
#[tokio::test(start_paused = true)]
async fn engine_wait_for_ref_and_snapshot_drive_the_next_tap() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    driver.set_custom_elements(Some(vec![element("s", "@e3", "Continue")]));
    let lease = adapter
        .claim_control("mock-ios-01", "wait-test")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-ios-01", lease.control_epoch);
    let found = adapter
        .command_engine()
        .execute_one(
            target.clone(),
            PhoneCommand::WaitFor {
                text: "continue".to_owned(),
                timeout_ms: 2_000,
            },
        )
        .await;
    assert_eq!(found.verdict, CommandVerdict::Confirmed, "{found:?}");
    let ref_id = found.detail["refId"].as_str().expect("refId").to_owned();
    let snapshot =
        SnapshotId::new(found.detail["snapshotId"].as_str().expect("snapshotId")).unwrap();
    assert_eq!(ref_id, "@e3");
    let tapped = adapter
        .command_engine()
        .execute_one(
            target,
            PhoneCommand::Tap {
                ref_id,
                snapshot_id: Some(snapshot),
            },
        )
        .await;
    assert_eq!(tapped.verdict, CommandVerdict::Confirmed, "{tapped:?}");
}

#[tokio::test(start_paused = true)]
async fn adapter_wait_gone_polls_until_the_element_leaves() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    driver.set_custom_elements(Some(vec![
        element("s", "@e1", "Uploading"),
        element("s", "@e2", "Cancel"),
    ]));
    let later = Arc::clone(&driver);
    tokio::spawn(async move {
        // discipline-allow: test-fixed-sleep paused tokio clock and an in-process mock (no child); it only orders the screen change
        tokio::time::sleep(Duration::from_millis(600)).await;
        later.set_custom_elements(Some(vec![element("s", "@e2", "Done")]));
    });
    let out = adapter
        .act(
            CommandTarget::new("mock-ios-01"),
            PhoneCommand::WaitGone {
                text: "uploading".to_owned(),
                timeout_ms: 5_000,
            },
        )
        .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert!(out.detail["polls"].as_u64().unwrap() >= 2, "{out:?}");
}

/// Composed and decomposed spellings of the same text are one text: otherwise a decomposed label
/// would let waitGone confirm that composed text is gone while it is on screen.
#[tokio::test(start_paused = true)]
async fn waits_match_canonically_equivalent_text() {
    let composed = "\u{D55C}\u{AE00} caf\u{E9}"; // 한글 café, precomposed
    let decomposed = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF} cafe\u{301}";
    for (query, shown) in [(composed, decomposed), (decomposed, composed)] {
        let gate = curtain();
        let found = wait_for_text(
            "phone.waitFor",
            query,
            WaitMode::Appear,
            1_000,
            || async move { observation(labelled(shown)) },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(
            found.verdict,
            CommandVerdict::Confirmed,
            "{query:?} vs {shown:?}"
        );
        let gone = wait_for_text(
            "phone.waitGone",
            query,
            WaitMode::Gone,
            1_000,
            || async move { observation(labelled(shown)) },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(
            gone.error_code.as_deref(),
            Some("wait_timeout"),
            "{query:?} vs {shown:?}"
        );
    }
}

/// An element that is not an object with a string label or text leaves part of the screen unread.
#[tokio::test(start_paused = true)]
async fn wait_gone_never_confirms_with_unreadable_elements() {
    for elements in [
        json!([null]),
        json!(["Inbox"]),
        json!([{ "role": "image" }]),
        json!([{ "label": "Inbox" }, { "label": 7 }]),
        json!([{ "label": "", "text": 7 }]),
        json!([{ "label": "Inbox", "value": { "nested": "Loading" } }]),
    ] {
        let gate = curtain();
        let out = wait_for_text(
            "phone.waitGone",
            "loading",
            WaitMode::Gone,
            1_000,
            || {
                let elements = elements.clone();
                async move { observation(elements) }
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(
            out.error_code.as_deref(),
            Some("wait_inconclusive"),
            "{elements}"
        );
    }
}

/// A release that fails after dispatch has an unknown effect and taints the session; it is not
/// reported as nothing sent.
#[tokio::test]
async fn release_hid_failure_after_dispatch_is_unknown_and_taints() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let lease = adapter
        .claim_control("mock-ios-01", "release-test")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-ios-01", lease.control_epoch);
    driver.arm_release_hid_transport_fault();
    let out = adapter.act(target.clone(), PhoneCommand::ReleaseHid).await;
    assert_eq!(out.verdict, CommandVerdict::Unverifiable, "{out:?}");
    assert_eq!(out.effect, ActionEffect::Unknown);
    assert!(!out.nothing_sent);
    let after = adapter
        .act(
            target,
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(after.error_code.as_deref(), Some("tainted_session"));
}

/// An unknown release taints the engine itself: a direct engine call and an in-process batch both
/// refuse later input until a clean observation clears it.
#[tokio::test]
async fn engine_release_hid_unknown_taints_direct_calls_and_batches() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let lease = adapter
        .claim_control("mock-ios-01", "release-engine")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-ios-01", lease.control_epoch);
    let engine = adapter.command_engine();
    driver.arm_release_hid_transport_fault();
    let released = engine
        .execute_one(target.clone(), PhoneCommand::ReleaseHid)
        .await;
    assert_eq!(
        released.verdict,
        CommandVerdict::Unverifiable,
        "{released:?}"
    );
    let home = || PhoneCommand::Button {
        button: "home".to_owned(),
    };
    let direct = engine.execute_one(target.clone(), home()).await;
    assert_eq!(direct.verdict, CommandVerdict::Refused, "{direct:?}");
    assert_eq!(direct.effect, ActionEffect::NotSent);
    assert_eq!(direct.error_code.as_deref(), Some("tainted_session"));

    // In-process batch: an unknown release halts the batch and taints what follows.
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let lease = adapter
        .claim_control("mock-ios-01", "release-batch")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-ios-01", lease.control_epoch);
    driver.arm_release_hid_transport_fault();
    let mut request = crate::BatchActionRequest::new(vec![PhoneCommand::ReleaseHid, home()]);
    request.stop_on_failure = false;
    let batch = adapter.act_batch(target.clone(), request).await;
    assert_eq!(
        (batch.halted, batch.final_verdict, batch.receipts.len()),
        (true, CommandVerdict::Unverifiable, 1)
    );
    let after = adapter.act(target, home()).await;
    assert_eq!(
        after.error_code.as_deref(),
        Some("tainted_session"),
        "{after:?}"
    );
}

/// After an unknown release, an observation taken before it cannot clear the taint; a fresh one
/// can.
#[tokio::test]
async fn release_hid_taint_clears_only_with_an_observation_taken_after_it() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let lease = adapter
        .claim_control("mock-ios-01", "release-boundary")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-ios-01", lease.control_epoch);
    let engine = adapter.command_engine();
    let before = engine
        .execute_one(target.clone(), PhoneCommand::Observe)
        .await;
    let before_snapshot = before.snapshot_id.expect("snapshot before the release");
    driver.arm_release_hid_transport_fault();
    let released = engine
        .execute_one(target.clone(), PhoneCommand::ReleaseHid)
        .await;
    assert_eq!(released.verdict, CommandVerdict::Unverifiable);
    assert!(
        engine
            .clear_taint("mock-ios-01", &before_snapshot)
            .await
            .is_err(),
        "a pre-release snapshot must not clear the taint"
    );
    let after = engine
        .execute_one(target.clone(), PhoneCommand::Observe)
        .await;
    let after_snapshot = after.snapshot_id.expect("fresh snapshot");
    engine
        .clear_taint("mock-ios-01", &after_snapshot)
        .await
        .expect("a post-release observation clears it");
    let home = engine
        .execute_one(
            target,
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(home.verdict, CommandVerdict::Confirmed, "{home:?}");
}

#[tokio::test(start_paused = true)]
async fn wait_for_polls_through_explicit_transient_transition_and_fails_closed_on_hard_curtains() {
    let transient_frame = || {
        let mut r = observation(json!([]));
        r.detail["privacyCurtainActive"] = json!(true);
        r.detail["secureScreenDetected"] = json!(true);
        r.detail["transientTransition"] = json!(true);
        r.detail["banners"] = json!(["privacy_curtain_active", "secure_screen_detected"]);
        r.detail["curtainSignals"] = json!({
            "platform": { "transient_transition": true, "flag_secure": false }
        });
        r
    };

    // 1) Two transient redraw frames followed by a clear frame with the target text -> Confirmed.
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_for_text(
        "phone.waitFor",
        "ready",
        WaitMode::Appear,
        3_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let frame = if n < 2 {
                transient_frame()
            } else {
                observation(labelled("Ready"))
            };
            async move { frame }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["polls"], json!(3));

    // 2) Persistent transient transition until deadline -> privacy_curtain_active after multiple polls.
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_for_text(
        "phone.waitFor",
        "ready",
        WaitMode::Appear,
        700,
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            let frame = transient_frame();
            async move { frame }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));
    assert!(
        calls.load(Ordering::SeqCst) >= 2,
        "must poll across transient redraws"
    );

    // 3) Hard security curtains / banners / signals / malformed metadata MUST abort on poll 1.
    let mut locked_transient = transient_frame();
    locked_transient.detail["locked"] = json!(true);

    let mut null_lock_transient = transient_frame();
    null_lock_transient.detail["locked"] = Value::Null;

    let mut flag_secure_banner = transient_frame();
    flag_secure_banner.detail["banners"] = json!(["flag_secure_window"]);

    let mut pin_keypad_banner = transient_frame();
    pin_keypad_banner.detail["banners"] = json!(["secure_pin_keypad_detected"]);

    let mut flag_secure_signal = transient_frame();
    flag_secure_signal.detail["curtainSignals"] = json!({
        "platform": { "transient_transition": true, "flag_secure": true }
    });

    let mut biometric_signal = transient_frame();
    biometric_signal.detail["curtainSignals"] = json!({
        "platform": { "transient_transition": true, "biometric": true }
    });

    let mut pw_field_transient = transient_frame();
    pw_field_transient.detail["hasPasswordField"] = json!(true);

    let mut malformed_banners = transient_frame();
    malformed_banners.detail["banners"] = json!("not-an-array");

    let mut malformed_signals = transient_frame();
    malformed_signals.detail["curtainSignals"] = json!({ "platform": "bad" });

    let mut secure_without_curtain = observation(labelled("Ready"));
    secure_without_curtain.detail["secureScreenDetected"] = json!(true);

    for (name, receipt) in [
        ("locked_transient", locked_transient),
        ("null_lock_transient", null_lock_transient),
        ("flag_secure_banner", flag_secure_banner),
        ("pin_keypad_banner", pin_keypad_banner),
        ("flag_secure_signal", flag_secure_signal),
        ("biometric_signal", biometric_signal),
        ("pw_field_transient", pw_field_transient),
        ("malformed_banners", malformed_banners),
        ("malformed_signals", malformed_signals),
        ("secure_without_curtain", secure_without_curtain),
    ] {
        let gate = curtain();
        let polls = AtomicUsize::new(0);
        let out = wait_for_text(
            "phone.waitFor",
            "ready",
            WaitMode::Appear,
            2_000,
            || {
                polls.fetch_add(1, Ordering::SeqCst);
                let receipt = receipt.clone();
                async move { receipt }
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(
            out.error_code.as_deref(),
            Some("privacy_curtain_active"),
            "{name}: {out:?}"
        );
        assert_eq!(
            polls.load(Ordering::SeqCst),
            1,
            "{name} must abort immediately on poll 1"
        );
    }

    // 4) WaitFor must NEVER confirm on a locked observation even when matching text is present,
    //    and a missing-flag poll after a transient curtain must not clear the unresolved curtain.
    let gate = curtain();
    let out = wait_for_text(
        "phone.waitFor",
        "ready",
        WaitMode::Appear,
        600,
        || async {
            let mut r = observation(labelled("Ready"));
            r.detail["locked"] = json!(true);
            r
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Refused, "{out:?}");

    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_for_text(
        "phone.waitFor",
        "ready",
        WaitMode::Appear,
        600,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let frame = if n == 0 {
                transient_frame()
            } else {
                let mut r = observation(labelled("Ready"));
                r.detail.as_object_mut().unwrap().remove("locked");
                r
            };
            async move { frame }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(
        out.error_code.as_deref(),
        Some("privacy_curtain_active"),
        "missing-flag poll must not confirm or clear unresolved transient curtain: {out:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn wait_until_stable_requires_consecutive_clear_frames_and_resets_on_transient_or_lock() {
    use crate::wait::wait_until_stable;

    let transient_frame = || {
        let mut r = observation(json!([]));
        r.detail["privacyCurtainActive"] = json!(true);
        r.detail["secureScreenDetected"] = json!(true);
        r.detail["transientTransition"] = json!(true);
        r
    };

    // 1) Transient redraw frames followed by consecutive clear identical frames -> Confirmed.
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        100,
        2_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let frame = if n < 2 {
                transient_frame()
            } else {
                observation(labelled("Settled"))
            };
            async move { frame }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["settled"], json!(true));
    assert_eq!(out.detail["locked"], json!(false));
    assert_eq!(out.detail["secureScreenDetected"], json!(false));
    assert_eq!(out.detail["privacyCurtainActive"], json!(false));
    assert!(out.detail["clearFrames"].as_u64().unwrap() >= 2);

    // 2) Locked frame aborts immediately with privacy_curtain_active on poll 1.
    let gate = curtain();
    let locked_calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        100,
        2_000,
        || {
            locked_calls.fetch_add(1, Ordering::SeqCst);
            async {
                let mut r = observation(labelled("Locked"));
                r.detail["locked"] = json!(true);
                r
            }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));
    assert_eq!(locked_calls.load(Ordering::SeqCst), 1);

    // 3) Persistent transient curtain until deadline ends privacy_curtain_active (never settled).
    let gate = curtain();
    let out = wait_until_stable(
        "phone.waitStable",
        100,
        400,
        || {
            let frame = transient_frame();
            async move { frame }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));
}

/// A release with an unknown outcome on an already tainted session moves the recovery boundary:
/// neither the snapshot observed between the two failures nor an older one clears it.
#[tokio::test]
async fn release_hid_on_a_tainted_session_moves_the_recovery_boundary() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let lease = adapter
        .claim_control("mock-ios-01", "release-retaint")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-ios-01", lease.control_epoch);
    let engine = adapter.command_engine();
    let s1 = engine
        .execute_one(target.clone(), PhoneCommand::Observe)
        .await
        .snapshot_id
        .expect("s1");
    driver.arm_unknown_fault();
    let unknown = engine
        .execute_one(
            target.clone(),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(unknown.verdict, CommandVerdict::Unverifiable, "{unknown:?}");
    let s2 = engine
        .execute_one(target.clone(), PhoneCommand::Observe)
        .await
        .snapshot_id
        .expect("s2");
    driver.arm_release_hid_transport_fault();
    let released = engine
        .execute_one(target.clone(), PhoneCommand::ReleaseHid)
        .await;
    assert_eq!(released.verdict, CommandVerdict::Unverifiable);
    assert!(
        engine.clear_taint("mock-ios-01", &s2).await.is_err(),
        "s2 predates the release"
    );
    assert!(
        engine.clear_taint("mock-ios-01", &s1).await.is_err(),
        "s1 is older still"
    );
    let s3 = engine
        .execute_one(target, PhoneCommand::Observe)
        .await
        .snapshot_id
        .expect("s3");
    engine
        .clear_taint("mock-ios-01", &s3)
        .await
        .expect("an observation after the release clears it");
}

/// #6580 / #6602: Android mid-transition S3 `security_scan_incomplete` / S1 bracket-mismatch
/// frames and `window_offscreen_transition` refusals must not abort `wait_until_stable`, while
/// real FLAG_SECURE, keyguard/biometric, omitted password nodes, black frames, protected apps,
/// and malformed/persistent curtains must still fail closed.
#[tokio::test(start_paused = true)]
async fn wait_until_stable_rides_out_android_s3_scan_and_offscreen_transition_but_blocks_hard_security()
 {
    use crate::wait::wait_until_stable;

    let android_s3_transition = || {
        let mut r = observation(json!([]));
        r.detail["foregroundBundle"] = json!("com.android.settings");
        r.detail["platform"] = json!("android_emulator");
        r.detail["privacyCurtainActive"] = json!(true);
        r.detail["secureScreenDetected"] = json!(true);
        r.detail["surfaceAttested"] = json!(false);
        r.detail["hasPasswordField"] = json!(false);
        r.detail["banners"] = json!([
            "secure_screen_detected",
            "wait_auth_recommended",
            "privacy_curtain_active"
        ]);
        r.detail["curtainSignals"] = json!({
            "curtainTrigger": "secure_screen",
            "customPinKeypad": false,
            "locked": false,
            "secureScreenDetected": true,
            "tierBMaskUnresolvable": false,
            "platform": {
                "fired": ["S3"],
                "locked": false,
                "reason": "security_scan_incomplete",
                "s1DexSecureWindowPackages": [],
                "s1DexWindowSecure": false,
                "s1ForegroundBracketMismatch": false,
                "s1WindowManagerFlagSecure": false,
                "s2KeyguardOrBiometric": false,
                "s3AxRootMissingOrPassword": true,
                "s3OmittedPasswordNode": false,
                "s3SecurityScanIncomplete": true,
                "s4BlackFrameWhileDisplayOn": false,
                "secureScreenDetected": true,
                "transientNullRoot": false,
                "transientTransition": false
            }
        });
        r
    };

    let offscreen_refusal = || CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("policy_denied".to_owned()),
        nothing_sent: true,
        detail: json!({
            "error": "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance",
            "method": "phone.observe"
        }),
    };

    // 1) S3 scan incomplete -> offscreen transition -> settled clear frames => Confirmed.
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        100,
        3_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let frame = match n {
                0 => android_s3_transition(),
                1 | 2 => offscreen_refusal(),
                _ => {
                    let mut c = observation(labelled("Screen timeout"));
                    c.detail["surfaceAttested"] = json!(true);
                    c
                }
            };
            async move { frame }
        },
        || gate.snapshot("emulator-5690"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["settled"], json!(true));
    assert!(calls.load(Ordering::SeqCst) >= 5);

    // 2) Persistent S3 transition until deadline => privacy_curtain_active (never settled/timeout).
    let gate = curtain();
    let out = wait_until_stable(
        "phone.waitStable",
        100,
        400,
        || {
            let f = android_s3_transition();
            async move { f }
        },
        || gate.snapshot("emulator-5690"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("privacy_curtain_active"));

    // 3) Persistent offscreen transition until deadline => window_offscreen_transition (not policy_denied).
    let gate = curtain();
    let out = wait_until_stable(
        "phone.waitStable",
        100,
        400,
        || {
            let f = offscreen_refusal();
            async move { f }
        },
        || gate.snapshot("emulator-5690"),
    )
    .await;
    assert_eq!(
        out.error_code.as_deref(),
        Some("window_offscreen_transition"),
        "{out:?}"
    );

    // 4) Hard security signals MUST still abort on poll 1 with privacy_curtain_active.
    let mut hard_cases: Vec<(&str, CommandReceipt)> = Vec::new();
    for (name, key, val) in [
        ("flag_secure", "s1WindowManagerFlagSecure", json!(true)),
        ("dex_window_secure", "s1DexWindowSecure", json!(true)),
        (
            "dex_secure_pkgs",
            "s1DexSecureWindowPackages",
            json!(["com.bank.app"]),
        ),
        ("keyguard_biometric", "s2KeyguardOrBiometric", json!(true)),
        ("omitted_password", "s3OmittedPasswordNode", json!(true)),
        ("black_frame", "s4BlackFrameWhileDisplayOn", json!(true)),
    ] {
        let mut r = android_s3_transition();
        r.detail["curtainSignals"]["platform"][key] = val;
        hard_cases.push((name, r));
    }
    let mut missing_flag_secure = android_s3_transition();
    missing_flag_secure.detail["curtainSignals"]["platform"]
        .as_object_mut()
        .unwrap()
        .remove("s1WindowManagerFlagSecure");
    hard_cases.push(("missing_flag_secure", missing_flag_secure));

    let mut custom_keypad = android_s3_transition();
    custom_keypad.detail["curtainSignals"]["customPinKeypad"] = json!(true);
    hard_cases.push(("custom_pin_keypad", custom_keypad));

    let mut unresolvable_mask = android_s3_transition();
    unresolvable_mask.detail["curtainSignals"]["tierBMaskUnresolvable"] = json!(true);
    hard_cases.push(("tier_b_mask_unresolvable", unresolvable_mask));

    let mut locked = android_s3_transition();
    locked.detail["locked"] = json!(true);
    hard_cases.push(("locked", locked));

    let mut has_pw = android_s3_transition();
    has_pw.detail["hasPasswordField"] = json!(true);
    hard_cases.push(("has_password_field", has_pw));

    let mut media_failed = android_s3_transition();
    media_failed.detail["banners"] = json!(["media_capture_failed_closed"]);
    hard_cases.push(("media_capture_failed_closed", media_failed));

    for (name, bad) in hard_cases {
        let gate = curtain();
        let n = AtomicUsize::new(0);
        let out = wait_until_stable(
            "phone.waitStable",
            100,
            2_000,
            || {
                n.fetch_add(1, Ordering::SeqCst);
                let f = bad.clone();
                async move { f }
            },
            || gate.snapshot("emulator-5690"),
        )
        .await;
        assert_eq!(
            out.error_code.as_deref(),
            Some("privacy_curtain_active"),
            "hard security case '{name}' must fail closed with privacy_curtain_active: {out:?}"
        );
        assert_eq!(
            n.load(Ordering::SeqCst),
            1,
            "hard security case '{name}' must abort on poll 1"
        );
    }
}

/// #6602: `observe` transition-retry predicate allows bounded refresh ONLY for proven Android
/// mid-transition frames (`s3SecurityScanIncomplete` / `s1ForegroundBracketMismatch` /
/// `window_offscreen_transition`) and rejects unattested frames without transition proof,
/// malformed metadata, secure overlays, FLAG_SECURE, and protected apps immediately.
#[tokio::test]
async fn sidecar_observe_transition_retry_allows_proven_transition_and_rejects_leaks_and_protected_apps()
 {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();

    let s1_bracket_transition = || {
        let mut r = observation(json!([]));
        r.detail["foregroundBundle"] = json!("com.google.android.apps.nexuslauncher");
        r.detail["platform"] = json!("android_emulator");
        r.detail["privacyCurtainActive"] = json!(true);
        r.detail["secureScreenDetected"] = json!(true);
        r.detail["surfaceAttested"] = json!(false);
        r.detail["hasPasswordField"] = json!(false);
        r.detail["curtainSignals"] = json!({
            "customPinKeypad": false,
            "locked": false,
            "secureScreenDetected": true,
            "tierBMaskUnresolvable": false,
            "platform": {
                "fired": ["S1", "S3"],
                "locked": false,
                "reason": "security_scan_incomplete",
                "s1DexSecureWindowPackages": [],
                "s1DexWindowSecure": false,
                "s1ForegroundBracketMismatch": true,
                "s1WindowManagerFlagSecure": false,
                "s2KeyguardOrBiometric": false,
                "s3OmittedPasswordNode": false,
                "s3SecurityScanIncomplete": true,
                "s4BlackFrameWhileDisplayOn": false,
                "transientTransition": false
            }
        });
        r
    };

    assert!(
        adapter
            .should_retry_sidecar_observe("emulator-5690", &s1_bracket_transition())
            .await,
        "S1/S3 transition with zero hard signals on allowed app should be retryable"
    );

    // Normalized window_offscreen_transition refusal is retryable; generic policy_denied is not.
    let mut offscreen = CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("policy_denied".to_owned()),
        nothing_sent: true,
        detail: json!({
            "error": "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance"
        }),
    };
    crate::refusal::normalize_policy_denied_receipt(&mut offscreen);
    assert_eq!(
        offscreen.error_code.as_deref(),
        Some("window_offscreen_transition")
    );
    assert!(
        adapter
            .should_retry_sidecar_observe("emulator-5690", &offscreen)
            .await
    );

    let generic_denied = CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("policy_denied".to_owned()),
        nothing_sent: true,
        detail: json!({ "error": "policy denied: blocked" }),
    };
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &generic_denied)
            .await
    );

    // Bare unattested frame without proven transition signals must NOT retry.
    let mut bare_unattested = observation(labelled("Home"));
    bare_unattested.detail["surfaceAttested"] = json!(false);
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &bare_unattested)
            .await
    );

    // Protected app must NEVER retry even with transition signals.
    let mut protected_app = s1_bracket_transition();
    protected_app.detail["foregroundBundle"] = json!("com.1password.1password");
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &protected_app)
            .await
    );

    // Malformed surface field must NEVER retry.
    let mut malformed = s1_bracket_transition();
    malformed.detail["secureOverlay"] = json!("malformed-string");
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &malformed)
            .await
    );

    // Real secure overlay must NEVER retry.
    let mut overlay = s1_bracket_transition();
    overlay.detail["secureOverlay"] = json!(true);
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &overlay)
            .await
    );

    // Real FLAG_SECURE must NEVER retry.
    let mut flag_secure = s1_bracket_transition();
    flag_secure.detail["curtainSignals"]["platform"]["s1WindowManagerFlagSecure"] = json!(true);
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &flag_secure)
            .await
    );

    // Active host curtain must block retry immediately.
    adapter
        .privacy_curtain()
        .set_device_curtain("emulator-5690", true);
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &s1_bracket_transition())
            .await
    );

    // P2 defense-in-depth: authoritative detail.code prevents fallback into detail.error,
    // and malformed delimiter after ')' is rejected.
    assert_eq!(
        crate::extract_embedded_policy_subcode(&json!({
            "code": "hard_denied_app",
            "error": "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance"
        })),
        Some("hard_denied_app")
    );
    assert_eq!(
        crate::extract_embedded_policy_subcode(&json!({
            "code": "custom_unlisted_rule",
            "error": "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance"
        })),
        None
    );
    assert_eq!(
        crate::extract_embedded_policy_subcode(&json!({
            "error": "policy denied (window_offscreen_transition) trailing text"
        })),
        None
    );
    assert_eq!(
        crate::extract_embedded_policy_subcode(&json!({
            "error": "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance"
        })),
        Some("window_offscreen_transition")
    );

    // P2 defense-in-depth: nested curtainSignals.locked: true must fail closed.
    let mut nested_locked = s1_bracket_transition();
    nested_locked.detail["curtainSignals"]["locked"] = json!(true);
    adapter
        .privacy_curtain()
        .set_device_curtain("emulator-5690", false);
    assert!(
        !adapter
            .should_retry_sidecar_observe("emulator-5690", &nested_locked)
            .await
    );
}

/// R1-P1 regression: host `PrivacyCurtainGate` activation or ABA toggle during
/// `observe_sidecar_with_transition_retries` backoff must abort fail-closed without dispatching a
/// second capture and must never return live AX elements.
#[tokio::test(start_paused = true)]
async fn sidecar_observe_retry_fails_closed_on_host_curtain_activation_and_aba_toggle() {
    let transient = || {
        let mut r = observation(json!([]));
        r.detail["foregroundBundle"] = json!("com.android.settings");
        r.detail["privacyCurtainActive"] = json!(true);
        r.detail["secureScreenDetected"] = json!(true);
        r.detail["surfaceAttested"] = json!(false);
        r.detail["hasPasswordField"] = json!(false);
        r.detail["curtainSignals"] = json!({
            "customPinKeypad": false,
            "locked": false,
            "secureScreenDetected": true,
            "tierBMaskUnresolvable": false,
            "platform": {
                "locked": false,
                "reason": "security_scan_incomplete",
                "s1DexSecureWindowPackages": [],
                "s1DexWindowSecure": false,
                "s1ForegroundBracketMismatch": false,
                "s1WindowManagerFlagSecure": false,
                "s2KeyguardOrBiometric": false,
                "s3OmittedPasswordNode": false,
                "s3SecurityScanIncomplete": true,
                "s4BlackFrameWhileDisplayOn": false,
                "transientTransition": false
            }
        });
        r
    };

    // 1) Host EmergencyStop / hold raised during retry backoff -> aborts before 2nd capture.
    let (adapter, _) = Goat2PhoneAdapter::with_mock_default();
    let curtain = adapter.privacy_curtain();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = Arc::clone(&calls);
    let curtain_c = Arc::clone(&curtain);
    tokio::spawn(async move {
        // discipline-allow: test-fixed-sleep virtual tokio clock (start_paused = true); orders curtain raise inside retry backoff
        tokio::time::sleep(Duration::from_millis(50)).await;
        curtain_c.set_global_curtain(true);
    });
    let (receipt, _) = adapter
        .observe_sidecar_with_transition_retries(
            "emulator-5690",
            4,
            Duration::from_millis(200),
            || {
                calls_c.fetch_add(1, Ordering::SeqCst);
                let f = transient();
                async move { f }
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(
        receipt.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert_eq!(receipt.detail["elements"], json!([]));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "must not dispatch 2nd capture under curtain"
    );

    // 2) ABA toggle (false -> true -> false) during retry backoff -> aborts before 2nd capture.
    let (adapter_aba, _) = Goat2PhoneAdapter::with_mock_default();
    let curtain_aba = adapter_aba.privacy_curtain();
    let calls_aba = Arc::new(AtomicUsize::new(0));
    let calls_aba_c = Arc::clone(&calls_aba);
    tokio::spawn(async move {
        // discipline-allow: test-fixed-sleep virtual tokio clock (start_paused = true); orders ABA curtain toggle inside retry backoff
        tokio::time::sleep(Duration::from_millis(50)).await;
        curtain_aba.set_device_curtain("emulator-5690", true);
        curtain_aba.set_device_curtain("emulator-5690", false);
    });
    let (receipt_aba, _) = adapter_aba
        .observe_sidecar_with_transition_retries(
            "emulator-5690",
            4,
            Duration::from_millis(200),
            || {
                calls_aba_c.fetch_add(1, Ordering::SeqCst);
                let f = transient();
                async move { f }
            },
        )
        .await;
    assert_eq!(receipt_aba.verdict, CommandVerdict::Refused);
    assert_eq!(
        receipt_aba.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert_eq!(
        calls_aba.load(Ordering::SeqCst),
        1,
        "ABA toggle must abort before dispatching 2nd capture"
    );

    // 3) Clean recovery when no host curtain fires: attempt 0 transient -> attempt 1 clear.
    let (adapter_ok, _) = Goat2PhoneAdapter::with_mock_default();
    let calls_ok = Arc::new(AtomicUsize::new(0));
    let calls_ok_c = Arc::clone(&calls_ok);
    let (receipt_ok, _) = adapter_ok
        .observe_sidecar_with_transition_retries(
            "emulator-5690",
            4,
            Duration::from_millis(200),
            || {
                let n = calls_ok_c.fetch_add(1, Ordering::SeqCst);
                let frame = if n == 0 {
                    transient()
                } else {
                    let mut c = observation(labelled("Ready"));
                    c.detail["surfaceAttested"] = json!(true);
                    c
                };
                async move { frame }
            },
        )
        .await;
    assert_eq!(receipt_ok.verdict, CommandVerdict::Confirmed);
    assert_eq!(calls_ok.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn unattested_transient_transition_without_curtain_retries_while_bare_or_hard_security_fails_closed()
 {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();

    let transition_unattested = || {
        let mut r = observation(labelled("Settings"));
        r.detail["foregroundBundle"] = json!("com.apple.Preferences");
        r.detail["surfaceAttested"] = json!(false);
        r.detail["transientTransition"] = json!(true);
        r.detail["privacyCurtainActive"] = json!(false);
        r.detail["secureScreenDetected"] = json!(false);
        r.detail["locked"] = json!(false);
        r.detail["hasPasswordField"] = json!(false);
        r
    };

    // 1) Explicit transientTransition + surfaceAttested:false (with curtain/secure false, unlocked,
    //    no hard security signals) retries cleanly until an attested frame settles.
    assert!(
        adapter
            .should_retry_sidecar_observe("sim-01", &transition_unattested())
            .await,
        "unattested transition frame with transientTransition:true must retry"
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = Arc::clone(&calls);
    let (settled, _) = adapter
        .observe_sidecar_with_transition_retries("sim-01", 6, Duration::from_millis(250), || {
            let n = calls_c.fetch_add(1, Ordering::SeqCst);
            let frame = if n < 2 {
                transition_unattested()
            } else {
                let mut ok = observation(labelled("Settings"));
                ok.detail["surfaceAttested"] = json!(true);
                ok
            };
            async move { frame }
        })
        .await;
    assert_eq!(settled.verdict, CommandVerdict::Confirmed);
    assert_eq!(settled.detail["surfaceAttested"], json!(true));
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    // 2) Bare surfaceAttested:false without transientTransition MUST STILL NOT retry.
    let mut bare = observation(labelled("Settings"));
    bare.detail["surfaceAttested"] = json!(false);
    assert!(
        !adapter.should_retry_sidecar_observe("sim-01", &bare).await,
        "bare unattested frame without transientTransition must not retry"
    );

    // 3) Hard security signals, platform transient false, malformed fields, password field, or
    //    blocked apps MUST NOT retry even with transientTransition:true.
    let mut hard_banner = transition_unattested();
    hard_banner.detail["banners"] = json!(["flag_secure_window"]);

    let mut hard_signal = transition_unattested();
    hard_signal.detail["curtainSignals"] = json!({ "platform": { "flag_secure": true } });

    let mut platform_false = transition_unattested();
    platform_false.detail["curtainSignals"] =
        json!({ "platform": { "transientTransition": false } });

    let mut password_field = transition_unattested();
    password_field.detail["hasPasswordField"] = json!(true);

    let mut malformed = transition_unattested();
    malformed.detail["secureOverlay"] = json!("not-a-bool");

    let mut blocked_app = transition_unattested();
    blocked_app.detail["foregroundBundle"] = json!("com.1password.1password");

    for (name, frame) in [
        ("hard_banner", hard_banner),
        ("hard_signal", hard_signal),
        ("platform_false", platform_false),
        ("password_field", password_field),
        ("malformed", malformed),
        ("blocked_app", blocked_app),
    ] {
        assert!(
            !adapter.should_retry_sidecar_observe("sim-01", &frame).await,
            "unattested transition case `{name}` must NOT retry"
        );
    }
}
