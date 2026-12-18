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
