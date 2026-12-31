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

    for (cap, max_width, max_bytes) in [
        (json!({"maxBytes": 98_304, "maxFps": 6}), 960, 98_304),
        (
            json!({"maxBytes": 160 * 1024, "maxFps": 6}),
            1440,
            160 * 1024,
        ),
        (json!({"maxFps": 10}), 960, LIVE_FRAME_MAX_BYTES),
        (json!({"maxFps": 8}), 1440, LIVE_FRAME_MAX_BYTES),
    ] {
        let mut wide = as_map(json!({"dpr": 2.0, "maxWidth": 1920}));
        wide.extend(as_map(cap.clone()));
        let params = parse_live_frame_params(&as_map(json!({"frameCap": wide}))).expect("params");
        assert_eq!(
            (params.max_width, params.max_bytes),
            (max_width, max_bytes),
            "{cap}"
        );
    }
}

#[test]
fn a_css_width_alone_is_scaled_by_the_dpr() {
    let cap = json!({"frameCap": {"cssWidth": 720, "dpr": 2.0, "maxFps": 6}});
    let params = parse_live_frame_params(&as_map(cap)).expect("params");
    assert_eq!(params.max_width, 1440);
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
        json!({"frameCap": {"maxFps": 61}}),
    ] {
        assert!(
            parse_live_frame_params(&as_map(bad.clone())).is_none(),
            "expected invalid frameCap refusal for {bad}"
        );
    }
}

#[test]
fn encode_live_jpeg_with_cap_preserves_retina_pixels_without_upscaling_and_obeys_byte_budget() {
    let encode = |picture: image::RgbImage, quality: u8, max_bytes: usize| {
        let picture = image::DynamicImage::ImageRgb8(picture);
        let frame = encode_live_jpeg_with_cap(&picture, 1440, 1920, quality, 2.0, max_bytes);
        let frame = frame.expect("encoded");
        assert!(frame.jpeg.len() <= max_bytes);
        (frame.width, frame.height)
    };
    let white = |width, height| image::RgbImage::from_pixel(width, height, image::Rgb([255; 3]));
    // A 1440 CSS px page at 2x fills the HD width. At 1x it is never scaled up.
    assert_eq!(
        encode(white(2880, 1800), 75, LIVE_FRAME_MAX_BYTES),
        (1920, 1200)
    );
    assert_eq!(
        encode(white(1440, 900), 75, LIVE_FRAME_MAX_BYTES),
        (1440, 900)
    );

    let mut seed = 0x2545_f491_u32;
    let noise = image::RgbImage::from_fn(1920, 1080, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    encode(noise, 85, 96 * 1024);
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
