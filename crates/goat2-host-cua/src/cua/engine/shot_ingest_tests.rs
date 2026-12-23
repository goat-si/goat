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

fn options(args: Value) -> ShotOptions {
    window_shot_options(true, args.as_object().expect("object")).expect("options")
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
            .expect("delivered");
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
    .expect("delivered");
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
    .expect("delivered");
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
