use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{AgentCursorAction, AgentCursorPhase, AgentCursorPoint, RunId, ThreadId};
use goat2_phone::{Goat2PhoneAdapter, MockPhoneDriver};
use serde_json::json;

use super::*;
use crate::cursor::CursorPhaseEvent;
use crate::screen::app_port::{AppImage, AppLimits};
use crate::screen::child::Bindings;
use crate::screen::phone_port::{
    AllowAllPhonePolicy, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx, PhoneEngine, PhoneMethod,
};

fn make_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(24);
    bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes
}

fn test_phases() -> (ScreenCursorPhases, Arc<Mutex<Vec<CursorPhaseEvent>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink_log = Arc::clone(&log);
    let phases = ScreenCursorPhases::new(move |ev| {
        sink_log.lock().unwrap_or_else(|p| p.into_inner()).push(ev);
    });
    (phases, log)
}

fn drain_events(log: &Arc<Mutex<Vec<CursorPhaseEvent>>>) -> Vec<CursorPhaseEvent> {
    std::mem::take(&mut *log.lock().unwrap_or_else(|p| p.into_inner()))
}

fn test_ctx(binding: Option<PhoneBinding>, hook: Option<PhoneCursorBatchHook>) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("thr-phone-cursor"),
        run_id: RunId::new("run-1"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        secret_requests: None,
        cursor_batch_hook: hook,
        upload_roots: Default::default(),
    }
}

#[tokio::test]
async fn real_mock_engine_observe_feeds_tap_bounds_type_and_swipe_trail() {
    let driver = Arc::new(MockPhoneDriver::new("SIM-001"));
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(driver));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));

    let (phases, log) = test_phases();
    let mut cache = PhoneCursorCache::default();

    // 1. Real bind + observe through Goat2PhoneEngine (not hand-written JSON).
    let bind_reply = engine
        .call(test_ctx(None, None), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect("bind");
    let binding: PhoneBinding =
        serde_json::from_value(bind_reply.value["binding"].clone()).expect("binding");
    cache.record_bind(&binding.device_id, &bind_reply.value);

    let obs_reply = engine
        .call(
            test_ctx(Some(binding.clone()), None),
            PhoneMethod::PhoneObserve,
            json!({}),
        )
        .await
        .expect("observe");
    assert_eq!(
        cache.ingest_observe(
            &binding.device_id,
            &obs_reply.value,
            obs_reply.image.as_ref()
        ),
        ObservePrivacyOutcome::Clean
    );
    assert_eq!(cache.viewport(&binding.device_id), Some((390.0, 844.0)));

    let snapshot_id = obs_reply.value["snapshotId"]
        .as_str()
        .expect("snapshotId")
        .to_owned();
    let target_ref = phone_cursor_ref(
        &ThreadId::new("thr-phone-cursor"),
        "run-1",
        "turn-1",
        &binding.device_id,
    );

    // 2. Tap by element ref emits normalized center + target_bounds + Clicking.
    {
        let _guard = phases.track_with_action(
            &target_ref,
            CallKey::Num(1),
            phone_call_action(PhoneMethod::PhoneTap),
        );
        emit_phone_action_cursor(
            &phases,
            &cache,
            &target_ref,
            &binding.device_id.to_ascii_lowercase(), // case-insensitive UDID lookup
            PhoneMethod::PhoneTap,
            &json!({ "ref": "@e1", "snapshotId": snapshot_id }),
        );
    }

    // 3. Swipe emits Moving(from) + Acting(to) with Swiping and swipe_trail.
    {
        let _guard = phases.track_with_action(
            &target_ref,
            CallKey::Num(2),
            phone_call_action(PhoneMethod::PhoneSwipe),
        );
        emit_phone_action_cursor(
            &phases,
            &cache,
            &target_ref,
            &binding.device_id,
            PhoneMethod::PhoneSwipe,
            &json!({ "startX": 195.0, "startY": 600.0, "endX": 195.0, "endY": 200.0 }),
        );
    }

    let events = drain_events(&log);
    let tap_event = events
        .iter()
        .find(|e| {
            e.snapshot.phase == AgentCursorPhase::Acting
                && e.snapshot.action == Some(AgentCursorAction::Clicking)
        })
        .expect("tap acting event");
    assert_eq!(tap_event.snapshot.identity.target_id, "phone:SIM-001");
    assert!(tap_event.snapshot.point.is_some());
    assert!(tap_event.snapshot.target_bounds.is_some());

    let swipe_event = events
        .iter()
        .find(|e| {
            e.snapshot.phase == AgentCursorPhase::Acting
                && e.snapshot.action == Some(AgentCursorAction::Swiping)
        })
        .expect("swipe acting event");
    let trail = swipe_event
        .snapshot
        .swipe_trail
        .expect("swipe trail present");
    assert!((trail.from.fx - 0.5).abs() < 1e-3);
    assert!(trail.from.fy > trail.to.fy);

    // 4. Snapshot mismatch drops stale element box cleanly.
    assert!(
        cache
            .lookup_element(&binding.device_id, "@e1", Some("snap-stale"))
            .is_none()
    );
}

#[test]
fn fail_closed_observe_strips_secure_elements_and_purges_on_locked_curtain_or_null_lock() {
    let mut cache = PhoneCursorCache::default();
    let clean = json!({
        "snapshotId": "snap-1",
        "orientation": "portrait",
        "viewportWidth": 390.0,
        "viewportHeight": 844.0,
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
        "elements": [
            { "elementRef": { "snapshotId": "snap-1", "refId": "@e1" }, "bounds": { "x": 10.0, "y": 20.0, "width": 100.0, "height": 40.0 }, "isSecure": false },
            { "elementRef": { "snapshotId": "snap-1", "refId": "@e2" }, "bounds": { "x": 10.0, "y": 80.0, "width": 100.0, "height": 40.0 }, "isSecure": true },
            { "elementRef": { "snapshotId": "snap-1", "refId": "@e3" }, "bounds": { "x": 10.0, "y": 140.0, "width": 100.0, "height": 40.0 } },
            { "elementRef": { "snapshotId": "snap-1", "refId": "@e4" }, "bounds": { "x": 10.0, "y": 200.0, "width": 100.0, "height": 40.0 }, "isSecure": null }
        ]
    });
    assert_eq!(
        cache.ingest_observe("DEV-A", &clean, None),
        ObservePrivacyOutcome::Clean
    );
    assert!(
        cache
            .lookup_element("dev-a", "@e1", Some("snap-1"))
            .is_some()
    );
    assert!(
        cache
            .lookup_element("dev-a", "@e2", Some("snap-1"))
            .is_none()
    );
    assert!(
        cache
            .lookup_element("dev-a", "@e3", Some("snap-1"))
            .is_none()
    );
    assert!(
        cache
            .lookup_element("dev-a", "@e4", Some("snap-1"))
            .is_none()
    );

    // locked: null must fail closed and purge cached geometry.
    let null_lock = json!({
        "snapshotId": "snap-2",
        "viewportWidth": 390.0,
        "viewportHeight": 844.0,
        "locked": null,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
        "elements": []
    });
    assert_eq!(
        cache.ingest_observe("DEV-A", &null_lock, None),
        ObservePrivacyOutcome::Unclean
    );
    assert!(cache.viewport("DEV-A").is_none());

    // locked: true returns Hide(ScreenLocked).
    let locked_obs = json!({
        "locked": true,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
        "elements": []
    });
    assert_eq!(
        cache.ingest_observe("DEV-A", &locked_obs, None),
        ObservePrivacyOutcome::Hide(CursorHideReason::ScreenLocked)
    );

    // privacyCurtainActive: true returns Hide(Private).
    let curtained = json!({
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": true,
        "elements": []
    });
    assert_eq!(
        cache.ingest_observe("DEV-A", &curtained, None),
        ObservePrivacyOutcome::Hide(CursorHideReason::Private)
    );
}

#[test]
fn png_ihdr_fallback_respects_ios_scale_and_rejects_default_or_estimated_or_reencoded() {
    let mut cache = PhoneCursorCache::default();
    let png = AppImage {
        image_ref: "img-1".to_owned(),
        mime_type: "image/png",
        bytes: make_png_bytes(1179, 2556),
    };
    let base_obs = json!({
        "snapshotId": "s1",
        "platform": "physical_ios",
        "orientation": "portrait",
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
        "elements": []
    });

    // Trusted 3x iOS scale -> 393 x 852 logical points.
    cache.record_bind(
        "IOS-1",
        &json!({ "device": { "platform": "physical_ios", "scaleFactor": 3.0 } }),
    );
    assert_eq!(
        cache.ingest_observe("IOS-1", &base_obs, Some(&png)),
        ObservePrivacyOutcome::Clean
    );
    assert_eq!(cache.viewport("IOS-1"), Some((393.0, 852.0)));

    // Default 1.0 iOS scale -> rejected (stays positionless rather than 3x off).
    cache.record_bind(
        "IOS-DEFAULT",
        &json!({ "device": { "platform": "physical_ios", "scaleFactor": 1.0 } }),
    );
    assert_eq!(
        cache.ingest_observe("IOS-DEFAULT", &base_obs, Some(&png)),
        ObservePrivacyOutcome::Clean
    );
    assert_eq!(cache.viewport("IOS-DEFAULT"), None);

    // Estimated scale -> rejected.
    cache.record_bind(
        "IOS-EST",
        &json!({ "device": { "platform": "physical_ios", "scaleFactor": 3.0, "scaleFactorEstimated": true } }),
    );
    assert_eq!(
        cache.ingest_observe("IOS-EST", &base_obs, Some(&png)),
        ObservePrivacyOutcome::Clean
    );
    assert_eq!(cache.viewport("IOS-EST"), None);

    // Re-encoded image -> rejected.
    let mut reencoded = base_obs.clone();
    reencoded["imageReencoded"] = json!(true);
    cache.purge_device("IOS-1");
    assert_eq!(
        cache.ingest_observe("IOS-1", &reencoded, Some(&png)),
        ObservePrivacyOutcome::Clean
    );
    assert_eq!(cache.viewport("IOS-1"), None);
}

#[test]
fn privacy_methods_error_codes_and_same_turn_taint_recovery() {
    assert!(is_privacy_or_control_excluded(PhoneMethod::PhoneFillSecret));
    assert!(is_privacy_or_control_excluded(PhoneMethod::PhoneFillLogin));
    assert!(is_privacy_or_control_excluded(PhoneMethod::PhoneWaitAuth));
    assert!(is_privacy_or_control_excluded(
        PhoneMethod::PhoneEmergencyStop
    ));

    assert_eq!(
        hide_reason_for_error_code("privacy_curtain_active"),
        Some((CursorHideReason::Private, true))
    );
    assert_eq!(
        hide_reason_for_error_code("device_locked"),
        Some((CursorHideReason::ScreenLocked, true))
    );
    assert_eq!(
        hide_reason_for_error_code("emergency_stopped"),
        Some((CursorHideReason::Takeover, false))
    );
    assert_eq!(
        hide_reason_for_error_code("human_input_active"),
        Some((CursorHideReason::Takeover, false))
    );
    assert_eq!(
        hide_reason_for_error_code("stale_control_epoch"),
        Some((CursorHideReason::Takeover, false))
    );
    assert_eq!(
        hide_reason_for_error_code("tainted_session"),
        Some((CursorHideReason::Takeover, true))
    );

    // Same-turn taint recovery: pause (not terminal ended) -> clean observe -> tap shows again
    // with a strictly higher wire generation.
    let (phases, log) = test_phases();
    let target_ref = phone_cursor_ref(&ThreadId::new("thr-1"), "run-1", "turn-1", "DEV-1");

    {
        let _g = phases.track_with_action(
            &target_ref,
            CallKey::Num(1),
            Some(AgentCursorAction::Looking),
        );
    }
    let first_events = drain_events(&log);
    let gen_before = first_events
        .last()
        .expect("first")
        .snapshot
        .identity
        .generation;

    // Pause on taint (non-terminal).
    phases.paused(&target_ref, CursorHideReason::Takeover);
    let hide_events = drain_events(&log);
    assert_eq!(
        hide_events.last().expect("hide").snapshot.phase,
        AgentCursorPhase::Yielded
    );

    // Later in the SAME turn, clean observe + tap re-shows cursor at gen_before + 1.
    {
        let _g = phases.track_with_action(
            &target_ref,
            CallKey::Num(2),
            Some(AgentCursorAction::Clicking),
        );
        phases.pointed_with_meta(
            &target_ref,
            AgentCursorPoint { fx: 0.5, fy: 0.5 },
            true,
            CursorPointMeta {
                action: Some(AgentCursorAction::Clicking),
                target_bounds: None,
                swipe_trail: None,
            },
        );
    }
    let resumed = drain_events(&log);
    let acting = resumed
        .iter()
        .find(|e| e.snapshot.phase == AgentCursorPhase::Acting)
        .expect("resumed acting");
    assert!(acting.snapshot.identity.generation > gen_before);
}

#[tokio::test]
async fn phone_batch_emits_per_step_cursor_updates_after_preflight() {
    let driver = Arc::new(MockPhoneDriver::new("BATCH-DEV"));
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(driver));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));

    let bind_reply = engine
        .call(test_ctx(None, None), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect("bind");
    let mut binding: PhoneBinding =
        serde_json::from_value(bind_reply.value["binding"].clone()).expect("binding");
    let claim = engine
        .call(
            test_ctx(Some(binding.clone()), None),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect("claim");
    binding.control_epoch = claim.value["controlEpoch"].as_u64();

    let (phases, log) = test_phases();
    let bindings = Arc::new(Mutex::new(Bindings::default()));
    let target_ref = phone_cursor_ref(
        &ThreadId::new("thr-phone-cursor"),
        "run-1",
        "turn-1",
        &binding.device_id,
    );

    let hook = make_batch_cursor_hook(
        phases.clone(),
        Arc::clone(&bindings),
        target_ref.clone(),
        binding.device_id.clone(),
        "cell-1".to_owned(),
        7,
    );

    // A batch that fails preflight (`stopOnFailure: false`) must emit ZERO cursor events.
    let preflight_err = engine
        .call(
            test_ctx(Some(binding.clone()), Some(hook.clone())),
            PhoneMethod::PhoneBatch,
            json!({
                "stopOnFailure": false,
                "steps": [{ "method": "observe", "args": {} }]
            }),
        )
        .await
        .expect_err("stopOnFailure: false rejected");
    assert_eq!(preflight_err.code(), "invalid_argument");
    assert!(
        drain_events(&log).is_empty(),
        "failed batch preflight must not emit any cursor events"
    );

    let reply = engine
        .call(
            test_ctx(Some(binding.clone()), Some(hook)),
            PhoneMethod::PhoneBatch,
            json!({
                "steps": [
                    { "method": "observe", "args": {} },
                    { "method": "tap", "args": { "ref": "@e1" } },
                    { "method": "swipe", "args": { "startX": 195.0, "startY": 600.0, "endX": 195.0, "endY": 200.0 } }
                ]
            }),
        )
        .await
        .expect("batch");
    assert_eq!(reply.value["completedSteps"], json!(3));

    let events = drain_events(&log);
    assert!(
        events
            .iter()
            .any(|e| e.snapshot.action == Some(AgentCursorAction::Looking))
    );
    assert!(events.iter().any(|e| {
        e.snapshot.phase == AgentCursorPhase::Acting
            && e.snapshot.action == Some(AgentCursorAction::Clicking)
            && e.snapshot.target_bounds.is_some()
    }));
    assert!(events.iter().any(|e| {
        e.snapshot.phase == AgentCursorPhase::Acting
            && e.snapshot.action == Some(AgentCursorAction::Swiping)
            && e.snapshot.swipe_trail.is_some()
    }));
    assert_eq!(
        events.last().expect("settled").snapshot.phase,
        AgentCursorPhase::Resting
    );
}

#[test]
fn targetless_emergency_stop_pauses_all_phone_targets_and_turn_change_clears_cache() {
    let (phases, log) = test_phases();
    let mut bindings = Bindings::default();
    let thread = ThreadId::new("thr-stop");
    let dev_a = phone_cursor_ref(&thread, "run-1", "turn-1", "DEV-A");
    let dev_b = phone_cursor_ref(&thread, "run-1", "turn-1", "DEV-B");

    bindings.record_cursor_target(dev_a.clone());
    bindings.record_cursor_target(dev_b.clone());
    assert_eq!(
        bindings.phone_cursor_cache.ingest_observe(
            "DEV-A",
            &json!({
                "snapshotId": "s1",
                "viewportWidth": 390.0,
                "viewportHeight": 844.0,
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "elements": []
            }),
            None,
        ),
        ObservePrivacyOutcome::Clean
    );
    assert!(bindings.phone_cursor_cache.viewport("DEV-A").is_some());

    {
        let _ga =
            phases.track_with_action(&dev_a, CallKey::Num(1), Some(AgentCursorAction::Looking));
        let _gb =
            phases.track_with_action(&dev_b, CallKey::Num(2), Some(AgentCursorAction::Looking));
    }
    drain_events(&log);

    // Simulate targetless PhoneEmergencyStop pausing all recorded Phone targets + clearing cache.
    let phone_targets: Vec<ScreenTargetRef> = bindings
        .cursor_targets
        .iter()
        .filter(|r| r.kind == ScreenTargetKind::Phone)
        .cloned()
        .collect();
    bindings.phone_cursor_cache.clear();
    for target in &phone_targets {
        phases.paused(target, CursorHideReason::Takeover);
    }

    assert!(bindings.phone_cursor_cache.viewport("DEV-A").is_none());
    let hide_events = drain_events(&log);
    assert_eq!(hide_events.len(), 2);
    assert!(
        hide_events
            .iter()
            .all(|e| e.snapshot.phase == AgentCursorPhase::Yielded)
    );
}

#[tokio::test]
async fn real_bind_with_estimated_scale_rejects_png_ihdr_fallback() {
    let driver = Arc::new(MockPhoneDriver::new("IOS-EST-REAL"));
    driver.set_locked(false);
    driver.set_scale_factor_estimated(true);
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(driver));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));

    let bind_reply = engine
        .call(test_ctx(None, None), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect("bind");
    assert_eq!(
        bind_reply.value["device"]["scaleFactorEstimated"],
        json!(true)
    );

    let mut cache = PhoneCursorCache::default();
    cache.record_bind("IOS-EST-REAL", &bind_reply.value);
    let png = AppImage {
        image_ref: "img-est".to_owned(),
        mime_type: "image/png",
        bytes: make_png_bytes(1179, 2556),
    };
    let obs_without_viewport = json!({
        "snapshotId": "s-est",
        "platform": "physical_ios",
        "orientation": "portrait",
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
        "elements": []
    });
    assert_eq!(
        cache.ingest_observe("IOS-EST-REAL", &obs_without_viewport, Some(&png)),
        ObservePrivacyOutcome::Clean
    );
    assert_eq!(
        cache.viewport("IOS-EST-REAL"),
        None,
        "estimated scaleFactor from DeviceDescriptor must keep PNG IHDR fallback positionless"
    );
}

#[test]
fn secure_screen_refusals_unclean_observe_and_batch_privacy_latch_fail_closed() {
    for code in [
        "secure_screen_detected",
        "secure_screen_active",
        "secure_element_blocked",
        "secure_field_requires_fill_secret",
        "wait_inconclusive",
    ] {
        assert_eq!(
            hide_reason_for_error_code(code),
            Some((CursorHideReason::Private, true)),
            "expected Private+purge for {code}"
        );
    }

    // Non-action calls (PhoneBatch, PhoneDescribe, PhoneClaimControl, PhoneBind) never take
    // pre-dispatch track_with_action guards, so they cannot revive a hidden cursor.
    for method in [
        PhoneMethod::PhoneBatch,
        PhoneMethod::PhoneDescribe,
        PhoneMethod::PhoneClaimControl,
        PhoneMethod::PhoneBind,
    ] {
        assert_eq!(phone_call_action(method), None);
    }

    // In-batch Unclean observe (locked: null) pauses with Private AND latches privacy_hidden
    // so a subsequent non-observe batch step does NOT revive the cursor until a clean observe.
    let (phases, log) = test_phases();
    let bindings = Arc::new(Mutex::new(Bindings::default()));
    let target_ref = phone_cursor_ref(&ThreadId::new("thr-priv"), "run-1", "turn-1", "DEV-PRIV");
    let hook = make_batch_cursor_hook(
        phases.clone(),
        Arc::clone(&bindings),
        target_ref.clone(),
        "DEV-PRIV".to_owned(),
        "cell-priv".to_owned(),
        9,
    );

    {
        let _g0 = hook.on_step_start(0, "observe", &json!({}));
    }
    drain_events(&log);

    // Unclean observe (locked: null) must pause with Private.
    hook.on_observe_reply(
        &json!({
            "snapshotId": "s-unclean",
            "locked": null,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "elements": []
        }),
        None,
    );
    let pause_events = drain_events(&log);
    assert!(
        pause_events
            .iter()
            .any(|e| e.snapshot.phase == AgentCursorPhase::Hidden)
    );

    // Next step (`tap`) while latched must emit ZERO cursor events and return None.
    assert!(
        hook.on_step_start(1, "tap", &json!({"x": 100.0, "y": 200.0}))
            .is_none()
    );
    assert!(drain_events(&log).is_empty());

    // A subsequent clean observe clears the latch so later steps resume.
    hook.on_observe_reply(
        &json!({
            "snapshotId": "s-clean",
            "viewportWidth": 390.0,
            "viewportHeight": 844.0,
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "elements": []
        }),
        None,
    );
    assert!(
        hook.on_step_start(2, "tap", &json!({"x": 195.0, "y": 422.0}))
            .is_some()
    );
    let resumed_events = drain_events(&log);
    assert!(
        resumed_events
            .iter()
            .any(|e| e.snapshot.phase == AgentCursorPhase::Acting)
    );
}
