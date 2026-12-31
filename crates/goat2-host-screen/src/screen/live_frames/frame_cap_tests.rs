use super::tests::{FakeBrowserPort, frame, next, sample_tab, valid_jpeg_b64, watch};
use super::*;
use serde_json::json;

#[test]
fn accepts_hd_1920_live_frame_when_target_negotiated_hd() {
    let event = validate_live_frame_value(
        &json!({
            "mimeType": "image/jpeg",
            "base64": valid_jpeg_b64(),
            "width": 1920,
            "height": 1080,
            "viewportWidth": 1440,
            "viewportHeight": 810,
            "capturedAt": 12345
        }),
        1,
        5,
        1920,
    );
    assert!(matches!(
        event,
        Some(PreviewFrameEvent::Frame {
            width: 1920,
            height: 1080,
            ..
        })
    ));

    // Rejects width above HD_BROWSER_MAX_WIDTH (1920) fail-closed even if target asked higher.
    assert!(
        validate_live_frame_value(
            &json!({
                "mimeType": "image/jpeg",
                "base64": valid_jpeg_b64(),
                "width": HD_BROWSER_MAX_WIDTH + 1,
                "height": 1080,
                "capturedAt": 12345
            }),
            2,
            5,
            HD_BROWSER_MAX_WIDTH + 100,
        )
        .is_none()
    );
}

#[test]
fn browser_viewer_ask_preserves_legacy_960px_default_when_frame_cap_omitted() {
    let default_ask = BrowserViewerAsk::clamped(None, None);
    assert_eq!(default_ask.max_width, DEFAULT_BROWSER_MAX_WIDTH);
    assert_eq!(default_ask.frame_interval_ms, DEFAULT_BROWSER_INTERVAL_MS);
    assert_eq!(default_ask.max_bytes, limits::PREVIEW_FRAME_MAX_BYTES);

    let legacy_high = BrowserViewerAsk::clamped(Some(1920), Some(100));
    assert_eq!(legacy_high.max_width, LEGACY_BROWSER_MAX_WIDTH);
    assert_eq!(legacy_high.frame_interval_ms, MIN_BROWSER_INTERVAL_MS);

    let none_cap = BrowserViewerAsk::clamped_with_frame_cap(Some(1920), Some(125), None);
    assert_eq!(none_cap, BrowserViewerAsk::clamped(Some(1920), Some(125)));
}

#[test]
fn browser_viewer_ask_negotiates_dpr_hd_strictly_bounded_by_byte_and_fps_budgets() {
    // 2x Retina with 960 CSS px -> 1920px, interval floored to 167ms (6 fps) for bandwidth safety.
    let retina = BrowserViewerAsk::clamped_with_frame_cap(
        None,
        Some(100),
        Some(BrowserFrameCap {
            css_width: Some(960),
            dpr: 2.0,
            max_bytes: Some(limits::PREVIEW_FRAME_MAX_BYTES),
            max_fps: Some(6),
        }),
    );
    assert_eq!(retina.max_width, HD_BROWSER_MAX_WIDTH);
    assert_eq!(retina.frame_interval_ms, HD_FULL_MIN_INTERVAL_MS);
    assert_eq!(retina.max_bytes, limits::PREVIEW_FRAME_MAX_BYTES);

    // 1.5x DPR -> 1440px, interval floored to 125ms (8 fps).
    let mid = BrowserViewerAsk::clamped_with_frame_cap(
        None,
        Some(100),
        Some(BrowserFrameCap {
            css_width: Some(960),
            dpr: 1.5,
            max_bytes: Some(limits::PREVIEW_FRAME_MAX_BYTES),
            max_fps: Some(8),
        }),
    );
    assert_eq!(mid.max_width, HD_BROWSER_MID_WIDTH);
    assert_eq!(mid.frame_interval_ms, HD_MID_MIN_INTERVAL_MS);

    // Constrained byte budget (<128 KiB) clamps width back to 960px.
    let low_bytes = BrowserViewerAsk::clamped_with_frame_cap(
        None,
        Some(100),
        Some(BrowserFrameCap {
            css_width: Some(960),
            dpr: 2.0,
            max_bytes: Some(96 * 1024),
            max_fps: Some(6),
        }),
    );
    assert_eq!(low_bytes.max_width, LEGACY_BROWSER_MAX_WIDTH);
    assert_eq!(low_bytes.max_bytes, 96 * 1024);
    assert_eq!(low_bytes.frame_interval_ms, 167);

    // High FPS cap (10 fps) clamps width to 960px.
    let high_fps = BrowserViewerAsk::clamped_with_frame_cap(
        None,
        Some(100),
        Some(BrowserFrameCap {
            css_width: Some(960),
            dpr: 2.0,
            max_bytes: Some(limits::PREVIEW_FRAME_MAX_BYTES),
            max_fps: Some(10),
        }),
    );
    assert_eq!(high_fps.max_width, LEGACY_BROWSER_MAX_WIDTH);
    assert_eq!(high_fps.frame_interval_ms, 125);

    // Explicit max_width without css_width acts as a physical ceiling and is NEVER multiplied by dpr.
    let explicit_ceiling = BrowserViewerAsk::clamped_with_frame_cap(
        Some(800),
        Some(125),
        Some(BrowserFrameCap {
            css_width: None,
            dpr: 2.0,
            max_bytes: None,
            max_fps: None,
        }),
    );
    assert_eq!(explicit_ceiling.max_width, 800);

    // Non-finite or sub-1 DPR safely sanitizes to 1.0.
    assert_eq!(sanitize_dpr(f32::NAN), 1.0);
    assert_eq!(sanitize_dpr(f32::INFINITY), 1.0);
    assert_eq!(sanitize_dpr(0.25), 1.0);
    assert_eq!(sanitize_dpr(5.0), 3.0);
}

#[test]
fn validates_per_viewer_custom_byte_budget_fail_closed() {
    let mut payload = vec![0xAAu8; 64 * 1024 + 1];
    payload[0] = 0xFF;
    payload[1] = 0xD8;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&payload);
    let val = json!({
        "mimeType": "image/jpeg",
        "base64": b64,
        "width": 720,
        "height": 450,
        "capturedAt": 1
    });
    assert!(worker::validate_live_frame_value_with_budget(&val, 1, 0, 960, 64 * 1024).is_none());
    assert!(worker::validate_live_frame_value_with_budget(&val, 1, 0, 960, 96 * 1024).is_some());
}

#[tokio::test]
async fn multi_viewer_tight_max_bytes_does_not_poison_healthy_coviewer() {
    let mut jpeg = vec![0xAAu8; 100 * 1024];
    jpeg[0] = 0xFF;
    jpeg[1] = 0xD8;
    let jpeg = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    let port = FakeBrowserPort::new(Some(sample_tab()), move |_| frame(jpeg.clone(), 960, 540));
    let hub = BrowserLiveFramesHub::new(port);
    let ask = |max_bytes: usize| {
        let cap = BrowserFrameCap {
            css_width: None,
            dpr: 1.0,
            max_bytes: Some(max_bytes),
            max_fps: None,
        };
        BrowserViewerAsk::clamped_with_frame_cap(Some(960), Some(100), Some(cap))
    };
    let mut rx_full = hub.subscribe(watch("t-shared", ask(256 * 1024)));
    let mut rx_tight = hub.subscribe(watch("t-shared", ask(64 * 1024)));
    let (event, ..) = next(&mut rx_full).await;
    assert!(
        matches!(event, PreviewFrameEvent::Frame { width: 960, .. }),
        "a viewer within its budget keeps its frame, got {event:?}"
    );
    let (event, ..) = next(&mut rx_tight).await;
    let failed = PreviewFrameNoPicture::CaptureFailed;
    assert_eq!(event, PreviewFrameEvent::Unavailable { reason: failed });
}

#[tokio::test]
async fn viewers_of_one_tab_each_get_at_most_the_width_they_asked_for() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let kept = requests.clone();
    // Answers with a frame as wide as it was asked for.
    let port = FakeBrowserPort::new(Some(sample_tab()), move |request| {
        let wire = serde_json::to_value(request).unwrap();
        let asked = wire.pointer("/frameCap/maxWidth").or(wire.get("maxWidth"));
        let width = asked.and_then(serde_json::Value::as_u64).unwrap() as u32;
        kept.lock().unwrap().push(wire);
        frame(valid_jpeg_b64(), width, 600)
    });
    let hub = BrowserLiveFramesHub::new(port);
    let watch = |max_width: u32, frame_cap: Option<PreviewFrameCap>| {
        watch(
            "t-1",
            BrowserViewerAsk::negotiated(Some(max_width), Some(100), frame_cap),
        )
    };
    let cap = PreviewFrameCap {
        dpr: PreviewFrameDpr::new(2.0),
        max_bytes: Some(200 * 1024),
        ..PreviewFrameCap::default()
    };
    let mut plain = hub.subscribe(watch(1920, None));
    let mut hd = hub.subscribe(watch(1920, Some(cap)));
    let mut mid = hub.subscribe(watch(1440, Some(cap)));
    for (viewer, expected) in [(&mut plain, 960), (&mut hd, 1920), (&mut mid, 1440)] {
        let (event, ..) = next(viewer).await;
        let PreviewFrameEvent::Frame {
            width,
            viewport_width,
            ..
        } = event
        else {
            panic!("no frame: {event:?}");
        };
        assert_eq!((width, viewport_width), (expected, Some(960)));
    }
    let requests = requests.lock().unwrap().clone();
    let plain = requests.iter().find(|r| r.get("frameCap").is_none());
    assert_eq!(plain.unwrap()["maxWidth"], 960);
    // A width above 960 travels only inside the cap: a desktop before it would refuse the request.
    let hd_cap = json!({"maxWidth": 1920, "dpr": 2.0, "maxBytes": 200 * 1024});
    let hd = requests.iter().find(|r| r["frameCap"] == hd_cap);
    assert!(hd.expect("an HD request").get("maxWidth").is_none());
}

#[test]
fn a_wire_frame_cap_is_clamped_to_the_same_limits() {
    let cap = PreviewFrameCap {
        css_width: Some(700),
        dpr: PreviewFrameDpr::new(2.0),
        ..PreviewFrameCap::default()
    };
    let width = |max_width, cap| BrowserViewerAsk::negotiated(max_width, None, cap).max_width;
    assert_eq!(width(Some(1920), Some(cap)), 1400);
    assert_eq!(width(Some(1200), Some(cap)), 1200);
    let lower = PreviewFrameCap {
        max_width: Some(800),
        ..cap
    };
    assert_eq!(width(Some(1920), Some(lower)), 800);
    let huge = PreviewFrameCap {
        css_width: Some(u32::MAX),
        max_width: Some(u32::MAX),
        ..cap
    };
    assert_eq!(width(None, Some(huge)), HD_BROWSER_MAX_WIDTH);
    let small_bytes = PreviewFrameCap {
        max_bytes: Some(1),
        ..cap
    };
    assert_eq!(width(None, Some(small_bytes)), LEGACY_BROWSER_MAX_WIDTH);
    assert_eq!(
        BrowserViewerAsk::negotiated(Some(1920), Some(125), None),
        BrowserViewerAsk::clamped(Some(1920), Some(125))
    );
}
