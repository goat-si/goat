use super::*;
use serde_json::json;

fn valid_jpeg_b64() -> String {
    base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9])
}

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

struct StaticBytesPort {
    payload_b64: String,
    width: u32,
    height: u32,
}

#[async_trait]
impl BrowserLiveFramePort for StaticBytesPort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("goat2-local:{}", thread_id.as_str())),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(
                tab_id.unwrap_or("tab-1"),
            )?,
            generation: 1,
        })
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}

    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        _request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: goat2_contracts::screen_relay::ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg",
                "base64": self.payload_b64,
                "width": self.width,
                "height": self.height,
                "capturedAt": 12345
            })),
            receipt: None,
            truncated: false,
        })
    }
}

#[tokio::test]
async fn multi_viewer_tight_max_bytes_does_not_poison_healthy_coviewer() {
    let mut jpeg = vec![0xAAu8; 100 * 1024];
    jpeg[0] = 0xFF;
    jpeg[1] = 0xD8;
    let port = Arc::new(StaticBytesPort {
        payload_b64: base64::engine::general_purpose::STANDARD.encode(&jpeg),
        width: 960,
        height: 540,
    });
    let hub = BrowserLiveFramesHub::new(port);

    let mut rx_full = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-shared"),
        tab_id: Some("tab-1".into()),
        ask: BrowserViewerAsk::clamped_with_frame_cap(
            Some(960),
            Some(100),
            Some(BrowserFrameCap {
                css_width: None,
                dpr: 1.0,
                max_bytes: Some(256 * 1024),
                max_fps: None,
            }),
        ),
    });
    let mut rx_tight = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-shared"),
        tab_id: Some("tab-1".into()),
        ask: BrowserViewerAsk::clamped_with_frame_cap(
            Some(960),
            Some(100),
            Some(BrowserFrameCap {
                css_width: None,
                dpr: 1.0,
                max_bytes: Some(64 * 1024),
                max_fps: None,
            }),
        ),
    });

    let (ev_full, _, _) = tokio::time::timeout(Duration::from_secs(2), rx_full.next_stamped())
        .await
        .expect("full-budget viewer timeout")
        .expect("full-budget viewer ended");
    assert!(
        matches!(ev_full, PreviewFrameEvent::Frame { width: 960, .. }),
        "healthy viewer within 256 KiB budget must still receive frame, got {ev_full:?}"
    );

    let (ev_tight, _, _) = tokio::time::timeout(Duration::from_secs(2), rx_tight.next_stamped())
        .await
        .expect("tight-budget viewer timeout")
        .expect("tight-budget viewer ended");
    assert_eq!(
        ev_tight,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed
        },
        "only the viewer whose 64 KiB budget was exceeded should receive CaptureFailed"
    );
}

/// A port that keeps each live_frame request and answers with a frame as wide as it asked for.
#[derive(Default)]
struct RecordingPort(Mutex<Vec<serde_json::Value>>);

#[async_trait]
impl BrowserLiveFramePort for RecordingPort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, _: &ThreadId, _: Option<&str>) -> Option<ScreenTabRef> {
        serde_json::from_value(
            json!({"threadId": "goat2-local:t-1", "tabId": "tab-1", "generation": 1}),
        )
        .ok()
    }

    fn forget_live_tab(&self, _: &ThreadId, _: &str) {}

    async fn send_live_frame(
        &self,
        _: &ThreadId,
        request: ScreenTabRequest,
        _: Instant,
    ) -> TabSend {
        let wire = serde_json::to_value(&request).unwrap();
        let asked = wire.pointer("/frameCap/maxWidth");
        let width = asked.or(wire.get("maxWidth")).cloned().unwrap();
        self.0.lock().unwrap().push(wire);
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: goat2_contracts::screen_relay::ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg", "base64": valid_jpeg_b64(), "width": width, "height": 600,
                "viewportWidth": 960, "viewportHeight": 600,
            })),
            receipt: None,
            truncated: false,
        })
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        None
    }
}

#[tokio::test]
async fn viewers_of_one_tab_each_get_at_most_the_width_they_asked_for() {
    let port = Arc::new(RecordingPort::default());
    let hub = BrowserLiveFramesHub::new(port.clone());
    let watch = |max_width: u32, frame_cap: Option<PreviewFrameCap>| BrowserPreviewWatch {
        thread_id: ThreadId::new("t-1"),
        tab_id: None,
        ask: BrowserViewerAsk::negotiated(Some(max_width), Some(100), frame_cap),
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
        let next = tokio::time::timeout(Duration::from_secs(2), viewer.next_stamped());
        let (event, ..) = next.await.expect("frame timeout").expect("stream ended");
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
    let requests = port.0.lock().unwrap().clone();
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
