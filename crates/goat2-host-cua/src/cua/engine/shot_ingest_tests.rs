use super::*;
use crate::cua::desktop::frames::Rect;
use crate::cua::desktop::shot_delivery::capture_args;
use crate::cua::desktop::target_points::{PointResolutionState, ScreenshotBasis};
use std::io::Cursor;

const POINTS: (f64, f64) = (1600.0, 1000.0);

fn png(width: u32, height: u32) -> Vec<u8> {
    // Noise, so an opaque PNG of any real size is over the JPEG threshold.
    let picture = image::RgbImage::from_fn(width, height, |x, y| {
        let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).rotate_left(7);
        image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
    });
    let mut out = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("png");
    out
}

fn bound_at(dpr: f64) -> (BoundWindow, Value, AppImage) {
    let (width, height) = (POINTS.0 * dpr, POINTS.1 * dpr);
    let mut bound = BoundWindow::new(json!({"id": "t"}), 42, 7, "com.example.App".into());
    let shot = ScreenshotBasis {
        region_id: "r".into(),
        basis: Rect {
            x: 30.0,
            y: 40.0,
            w: POINTS.0,
            h: POINTS.1,
        },
        pixel_width: width,
        pixel_height: height,
        scale: dpr,
        capture_id: None,
        point_basis: Some("basis".into()),
        point_basis_missing: None,
        delivered: None,
    };
    bound.screenshots.insert("r".into(), shot.clone());
    bound.latest_screenshot = Some(shot);
    let value = json!({
        "regionId": "r", "imageRef": "i", "mimeType": "image/png",
        "pixelWidth": width, "pixelHeight": height, "scale": dpr,
        "region": {"kind": "window", "x": 30, "y": 40, "width": POINTS.0, "height": POINTS.1},
    });
    let image = AppImage {
        image_ref: "i".into(),
        mime_type: "image/png",
        bytes: png(width as u32, height as u32),
    };
    (bound, value, image)
}

fn options(args: Value) -> WindowShot {
    window_shot(true, args.as_object().expect("object")).expect("options")
}

/// Sends pointer arguments through both steps of an input and returns what the driver gets.
fn dispatched(bound: &BoundWindow, is_mac: bool, tool: &str, args: Value) -> Map<String, Value> {
    let args = capture_args(bound, args.as_object().expect("object")).expect("inside the picture");
    let mut forwarded = args.clone();
    let state = PointResolutionState {
        is_mac,
        points_stale: None,
        frames: None,
        frames_basis: None,
        window_bounds: None,
        screenshots: Some(&bound.screenshots),
        latest_screenshot: bound.latest_screenshot.as_ref(),
        resolve_token: &|_| None,
    };
    apply_desktop_pointer_args(tool, &args, &mut forwarded, &state).expect("dispatched");
    forwarded
}

#[test]
fn pixels_of_every_delivered_window_picture_reach_the_same_window_point() {
    for dpr in [1.0, 2.0] {
        for (asked, remote) in [
            (json!({}), false),
            (json!({"detail": "high"}), false),
            (json!({"scale": 0.5}), false),
            (
                json!({"crop": {"x": 600, "y": 400, "width": 300, "height": 200}}),
                false,
            ),
            (
                json!({"crop": {"x": 1500.5, "y": 900.25, "width": 400, "height": 400}, "scale": 0.5}),
                false,
            ),
            (json!({}), true),
            (
                json!({"crop": {"x": 100, "y": 80, "width": 1500, "height": 900}}),
                true,
            ),
        ] {
            let (mut bound, mut value, image) = bound_at(dpr);
            let shown = deliver_screenshot(
                Some(&mut bound),
                &mut value,
                image,
                &options(asked.clone()),
                remote,
            )
            .expect("delivered")
            .expect("a picture");
            let size = crate::cua::driver::image_size(&shown.bytes).expect("size");
            let n = |key: &str| value[key].as_f64().expect("number");
            assert_eq!(
                (f64::from(size.0), f64::from(size.1)),
                (n("pixelWidth"), n("pixelHeight"))
            );
            assert_eq!(
                (n("sourceWidth"), n("sourceHeight")),
                (POINTS.0 * dpr, POINTS.1 * dpr)
            );
            let edge = if asked["detail"] == "high" {
                2048
            } else {
                1280
            };
            assert!(size.0.max(size.1) <= edge, "{asked} {dpr}: {size:?}");
            if remote {
                assert_eq!(shown.mime_type, "image/jpeg");
            }
            let part = value
                .get("crop")
                .cloned()
                .unwrap_or(json!({"x": 0, "y": 0, "width": POINTS.0, "height": POINTS.1}));
            let c = |key: &str| part[key].as_f64().expect("number");
            for (fx, fy) in [(0.0, 0.0), (0.31, 0.77), (0.5, 0.5), (0.999, 0.999)] {
                let pixel = (
                    (fx * n("pixelWidth")).floor(),
                    (fy * n("pixelHeight")).floor(),
                );
                let wanted = (
                    c("x") + pixel.0 * c("width") / n("pixelWidth"),
                    c("y") + pixel.1 * c("height") / n("pixelHeight"),
                );
                let close = |x: f64, y: f64, per_point: f64| {
                    // Half a capture pixel of rounding.
                    assert!(
                        (x / per_point - wanted.0).abs() <= 0.51 / dpr
                            && (y / per_point - wanted.1).abs() <= 0.51 / dpr,
                        "{asked} {dpr}: ({x}, {y}) for {wanted:?}"
                    );
                };
                let at = |sent: &Map<String, Value>, x: &str, y: &str| {
                    (sent[x].as_f64().expect("x"), sent[y].as_f64().expect("y"))
                };
                for tool in ["click", "right_click", "scroll", "move_cursor"] {
                    let point = json!({"x": pixel.0, "y": pixel.1, "regionId": "r"});
                    let mac = dispatched(&bound, true, tool, point.clone());
                    assert_eq!(mac["coordinate_space"], "window_points");
                    let (x, y) = at(&mac, "x", "y");
                    close(x, y, 1.0);
                    let other = dispatched(&bound, false, tool, point);
                    assert_eq!(other["snapshot_id"], "basis");
                    let (x, y) = at(&other, "x", "y");
                    close(x, y, dpr);
                    assert_eq!((x.fract(), y.fract()), (0.0, 0.0));
                }
                for ends in [
                    json!({"from_x": pixel.0, "from_y": pixel.1, "to_x": pixel.0, "to_y": pixel.1}),
                    json!({"fromEnd": {"x": pixel.0, "y": pixel.1, "regionId": "r"}, "toEnd": {"x": pixel.0, "y": pixel.1, "regionId": "r"}}),
                ] {
                    for (is_mac, per_point) in [(true, 1.0), (false, dpr)] {
                        let sent = dispatched(&bound, is_mac, "drag", ends.clone());
                        for (x_key, y_key) in [("from_x", "from_y"), ("to_x", "to_y")] {
                            let (x, y) = at(&sent, x_key, y_key);
                            close(x, y, per_point);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_small_capture_is_delivered_untouched_and_a_large_one_shrinks() {
    let (mut bound, mut value, _) = bound_at(1.0);
    let small = png(320, 200);
    value["pixelWidth"] = json!(320);
    value["pixelHeight"] = json!(200);
    let picture = |bytes: Vec<u8>| AppImage {
        image_ref: "i".into(),
        mime_type: "image/png",
        bytes,
    };
    let shown = deliver_screenshot(
        Some(&mut bound),
        &mut value,
        picture(small.clone()),
        &options(json!({"format": "png"})),
        false,
    )
    .expect("delivered")
    .expect("a picture");
    assert_eq!(shown.bytes, small);
    assert_eq!(bound.screenshots["r"].delivered, None);

    let (mut bound, mut value, large) = bound_at(2.0);
    let before = large.bytes.len();
    let shown = deliver_screenshot(
        Some(&mut bound),
        &mut value,
        large,
        &options(json!({})),
        false,
    )
    .expect("delivered")
    .expect("a picture");
    assert_eq!(
        (value["pixelWidth"].as_f64(), value["pixelHeight"].as_f64()),
        (Some(1280.0), Some(800.0))
    );
    assert_eq!(shown.mime_type, "image/jpeg");
    assert_eq!(value["mimeType"], "image/jpeg");
    assert!(shown.bytes.len() * 4 < before);
}

#[test]
fn a_crop_outside_the_window_is_refused() {
    let (mut bound, mut value, image) = bound_at(1.0);
    let asked = options(json!({"crop": {"x": 1700, "y": 0, "width": 50, "height": 50}}));
    let error = deliver_screenshot(Some(&mut bound), &mut value, image, &asked, false).unwrap_err();
    assert_eq!(error.code(), "invalid_argument");
    assert!(error.nothing_sent());
}

fn capture(name: &str, dpr: f64, change: bool) -> (Value, AppImage) {
    let (_, mut value, mut image) = bound_at(dpr);
    if change {
        let mut pixels = image::load_from_memory(&image.bytes)
            .expect("png")
            .to_rgb8();
        let pixel = pixels.get_pixel_mut(3, 3);
        pixel.0[0] ^= 1;
        let mut out = Vec::new();
        pixels
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("png");
        image.bytes = out;
    }
    value["regionId"] = json!(name);
    value["imageRef"] = json!(name);
    image.image_ref = name.into();
    (value, image)
}

/// Records the capture the way the read does, then hands it out.
fn hand_out(
    bound: &mut BoundWindow,
    name: &str,
    change: bool,
    args: Value,
) -> (Value, Option<AppImage>) {
    let (mut value, image) = capture(name, 1.0, change);
    let mut shot = bound.screenshots["r"].clone();
    shot.region_id = name.into();
    bound.screenshots.insert(name.into(), shot.clone());
    bound.latest_screenshot = Some(shot);
    let shown = deliver_screenshot(Some(bound), &mut value, image, &options(args), false)
        .expect("delivered");
    (value, shown)
}

#[test]
fn skip_unchanged_answers_with_the_picture_the_agent_has_and_its_points_still_work() {
    let skip = json!({"skipUnchanged": true});
    let (mut bound, _, _) = bound_at(1.0);
    // Nothing to compare with yet.
    let (first, shown) = hand_out(&mut bound, "a", false, skip.clone());
    assert!(shown.is_some() && first.get("unchanged").is_none());
    assert_eq!(first["pixelWidth"], 1280);

    let (same, shown) = hand_out(&mut bound, "b", false, skip.clone());
    assert!(shown.is_none());
    assert_eq!(same["unchanged"], true);
    assert_eq!(same["unchangedFromImageRef"], "a");
    for gone in ["imageRef", "hash", "mimeType"] {
        assert!(same.get(gone).is_none(), "{gone}: {same}");
    }
    for key in [
        "pixelWidth",
        "pixelHeight",
        "scale",
        "pointsPerPixel",
        "sourceWidth",
    ] {
        assert_eq!(same[key], first[key], "{key}");
    }
    // The capture that was not sent has its own region, sized like the picture the agent has.
    let sent = dispatched(
        &bound,
        true,
        "click",
        json!({"x": 640, "y": 400, "regionId": "b"}),
    );
    assert_eq!(
        (sent["x"].as_f64(), sent["y"].as_f64()),
        (Some(800.0), Some(500.0))
    );
    // The next repeat still names the picture that was sent.
    let (again, _) = hand_out(&mut bound, "c", false, skip.clone());
    assert_eq!(again["unchangedFromImageRef"], "a");

    // Off by default.
    let (plain, shown) = hand_out(&mut bound, "d", false, json!({}));
    assert!(shown.is_some() && plain.get("unchanged").is_none());
    // One changed pixel is a new picture.
    let (changed, shown) = hand_out(&mut bound, "e", true, skip.clone());
    assert!(shown.is_some() && changed.get("unchanged").is_none());
    // So is another part or size of the same pixels.
    for args in [
        json!({"skipUnchanged": true, "crop": {"x": 0, "y": 0, "width": 200, "height": 200}}),
        json!({"skipUnchanged": true, "scale": 0.5}),
        json!({"skipUnchanged": true, "format": "png"}),
    ] {
        let (_, shown) = hand_out(&mut bound, "f", true, args.clone());
        assert!(shown.is_some(), "{args}");
        let (_, shown) = hand_out(&mut bound, "g", true, args.clone());
        assert!(shown.is_none(), "{args}");
    }
}

#[test]
fn skip_unchanged_never_names_a_picture_the_caller_did_not_get() {
    let (mut bound, _, _) = bound_at(1.0);
    hand_out(&mut bound, "a", false, json!({}));
    // The cell host says the agent has "z": this window's last picture never reached it.
    let known = |name: &str| json!({"skipUnchanged": true, "unchangedFromImageRef": name});
    let (value, shown) = hand_out(&mut bound, "b", false, known("z"));
    assert!(shown.is_some() && value.get("unchanged").is_none());
    let (value, shown) = hand_out(&mut bound, "c", false, known("b"));
    assert!(shown.is_none());
    assert_eq!(value["unchangedFromImageRef"], "b");
    bound.forget_last_screenshot();
    let (_, shown) = hand_out(&mut bound, "d", false, known("b"));
    assert!(shown.is_some());
}

#[test]
fn a_picture_whose_pixels_cannot_be_read_is_never_called_unchanged() {
    let (mut bound, _, _) = bound_at(2.0);
    for name in ["a", "b"] {
        let (mut value, mut image) = capture(name, 2.0, false);
        image.bytes = b"not a picture".to_vec();
        let shown = deliver_screenshot(
            Some(&mut bound),
            &mut value,
            image,
            &options(json!({"skipUnchanged": true})),
            false,
        )
        .expect("delivered");
        assert!(shown.is_some(), "{name}");
        assert_eq!(bound.last_screenshot_plan, None);
    }
}

#[test]
fn skip_unchanged_takes_a_boolean() {
    let asked = |value: Value| {
        let args = json!({"skipUnchanged": value});
        window_shot(true, args.as_object().expect("object")).map(|shot| shot.skip_unchanged)
    };
    assert!(asked(json!(true)).expect("true"));
    assert!(!asked(json!(false)).expect("false"));
    assert!(!asked(Value::Null).expect("null"));
    let error = asked(json!("yes")).unwrap_err();
    assert_eq!(error.code(), "invalid_argument");
    assert!(error.nothing_sent());
}

#[test]
fn the_same_picture_after_input_on_a_web_window_hints_at_a_paint_freeze_once() {
    let (mut bound, _, _) = bound_at(1.0);
    bound.has_ax_web_area = true;
    let hinted = |value: &Value| value["hint"] == CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT;
    assert!(!hinted(&hand_out(&mut bound, "a", false, json!({})).0));
    bound.pending_paint_freeze_check = true;
    assert!(hinted(&hand_out(&mut bound, "b", false, json!({})).0));
    assert!(!hinted(&hand_out(&mut bound, "c", false, json!({})).0));
    // Also when the picture itself is left out, whatever size was asked for.
    bound.pending_paint_freeze_check = true;
    let (value, shown) = hand_out(&mut bound, "d", false, json!({"skipUnchanged": true}));
    assert!(shown.is_none() && hinted(&value));
    bound.pending_paint_freeze_check = true;
    assert!(!hinted(&hand_out(&mut bound, "e", true, json!({})).0));
}
