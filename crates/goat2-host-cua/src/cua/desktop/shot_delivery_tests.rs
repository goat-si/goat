use super::*;
use crate::cua::desktop::frames::Rect;
use serde_json::json;

/// An 800x600 pt window captured at `dpr`, delivered as `delivered`.
fn bound(dpr: f64, delivered: Option<Delivered>) -> BoundWindow {
    let mut bound = BoundWindow::new(json!({"id": "t"}), 42, 7, "com.example.App".into());
    let shot = ScreenshotBasis {
        region_id: "whole".into(),
        basis: Rect {
            x: 100.0,
            y: 50.0,
            w: 800.0,
            h: 600.0,
        },
        pixel_width: 800.0 * dpr,
        pixel_height: 600.0 * dpr,
        scale: dpr,
        capture_id: None,
        point_basis: None,
        point_basis_missing: None,
        delivered,
    };
    bound.screenshots.insert("whole".into(), shot.clone());
    bound.latest_screenshot = Some(shot);
    bound
}

fn shown(width: f64, height: f64, crop: [f64; 4]) -> Option<Delivered> {
    let [crop_x, crop_y, crop_width, crop_height] = crop;
    Some(Delivered {
        width,
        height,
        crop_x,
        crop_y,
        crop_width,
        crop_height,
    })
}

#[test]
fn every_pointer_shape_counts_in_capture_pixels() {
    // A 2x capture (1600x1200) delivered at half size.
    let bound = bound(2.0, shown(400.0, 300.0, [0.0, 0.0, 1600.0, 1200.0]));
    let rows = [
        (json!({"x": 100, "y": 50}), json!({"x": 400, "y": 200})),
        (
            json!({"x": 100, "y": 50, "regionId": "whole"}),
            json!({"x": 400, "y": 200, "regionId": "whole"}),
        ),
        (
            json!({"from_x": 1, "from_y": 2, "to_x": 399, "to_y": 299}),
            json!({"from_x": 4, "from_y": 8, "to_x": 1596, "to_y": 1196}),
        ),
        (
            json!({"fromEnd": {"x": 10, "y": 20, "regionId": "whole"}, "toEnd": {"x": 30, "y": 40}}),
            json!({"fromEnd": {"x": 40, "y": 80, "regionId": "whole"}, "toEnd": {"x": 120, "y": 160}}),
        ),
        // Window points and elements are left alone.
        (
            json!({"x": 100, "y": 50, "coordinate_space": "window_points"}),
            json!({"x": 100, "y": 50, "coordinate_space": "window_points"}),
        ),
        (
            json!({"fromEnd": {"elementRef": {"id": "e"}}, "toEnd": {"x": 700, "y": 500, "coordinate_space": "window_points"}}),
            json!({"fromEnd": {"elementRef": {"id": "e"}}, "toEnd": {"x": 700, "y": 500, "coordinate_space": "window_points"}}),
        ),
    ];
    for (given, wanted) in rows {
        let args = given.as_object().expect("object");
        assert_eq!(
            Value::Object(capture_args(&bound, args).expect("mapped")),
            wanted
        );
    }
}

#[test]
fn a_point_outside_the_delivered_picture_is_refused_even_inside_the_capture() {
    let bound = bound(2.0, shown(400.0, 300.0, [0.0, 0.0, 1600.0, 1200.0]));
    for (x, y) in [(400.0, 10.0), (10.0, 300.0), (-1.0, 10.0)] {
        let error = capture_point(&bound, None, (x, y)).unwrap_err();
        assert_eq!(error.code, "invalid_argument");
    }
}

#[test]
fn an_unclickable_picture_refuses_points_that_name_no_other_one() {
    let mut bound = bound(1.0, None);
    bound.latest_not_clickable = true;
    let args = json!({"x": 5, "y": 5});
    let error = capture_args(&bound, args.as_object().expect("object")).unwrap_err();
    assert_eq!(error.code, "stale_reference");
    assert_eq!(
        capture_point(&bound, Some("whole"), (5.0, 5.0)).expect("named"),
        (5.0, 5.0)
    );
}

#[test]
fn a_zoom_rectangle_is_cut_from_the_capture() {
    let whole = bound(2.0, shown(400.0, 300.0, [0.0, 0.0, 1600.0, 1200.0]));
    assert_eq!(
        capture_rect(&whole, (100.0, 50.0, 200.0, 100.0)).expect("inside"),
        (400.0, 200.0, 800.0, 400.0)
    );
    let crop = bound(2.0, shown(200.0, 100.0, [600.0, 400.0, 400.0, 200.0]));
    assert_eq!(
        capture_rect(&crop, (0.0, 0.0, 500.0, 500.0)).expect("cut at the edge"),
        (600.0, 400.0, 1000.0, 600.0)
    );
    assert!(capture_rect(&crop, (300.0, 0.0, 400.0, 50.0)).is_err());
}

#[test]
fn a_pixel_without_a_known_picture_is_refused() {
    let unread = BoundWindow::new(json!({"id": "t"}), 42, 7, "com.example.App".into());
    let read = bound(1.0, None);
    for (bound, args) in [
        (&unread, json!({"x": 640, "y": 400})),
        (
            &unread,
            json!({"from_x": 1, "from_y": 1, "to_x": 2, "to_y": 2}),
        ),
        (
            &unread,
            json!({"fromEnd": {"x": 1, "y": 1}, "toEnd": {"x": 2, "y": 2}}),
        ),
        (&read, json!({"x": 100, "y": 50, "regionId": "gone"})),
    ] {
        let error = capture_args(bound, args.as_object().expect("object")).unwrap_err();
        assert_eq!(error.code, "stale_reference", "{args}");
    }
    let points = json!({"x": 6, "y": 4, "coordinate_space": "window_points"});
    assert!(capture_args(&unread, points.as_object().expect("object")).is_ok());
}
