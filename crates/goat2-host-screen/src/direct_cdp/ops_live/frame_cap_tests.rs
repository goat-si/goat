use super::{LIVE_FRAME_MAX_BYTES, encode_live_jpeg_with_cap, frame_cap::parse_live_frame_params};
use serde_json::{Map, Value, json};

fn as_map(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[test]
fn omits_frame_cap_keeps_legacy_960px_cap() {
    let default_params = parse_live_frame_params(&as_map(json!({}))).expect("default params");
    assert_eq!(default_params.max_width, 960);
    assert_eq!(default_params.quality, 70);
    assert_eq!(default_params.dpr, 1.0);
    assert_eq!(default_params.max_bytes, LIVE_FRAME_MAX_BYTES);

    assert!(parse_live_frame_params(&as_map(json!({"maxWidth": 961}))).is_none());
    assert!(parse_live_frame_params(&as_map(json!({"maxWidth": 15}))).is_none());
}

#[test]
fn negotiates_hd_frame_cap_bounded_by_byte_and_fps_budgets() {
    let hd = parse_live_frame_params(&as_map(json!({
        "maxWidth": 1920,
        "quality": 75,
        "frameCap": { "dpr": 2.0, "maxWidth": 1920, "maxBytes": 262_144, "maxFps": 6 }
    })))
    .expect("hd params");
    assert_eq!(hd.max_width, 1920);
    assert_eq!(hd.quality, 75);
    assert_eq!(hd.dpr, 2.0);
    assert_eq!(hd.max_bytes, 262_144);

    // Constrained byte budget (<128 KiB) clamps HD down to <= 960px.
    let low_bytes = parse_live_frame_params(&as_map(json!({
        "frameCap": { "dpr": 2.0, "maxWidth": 1920, "maxBytes": 98_304, "maxFps": 6 }
    })))
    .expect("low bytes params");
    assert_eq!(low_bytes.max_width, 960);
    assert_eq!(low_bytes.max_bytes, 98_304);

    // Mid byte budget (128..192 KiB) caps at 1440px.
    let mid_bytes = parse_live_frame_params(&as_map(json!({
        "frameCap": { "dpr": 2.0, "maxWidth": 1920, "maxBytes": 160 * 1024, "maxFps": 6 }
    })))
    .expect("mid bytes params");
    assert_eq!(mid_bytes.max_width, 1440);

    // High FPS cap (10 fps -> 960px, 8 fps -> 1440px).
    let fps10 = parse_live_frame_params(&as_map(json!({
        "frameCap": { "dpr": 2.0, "maxWidth": 1920, "maxFps": 10 }
    })))
    .expect("fps10");
    assert_eq!(fps10.max_width, 960);

    let fps8 = parse_live_frame_params(&as_map(json!({
        "frameCap": { "dpr": 2.0, "maxWidth": 1920, "maxFps": 8 }
    })))
    .expect("fps8");
    assert_eq!(fps8.max_width, 1440);

    // cssWidth scaled by dpr.
    let css_scaled = parse_live_frame_params(&as_map(json!({
        "frameCap": { "cssWidth": 720, "dpr": 2.0, "maxFps": 6 }
    })))
    .expect("css scaled");
    assert_eq!(css_scaled.max_width, 1440);
}

#[test]
fn invalid_frame_cap_fields_fail_closed() {
    for bad in [
        json!({"frameCap": null}),
        json!({"frameCap": "hd"}),
        json!({"frameCap": {"dpr": 0.5}}),
        json!({"frameCap": {"dpr": 3.5}}),
        json!({"frameCap": {"maxWidth": 1921}}),
        json!({"frameCap": {"maxWidth": 8}}),
        json!({"frameCap": {"maxBytes": 512}}),
        json!({"frameCap": {"maxBytes": 262_145}}),
        json!({"frameCap": {"maxFps": 0}}),
        json!({"frameCap": {"maxFps": 11}}),
    ] {
        assert!(
            parse_live_frame_params(&as_map(bad.clone())).is_none(),
            "expected invalid frameCap refusal for {bad}"
        );
    }
}

#[test]
fn encode_live_jpeg_with_cap_preserves_retina_pixels_without_upscaling_and_obeys_byte_budget() {
    // 2x Retina source (2880x1800 for 1440x900 CSS viewport) encodes crisp 1920x1200 under HD cap.
    let retina = image::RgbImage::from_pixel(2880, 1800, image::Rgb([255, 255, 255]));
    let hd = encode_live_jpeg_with_cap(
        &image::DynamicImage::ImageRgb8(retina),
        1440,
        1920,
        75,
        2.0,
        LIVE_FRAME_MAX_BYTES,
    )
    .expect("retina hd encode");
    assert_eq!((hd.width, hd.height), (1920, 1200));
    assert!(hd.jpeg.len() <= LIVE_FRAME_MAX_BYTES);

    // 1x source (1440x900 for 1440x900 CSS viewport) never upscales past native 1440px even if dpr=2 requested.
    let standard = image::RgbImage::from_pixel(1440, 900, image::Rgb([255, 255, 255]));
    let no_upscale = encode_live_jpeg_with_cap(
        &image::DynamicImage::ImageRgb8(standard),
        1440,
        1920,
        75,
        2.0,
        LIVE_FRAME_MAX_BYTES,
    )
    .expect("standard no upscale");
    assert_eq!((no_upscale.width, no_upscale.height), (1440, 900));

    // Tight byte budget forces noisy HD capture down within max_bytes.
    let mut seed = 0x2545_f491_u32;
    let noise = image::RgbImage::from_fn(1920, 1080, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let tight_budget = 96 * 1024;
    let bounded = encode_live_jpeg_with_cap(
        &image::DynamicImage::ImageRgb8(noise),
        1440,
        1920,
        85,
        2.0,
        tight_budget,
    )
    .expect("noise bounded encode");
    assert!(bounded.jpeg.len() <= tight_budget);
}

#[test]
fn a_capture_within_the_limits_is_the_frame_itself_and_any_other_goes_to_the_encoder() {
    use super::fitting_capture;
    let capture = |width: u32, height: u32| {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&image::RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([(x * 7) as u8, (y * 5) as u8, (x ^ y) as u8])
            }))
            .unwrap();
        out
    };
    let small = capture(800, 500);
    let frame = fitting_capture(small.clone(), 800, 960, 1.0, LIVE_FRAME_MAX_BYTES)
        .expect("passed through");
    assert_eq!((frame.width, frame.height), (800, 500));
    assert_eq!(frame.jpeg, small, "not one byte is encoded again");

    let goes_on = |captured: &[u8], css: u64, max_width: u64, dpr: f64, max_bytes: usize| {
        fitting_capture(captured.to_vec(), css, max_width, dpr, max_bytes)
            .expect_err("needs the encoder")
            == captured
    };
    assert!(
        goes_on(&small, 800, 799, 1.0, LIVE_FRAME_MAX_BYTES),
        "too wide"
    );
    assert!(
        goes_on(&small, 800, 960, 1.0, small.len() - 1),
        "too many bytes"
    );
    // A 2x capture is sized in CSS pixels unless the viewer asked for its density.
    assert!(goes_on(&small, 400, 960, 1.0, LIVE_FRAME_MAX_BYTES));
    assert!(fitting_capture(small.clone(), 400, 960, 2.0, LIVE_FRAME_MAX_BYTES).is_ok());
    assert!(
        goes_on(
            &small[..small.len() - 40],
            800,
            960,
            1.0,
            LIVE_FRAME_MAX_BYTES
        ),
        "cut short"
    );
    assert!(goes_on(
        b"\xFF\xD8 no size \xFF\xD9",
        800,
        960,
        1.0,
        LIVE_FRAME_MAX_BYTES
    ));
}
