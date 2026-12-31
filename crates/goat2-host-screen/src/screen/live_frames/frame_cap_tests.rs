use super::tests::{FakeBrowserPort, frame, next, sample_tab, valid_jpeg_b64, watch};
use super::*;
use serde_json::json;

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
    let max = limits::PREVIEW_FRAME_MAX_BYTES;
    // (max width, interval, css width, dpr, bytes, fps) -> (width, interval, bytes, cast interval)
    for ((max_width, interval, css_width, dpr, max_bytes, max_fps), expected) in [
        // 2x Retina at 6 fps, 1.5x at 8 fps.
        (
            (None, 100, Some(960), 2.0, Some(max), Some(6)),
            (1920, 167, max, None),
        ),
        (
            (None, 100, Some(960), 1.5, Some(max), Some(8)),
            (1440, 125, max, None),
        ),
        // Few bytes or many frames bring the width back to 960 px.
        (
            (None, 100, Some(960), 2.0, Some(96 * 1024), Some(6)),
            (960, 167, 96 * 1024, None),
        ),
        (
            (None, 100, Some(960), 2.0, Some(max), Some(10)),
            (960, 125, max, None),
        ),
        // An explicit width is a physical ceiling, never multiplied by the dpr.
        (
            (Some(800), 125, None, 2.0, None, None),
            (800, 125, max, None),
        ),
        // More than 10 fps follows a cast and polls as before. A smaller byte budget always polls.
        (
            (None, 100, Some(960), 2.0, None, Some(60)),
            (1920, 167, max, Some(16)),
        ),
        (
            (None, 100, Some(960), 2.0, None, Some(u32::MAX)),
            (1920, 167, max, Some(16)),
        ),
        (
            (None, 100, Some(960), 2.0, Some(96 * 1024), Some(60)),
            (960, 100, 96 * 1024, None),
        ),
    ] {
        let cap = BrowserFrameCap {
            css_width,
            dpr,
            max_bytes,
            max_fps,
        };
        let ask = BrowserViewerAsk::clamped_with_frame_cap(max_width, Some(interval), Some(cap));
        let got = (
            ask.max_width,
            ask.frame_interval_ms,
            ask.max_bytes,
            ask.cast_interval_ms,
        );
        assert_eq!(got, expected, "{cap:?}");
    }

    // Non-finite or sub-1 DPR safely sanitizes to 1.0.
    assert_eq!(sanitize_dpr(f32::NAN), 1.0);
    assert_eq!(sanitize_dpr(f32::INFINITY), 1.0);
    assert_eq!(sanitize_dpr(0.25), 1.0);
    assert_eq!(sanitize_dpr(5.0), 3.0);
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
