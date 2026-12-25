use std::sync::Arc;

use base64::Engine as _;
use goat2_contracts::{RunId, ThreadId};
use goat2_phone::{CurtainSnapshot, Goat2PhoneAdapter};
use serde_json::json;

use super::super::*;
use crate::screen::phone_port::observe_image::extract_screen_context;

fn make_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba([24, 140, 220, 255]));
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(
        encoder,
        img.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    out
}

fn observe_reply_with_png(
    width: u32,
    height: u32,
    orientation: &str,
    fg_bundle: &str,
    active_window: &str,
) -> PhoneReply {
    let b64 = base64::engine::general_purpose::STANDARD.encode(make_png_bytes(width, height));
    PhoneReply {
        value: json!({
            "snapshotId": "snap-ctx-1",
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "hasPasswordField": false,
            "foregroundBundle": fg_bundle,
            "activeWindow": active_window,
            "orientation": orientation,
            "screenWidthPx": width,
            "screenHeightPx": height,
            "elements": [],
            "screenshotBase64": b64,
        }),
        effect: Effect::NotSent,
        image: None,
    }
}

#[test]
fn screen_context_consistency_rejects_180_rotation_dimensions_app_and_window_switches() {
    let clear = CurtainSnapshot {
        active: false,
        epoch: goat2_phone::CurtainEpoch {
            device_epoch: 1,
            ..Default::default()
        },
    };

    // Baseline consistent capture succeeds.
    let pre = ScreenContext {
        width_px: Some(32),
        height_px: Some(64),
        orientation: Some(ScreenOrientation::Portrait),
        foreground_bundle: Some("com.example.shop".into()),
        active_window: Some("ShopMainActivity".into()),
    };
    let mut ok_reply =
        observe_reply_with_png(32, 64, "portrait", "com.example.shop", "ShopMainActivity");
    observe_image::attach_observe_image_with_context(
        &mut ok_reply,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&pre),
    )
    .unwrap();
    assert!(ok_reply.image.is_some());
    assert!(ok_reply.value.get("contextMismatch").is_none());

    // 1. 180-degree portrait flip (identical 32x64 dimensions!) must withhold image.
    let mut rot180_p = observe_reply_with_png(
        32,
        64,
        "portrait_upside_down",
        "com.example.shop",
        "ShopMainActivity",
    );
    observe_image::attach_observe_image_with_context(
        &mut rot180_p,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&pre),
    )
    .unwrap();
    assert!(rot180_p.image.is_none());
    assert_eq!(rot180_p.value["contextMismatch"], json!(true));
    assert_eq!(
        rot180_p.value["contextMismatchReason"],
        json!("rotation_180_detected")
    );

    // 2. 180-degree landscape flip (identical 64x32 dimensions!) must withhold image.
    let pre_land = ScreenContext {
        width_px: Some(64),
        height_px: Some(32),
        orientation: Some(ScreenOrientation::LandscapeLeft),
        foreground_bundle: Some("com.example.shop".into()),
        active_window: Some("ShopMainActivity".into()),
    };
    let mut rot180_l = observe_reply_with_png(
        64,
        32,
        "landscape_right",
        "com.example.shop",
        "ShopMainActivity",
    );
    observe_image::attach_observe_image_with_context(
        &mut rot180_l,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&pre_land),
    )
    .unwrap();
    assert!(rot180_l.image.is_none());
    assert_eq!(
        rot180_l.value["contextMismatchReason"],
        json!("rotation_180_detected")
    );

    // 3. Dimension change withholds image.
    let mut dim_change =
        observe_reply_with_png(48, 96, "portrait", "com.example.shop", "ShopMainActivity");
    observe_image::attach_observe_image_with_context(
        &mut dim_change,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&pre),
    )
    .unwrap();
    assert!(dim_change.image.is_none());
    assert_eq!(
        dim_change.value["contextMismatchReason"],
        json!("dimensions_changed")
    );

    // 4. Foreground app switch mid-capture withholds image.
    let mut app_switch = observe_reply_with_png(
        32,
        64,
        "portrait",
        "com.eg.android.AlipayGphone",
        "ShopMainActivity",
    );
    observe_image::attach_observe_image_with_context(
        &mut app_switch,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&pre),
    )
    .unwrap();
    assert!(app_switch.image.is_none());
    assert_eq!(
        app_switch.value["contextMismatchReason"],
        json!("foreground_app_changed")
    );

    // 5. Active window switch mid-capture withholds image.
    let mut win_switch =
        observe_reply_with_png(32, 64, "portrait", "com.example.shop", "PaymentAuthSheet");
    observe_image::attach_observe_image_with_context(
        &mut win_switch,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&pre),
    )
    .unwrap();
    assert!(win_switch.image.is_none());
    assert_eq!(
        win_switch.value["contextMismatchReason"],
        json!("active_window_changed")
    );

    // 6. Embedded preCaptureContext mismatch (even when caller passes None) withholds image.
    let mut embedded_mismatch = observe_reply_with_png(32, 64, "portrait", "com.example.b", "WinB");
    embedded_mismatch.value.as_object_mut().unwrap().insert(
        "preCaptureContext".into(),
        json!({
            "foregroundBundle": "com.example.a",
            "activeWindow": "WinA",
            "orientation": "portrait",
            "screenWidthPx": 32,
            "screenHeightPx": 64,
        }),
    );
    observe_image::attach_observe_image_with_context(
        &mut embedded_mismatch,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        None,
    )
    .unwrap();
    assert!(embedded_mismatch.image.is_none());
    assert_eq!(
        embedded_mismatch.value["contextMismatchReason"],
        json!("foreground_app_changed")
    );

    // 7. Decoded image dimensions contradicting declared portrait orientation withholds image.
    let mut orient_mismatch =
        observe_reply_with_png(64, 32, "portrait", "com.example.shop", "ShopMainActivity");
    observe_image::attach_observe_image_with_context(
        &mut orient_mismatch,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        None,
    )
    .unwrap();
    assert!(orient_mismatch.image.is_none());
    assert_eq!(
        orient_mismatch.value["contextMismatchReason"],
        json!("image_dimensions_mismatch")
    );
}

#[tokio::test]
async fn screenshot_cache_isolates_callers_and_evicts_on_pause_lock_curtain_and_protected_app() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    adapter.guard_toggles().set_block_sensitive_apps(true); // Tier A is opt-in (blockSensitiveApps).
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.apple.mobilesafari".to_owned()));
    let device_id = adapter.default_device_id().await.unwrap();
    let adapter = Arc::new(adapter);
    let engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));

    let caller_a = ScreenshotCallerKey::from_ids(&ThreadId::new("thread-a"), &RunId::new("run-a"));
    let caller_b = ScreenshotCallerKey::from_ids(&ThreadId::new("thread-b"), &RunId::new("run-b"));

    let call_observe = |thread: &str, run: &str| {
        let engine = Arc::clone(&engine);
        let dev = device_id.clone();
        let thread = ThreadId::new(thread);
        let run_id = RunId::new(run);
        async move {
            engine
                .call(
                    PhoneCallCtx {
                        thread,
                        run_id,
                        turn_id: "turn-1".into(),
                        cell_id: "cell-1".into(),
                        call_id: 1,
                        binding: Some(PhoneBinding {
                            device_id: dev,
                            control_epoch: None,
                            host: None,
                        }),
                        target_ref: None,
                        limits: AppLimits::default(),
                        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                        secret_requests: None,
                        cursor_batch_hook: None,
                        upload_roots: Default::default(),
                    },
                    PhoneMethod::PhoneObserve,
                    json!({ "screenshot": true }),
                )
                .await
        }
    };

    let seed_cached_screenshot =
        |caller: &ScreenshotCallerKey, obs: &PhoneReply| -> ScreenContext {
            let png = make_png_bytes(32, 64);
            let mut ctx = extract_screen_context(&obs.value, Some((32, 64)));
            if ctx.orientation.is_none() {
                ctx.orientation = Some(ScreenOrientation::Portrait);
            }
            let curtain_now = adapter.privacy_curtain().snapshot(&device_id);
            engine.screenshot_cache().put(
                caller,
                &device_id,
                CachedPhoneScreenshot {
                    image: AppImage {
                        image_ref: "img-cached-1".into(),
                        mime_type: "image/png",
                        bytes: png,
                    },
                    context: ctx.clone(),
                    snapshot_id: Some("snap-1".into()),
                    curtain_epoch: curtain_now.epoch,
                    image_dims: (32, 64),
                },
            );
            ctx
        };

    // 1. Caller A caches a verified screenshot -> visible ONLY to Caller A, never to Caller B.
    let obs_a = call_observe("thread-a", "run-a").await.unwrap();
    let ctx_a = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    let curtain = adapter.privacy_curtain().snapshot(&device_id);
    assert!(
        engine
            .screenshot_cache()
            .get(&caller_a, &device_id, &ctx_a, curtain)
            .is_some(),
        "caller A must see its own verified cached screenshot"
    );
    assert!(
        engine
            .screenshot_cache()
            .get(&caller_b, &device_id, &ctx_a, curtain)
            .is_none(),
        "caller B must never read caller A's cached screenshot"
    );

    // 2. Context mismatch (180-deg rotation or app switch) evicts immediately on get().
    let mut rotated_ctx = ctx_a.clone();
    rotated_ctx.orientation = Some(ScreenOrientation::PortraitUpsideDown);
    assert!(
        engine
            .screenshot_cache()
            .get(&caller_a, &device_id, &rotated_ctx, curtain)
            .is_none()
    );
    assert!(engine.screenshot_cache().is_empty());

    // 3. Evicts immediately on pause (`sync_device_paused`).
    let _ = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    engine.sync_device_paused(&device_id).await;
    assert!(engine.screenshot_cache().is_empty());
    engine.sync_device_resumed(&device_id).await;

    // 4. Evicts immediately on lock observation.
    let _ = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    driver.set_locked(true);
    let locked_obs = call_observe("thread-a", "run-a").await.unwrap();
    assert!(locked_obs.image.is_none());
    assert!(engine.screenshot_cache().is_empty());
    driver.set_locked(false);

    // 5. Evicts immediately on privacy curtain activation.
    let _ = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    let hold = adapter.privacy_curtain().acquire_device_hold(&device_id);
    let curtained = call_observe("thread-a", "run-a").await;
    assert!(curtained.is_err());
    assert!(engine.screenshot_cache().is_empty());
    drop(hold);

    // 6. Evicts immediately on transition into a protected Chinese banking/payment app.
    let _ = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    driver.set_foreground_bundle(Some("com.eg.android.AlipayGphone".to_owned()));
    let alipay_obs = call_observe("thread-a", "run-a").await;
    assert!(alipay_obs.is_err());
    assert!(engine.screenshot_cache().is_empty());
    driver.set_foreground_bundle(Some("com.apple.mobilesafari".to_owned()));

    // 7. Evicts immediately on foreground app switch to another non-protected app.
    let _ = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    driver.set_foreground_bundle(Some("com.example.notes".to_owned()));
    let _ = call_observe("thread-a", "run-a").await.unwrap();
    assert!(engine.screenshot_cache().is_empty());
    driver.set_foreground_bundle(Some("com.apple.mobilesafari".to_owned()));

    // 8. Evicts immediately on emergency stop.
    let _ = seed_cached_screenshot(&caller_a, &obs_a);
    assert_eq!(engine.screenshot_cache().len(), 1);
    let _ = engine.emergency_stop_all().await;
    assert!(engine.screenshot_cache().is_empty());
}

#[test]
fn screen_context_detects_declared_screen_width_px_mismatch_and_malformed_pre_capture() {
    let clear = CurtainSnapshot {
        active: false,
        epoch: goat2_phone::CurtainEpoch {
            device_epoch: 1,
            ..Default::default()
        },
    };

    // 1. Declared screenWidthPx/screenHeightPx (390x844) contradicting decoded 32x64 PNG must withhold.
    let mut dim_conflict =
        observe_reply_with_png(32, 64, "portrait", "com.example.shop", "ShopMain");
    dim_conflict
        .value
        .as_object_mut()
        .unwrap()
        .insert("screenWidthPx".into(), json!(390));
    dim_conflict
        .value
        .as_object_mut()
        .unwrap()
        .insert("screenHeightPx".into(), json!(844));
    observe_image::attach_observe_image_with_context(
        &mut dim_conflict,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        None,
    )
    .unwrap();
    assert!(dim_conflict.image.is_none());
    assert_eq!(
        dim_conflict.value["contextMismatchReason"],
        json!("image_dimensions_mismatch")
    );

    // 2. Malformed non-null preCaptureContext (string / empty object) must fail closed.
    for bad in [json!("not-an-object"), json!({}), json!(123)] {
        let mut malformed =
            observe_reply_with_png(32, 64, "portrait", "com.example.shop", "ShopMain");
        malformed
            .value
            .as_object_mut()
            .unwrap()
            .insert("preCaptureContext".into(), bad);
        observe_image::attach_observe_image_with_context(
            &mut malformed,
            true,
            clear,
            clear,
            2 * 1024 * 1024,
            None,
        )
        .unwrap();
        assert!(malformed.image.is_none());
        assert_eq!(malformed.value["contextMismatch"], json!(true));
        assert_eq!(
            malformed.value["contextMismatchReason"],
            json!("malformed_pre_capture_context")
        );
    }

    // 3. Matching preCaptureContext with screenWidthPx/screenHeightPx passes cleanly.
    let mut matched = observe_reply_with_png(32, 64, "portrait", "com.example.shop", "ShopMain");
    matched.value.as_object_mut().unwrap().insert(
        "preCaptureContext".into(),
        json!({
            "foregroundBundle": "com.example.shop",
            "activeWindow": "ShopMain",
            "orientation": "portrait",
            "screenWidthPx": 32,
            "screenHeightPx": 64,
        }),
    );
    observe_image::attach_observe_image_with_context(
        &mut matched,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        None,
    )
    .unwrap();
    assert!(matched.image.is_some());
    assert!(matched.value.get("contextMismatch").is_none());

    // 4. A minimal host pre_context ({ foregroundBundle, orientation }) must NEVER shadow a
    //    driver-embedded preCaptureContext that reports an activeWindow switch or dimension change.
    let minimal_host_pre = ScreenContext {
        width_px: None,
        height_px: None,
        orientation: Some(ScreenOrientation::Portrait),
        foreground_bundle: Some("com.example.shop".into()),
        active_window: None,
    };
    let mut unshadowed =
        observe_reply_with_png(32, 64, "portrait", "com.example.shop", "PaymentAuthSheet");
    unshadowed.value.as_object_mut().unwrap().insert(
        "preCaptureContext".into(),
        json!({
            "foregroundBundle": "com.example.shop",
            "activeWindow": "ShopMainActivity",
            "orientation": "portrait",
            "screenWidthPx": 32,
            "screenHeightPx": 64,
        }),
    );
    observe_image::attach_observe_image_with_context(
        &mut unshadowed,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&minimal_host_pre),
    )
    .unwrap();
    assert!(unshadowed.image.is_none());
    assert_eq!(unshadowed.value["contextMismatch"], json!(true));
    assert_eq!(
        unshadowed.value["contextMismatchReason"],
        json!("active_window_changed")
    );
}

#[test]
fn screenshot_cache_put_if_generation_blocks_concurrent_eviction_race() {
    let cache = CallerScreenshotCache::new();
    let caller = ScreenshotCallerKey::from_ids(&ThreadId::new("t-race"), &RunId::new("r-race"));
    let device_id = "dev-race-1";
    let gen_before = cache.device_generation(device_id);

    // Simulate concurrent pause / human input / control revoke while capture was in flight.
    cache.evict_device(device_id);

    let stored = cache.put_if_generation(
        &caller,
        device_id,
        gen_before,
        CachedPhoneScreenshot {
            image: AppImage {
                image_ref: "img-stale".into(),
                mime_type: "image/png",
                bytes: make_png_bytes(32, 64),
            },
            context: ScreenContext {
                width_px: Some(32),
                height_px: Some(64),
                orientation: Some(ScreenOrientation::Portrait),
                foreground_bundle: Some("com.example.shop".into()),
                active_window: None,
            },
            snapshot_id: Some("snap-stale".into()),
            curtain_epoch: goat2_phone::CurtainEpoch::default(),
            image_dims: (32, 64),
        },
    );
    assert!(
        !stored,
        "stale capture after concurrent eviction must not be cached"
    );
    assert!(cache.is_empty());

    // Fresh generation after eviction succeeds.
    let gen_after = cache.device_generation(device_id);
    let stored_fresh = cache.put_if_generation(
        &caller,
        device_id,
        gen_after,
        CachedPhoneScreenshot {
            image: AppImage {
                image_ref: "img-fresh".into(),
                mime_type: "image/png",
                bytes: make_png_bytes(32, 64),
            },
            context: ScreenContext {
                width_px: Some(32),
                height_px: Some(64),
                orientation: Some(ScreenOrientation::Portrait),
                foreground_bundle: Some("com.example.shop".into()),
                active_window: None,
            },
            snapshot_id: Some("snap-fresh".into()),
            curtain_epoch: goat2_phone::CurtainEpoch::default(),
            image_dims: (32, 64),
        },
    );
    assert!(stored_fresh);
    assert_eq!(cache.len(), 1);
}

#[test]
fn partial_pre_capture_context_with_null_bundle_preserves_image_ref_while_real_mismatch_withholds()
{
    let clear = CurtainSnapshot {
        active: false,
        epoch: goat2_phone::CurtainEpoch {
            device_epoch: 1,
            ..Default::default()
        },
    };
    // Physical iOS probe may carry orientation without foregroundBundle (null bundle).
    // That partial pre-context must NOT spuriously trip contextMismatch and strip imageRef.
    let partial_pre = ScreenContext {
        width_px: None,
        height_px: None,
        orientation: Some(ScreenOrientation::Portrait),
        foreground_bundle: None,
        active_window: None,
    };
    let mut reply = observe_reply_with_png(32, 64, "portrait", "si.goat.goat2.native", "Main");
    observe_image::attach_observe_image_with_context(
        &mut reply,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&partial_pre),
    )
    .unwrap();
    assert!(
        reply.image.is_some(),
        "image must be preserved: {:?}",
        reply.value
    );
    assert_eq!(reply.value["imageIncluded"], json!(true));
    assert!(reply.value["imageRef"].as_str().is_some());
    assert!(reply.value.get("contextMismatch").is_none());

    // Conversely, when pre-context DID name an app and post-context lost it, fail closed.
    let known_pre = ScreenContext {
        width_px: None,
        height_px: None,
        orientation: Some(ScreenOrientation::Portrait),
        foreground_bundle: Some("si.goat.goat2.native".into()),
        active_window: None,
    };
    let mut lost_fg = observe_reply_with_png(32, 64, "portrait", "", "Main");
    observe_image::attach_observe_image_with_context(
        &mut lost_fg,
        true,
        clear,
        clear,
        2 * 1024 * 1024,
        Some(&known_pre),
    )
    .unwrap();
    assert!(lost_fg.image.is_none());
    assert_eq!(lost_fg.value["imageIncluded"], json!(false));
    assert_eq!(lost_fg.value["contextMismatch"], json!(true));
    assert_eq!(
        lost_fg.value["contextMismatchReason"],
        json!("foreground_app_changed")
    );
}

use super::observe_image::LastPhoneShot;

fn last_shot(image_ref: &str) -> LastPhoneShot {
    LastPhoneShot {
        hash: 7,
        image_ref: image_ref.into(),
        image_dims: Some((32, 64)),
        scale: None,
        taken_at: std::time::Instant::now(),
    }
}

#[test]
fn a_last_screenshot_belongs_to_one_caller_and_run_and_a_refusal_drops_it() {
    let cache = CallerScreenshotCache::new();
    let key = |thread: &str, run: &str| {
        ScreenshotCallerKey::from_ids(&ThreadId::new(thread), &RunId::new(run))
    };
    let (a, b) = (key("t-a", "r-1"), key("t-b", "r-1"));
    let named = |caller: &ScreenshotCallerKey, device: &str| {
        cache.last_shot(caller, device).map(|shot| shot.image_ref)
    };
    let note = |caller: &ScreenshotCallerKey, device: &str, name: &str| {
        cache.note_shot(
            caller,
            device,
            cache.shot_generation(device),
            last_shot(name),
        );
    };
    note(&a, "Phone-1", "img-a");
    note(&b, "phone-1", "img-b");
    note(&a, "phone-2", "img-2");
    assert_eq!(named(&a, "phone-1").as_deref(), Some("img-a"));
    assert_eq!(named(&b, "phone-1").as_deref(), Some("img-b"));

    // A masked password field drops the pictures, not what tells them apart.
    cache.evict_device_images("phone-1");
    assert!(named(&a, "phone-1").is_some());
    // A refusal or pause drops both, for every caller of that phone.
    cache.evict_device("phone-1");
    assert_eq!((named(&a, "phone-1"), named(&b, "phone-1")), (None, None));
    assert!(named(&a, "phone-2").is_some());

    // A capture that was under way when the refusal came is not remembered.
    let before = cache.shot_generation("phone-2");
    cache.evict_device("phone-2");
    cache.note_shot(&a, "phone-2", before, last_shot("img-late"));
    assert_eq!(named(&a, "phone-2"), None);
    note(&a, "phone-2", "img-3");
    let before = cache.shot_generation("phone-2");
    cache.evict_all();
    cache.note_shot(&a, "phone-2", before, last_shot("img-late"));
    assert_eq!(named(&a, "phone-2"), None);

    // The next run of the thread starts with nothing, and an old record is not used.
    note(&a, "phone-1", "img-4");
    assert_eq!(named(&key("t-a", "r-2"), "phone-1"), None);
    assert_eq!(named(&a, "phone-1"), None);
    if let Some(taken_at) =
        std::time::Instant::now().checked_sub(std::time::Duration::from_secs(601))
    {
        let mut old = last_shot("img-old");
        old.taken_at = taken_at;
        cache.note_shot(&a, "phone-1", cache.shot_generation("phone-1"), old);
        assert_eq!(named(&a, "phone-1"), None);
    }
}

#[test]
fn the_end_of_a_run_drops_its_last_screenshots_and_those_still_being_taken() {
    let cache = CallerScreenshotCache::new();
    let key = |thread: &str, run: &str| {
        ScreenshotCallerKey::from_ids(&ThreadId::new(thread), &RunId::new(run))
    };
    let (ending, other) = (key("t-a", "r-1"), key("t-b", "r-2"));
    for caller in [&ending, &other] {
        let now = cache.shot_generation("phone-1");
        cache.note_shot(caller, "phone-1", now, last_shot("img"));
    }
    let under_way = cache.shot_generation("phone-1");
    cache.forget_run("r-1");
    assert!(cache.last_shot(&ending, "phone-1").is_none());
    assert!(cache.last_shot(&other, "phone-1").is_some());
    cache.note_shot(&ending, "phone-1", under_way, last_shot("img-late"));
    assert!(cache.last_shot(&ending, "phone-1").is_none());
}

/// A caller that never comes back, like a run on another machine, leaves nothing behind.
#[tokio::test(start_paused = true)]
async fn an_old_last_screenshot_is_dropped_without_another_call() {
    let Some(taken_at) = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(601))
    else {
        return;
    };
    let cache = std::sync::Arc::new(CallerScreenshotCache::new());
    let caller = ScreenshotCallerKey::from_ids(&ThreadId::new("t"), &RunId::new("remote-phone:n"));
    let mut old = last_shot("img-old");
    old.taken_at = taken_at;
    let now = cache.shot_generation("phone-1");
    cache.note_shot(&caller, "phone-1", now, old);
    assert_eq!(cache.last_shot_count(), 1);
    cache.watch_shot_age();
    // discipline-allow: test-fixed-sleep the clock is paused, so this only moves virtual time
    tokio::time::sleep(std::time::Duration::from_secs(61)).await;
    assert_eq!(cache.last_shot_count(), 0);
}
