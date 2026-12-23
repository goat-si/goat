use super::*;
use goat2_contracts::{ThreadId, screen_relay::ScreenRelayTabId};

fn tab_ref() -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
        generation: 3,
    }
}

fn region(x: u32, y: u32, width: u32, height: u32) -> ScreenTabScreenshotRegion {
    ScreenTabScreenshotRegion {
        x,
        y,
        width,
        height,
    }
}

/// A backend's reply for a page of css size shown at per_css capture pixels per CSS pixel.
fn reply(css: (f64, f64), per_css: f64, cut: Option<&ScreenTabScreenshotRegion>) -> Value {
    let whole = ((css.0 * per_css).round(), (css.1 * per_css).round());
    let (x, y, width, height) = match cut {
        None => (0.0, 0.0, whole.0, whole.1),
        Some(r) => {
            let at = |n: u32| (f64::from(n) * per_css).floor();
            let to =
                |n: u32, length: u32, side: f64| (f64::from(n + length) * per_css).ceil().min(side);
            let (x, y) = (at(r.x), at(r.y));
            (
                x,
                y,
                to(r.x, r.width, whole.0) - x,
                to(r.y, r.height, whole.1) - y,
            )
        }
    };
    json!({
        "pixelWidth": width, "pixelHeight": height, "width": width, "height": height,
        "cssWidth": width * css.0 / whole.0, "cssHeight": height * css.1 / whole.1,
        "sourceWidth": whole.0, "sourceHeight": whole.1,
        "sourceCssWidth": css.0, "sourceCssHeight": css.1,
        "cropX": x, "cropY": y,
        "visualViewport": {"offsetX": 0, "offsetY": 0, "scale": 1, "width": css.0, "height": css.1},
    })
}

fn shot(
    id: &str,
    value: &Value,
    cut: Option<&ScreenTabScreenshotRegion>,
    image: (f64, f64),
) -> ShotMap {
    let size = captured_size(value, None).unwrap();
    ShotMap {
        region_id: id.into(),
        generation: 3,
        frame: CaptureFrame::read(value, cut, size),
        source: size,
        image,
    }
}

/// What a backend does with the point it is sent.
fn landed(point: &Value, scale: Option<&TabScale>) -> (f64, f64) {
    let (x, y) = (
        point["x"].as_f64().unwrap().round(),
        point["y"].as_f64().unwrap().round(),
    );
    match (point["coordinateSpace"].as_str().unwrap(), scale) {
        ("css", _) => (x, y),
        ("screenshot", Some(TabScale::Known { per_css, .. })) => {
            ((x / per_css.0).round(), (y / per_css.1).round())
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn every_size_crop_and_density_lands_on_the_point_it_was_read_from() {
    let mut checked = 0;
    // 0.667: the desktop app sends a 1920 px page as 1280 px.
    for (css, per_css) in [
        ((1000.0, 700.0), 1.0),
        ((1000.0, 700.0), 2.0),
        ((1440.0, 900.0), 1.0),
        ((1440.0, 900.0), 2.0),
        ((1920.0, 1080.0), 2.0),
        ((1920.0, 1080.0), 1280.0 / 1920.0),
        ((390.0, 844.0), 3.0),
    ] {
        for cut in [
            None,
            Some(region(120, 240, 200, 160)),
            Some(region(33, 57, 333, 111)),
        ] {
            let value = reply(css, per_css, cut.as_ref());
            let (w, h) = captured_size(&value, None).unwrap();
            for shrink in [1.0, 0.5, 1280.0 / 2880.0] {
                let image = ((w * shrink).round(), (h * shrink).round());
                let shots = VecDeque::from([shot("reg-1", &value, cut.as_ref(), image)]);
                let scale = shots[0].frame.tab_scale(3).unwrap();
                let per_pixel = shots[0].css_per_pixel();
                for share in [(0.0, 0.0), (0.25, 0.4), (0.5, 0.5), (0.93, 0.97)] {
                    let pixel = ((image.0 * share.0).floor(), (image.1 * share.1).floor());
                    let start = cut.map_or((0.0, 0.0), |r| (f64::from(r.x), f64::from(r.y)));
                    let wanted = (
                        start.0 + pixel.0 * per_pixel.0,
                        start.1 + pixel.1 * per_pixel.1,
                    );
                    let args = json!({"point": {"x": pixel.0, "y": pixel.1, "coordinateSpace": "screenshot", "regionId": "reg-1", "observationId": "o"}});
                    let mapped = mapped_args(&args, &tab_ref(), &shots, Some(&scale))
                        .unwrap()
                        .unwrap();
                    let got = landed(&mapped["point"], Some(&scale));
                    // One capture pixel of cutting, plus rounding to capture and to CSS pixels.
                    let slack = 0.5 + 1.5 / per_css;
                    assert!(
                        (got.0 - wanted.0).abs() <= slack && (got.1 - wanted.1).abs() <= slack,
                        "css {css:?} at {per_css}, cut {cut:?}, image {image:?}: {pixel:?} -> {got:?}, wanted {wanted:?}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 7 * 3 * 3 * 4);
}

#[test]
fn every_argument_shape_that_can_hold_a_point_is_converted_once() {
    let value = reply((1000.0, 700.0), 2.0, None);
    let shots = VecDeque::from([shot("reg-1", &value, None, (500.0, 350.0))]);
    let scale = shots[0].frame.tab_scale(3).unwrap();
    let ids = json!({"observationId": "o", "regionId": "reg-1"});
    let from = json!({"x": 100, "y": 50, "coordinateSpace": "screenshot", "observationId": "o", "regionId": "reg-1"});
    let to = json!({"x": 400.0, "y": 200.0, "coordinateSpace": "screenshot"});
    // By ids alone, by the region alone, by space alone, and by all of them.
    let by_ids = json!({"x": 100, "y": 50, "observationId": ids["observationId"], "regionId": ids["regionId"]});
    let by_region = json!({"x": 100, "y": 50, "regionId": "reg-1"});
    let by_space = json!({"x": 100, "y": 50, "coordinateSpace": "screenshot"});
    for shape in [from.clone(), by_ids.clone(), by_region, by_space.clone()] {
        for args in [
            shape.clone(),
            json!({"point": shape}),
            json!({"sourcePoint": shape}),
            json!({"toPoint": shape}),
            json!({"destinationPoint": shape}),
            json!({"path": [shape]}),
            json!({"condition": {"point": shape}}),
            json!({"condition": {"target": {"point": shape}}}),
            json!({"target": {"kind": "point", "point": shape}}),
        ] {
            let mapped = mapped_args(&args, &tab_ref(), &shots, Some(&scale))
                .unwrap()
                .expect("converted");
            assert_eq!(
                mapped
                    .to_string()
                    .replace("100.0", "")
                    .matches("400.0")
                    .count(),
                1,
                "{mapped}"
            );
            assert!(mapped.to_string().contains("200.0"), "{mapped}");
            assert!(!mapped.to_string().contains("regionId"));
        }
    }
    // Every point of a path and both ends of a drag, each from its own pixels.
    let drag = json!({"sourcePoint": from, "destinationPoint": to, "path": [by_ids, to]});
    let mapped = mapped_args(&drag, &tab_ref(), &shots, Some(&scale))
        .unwrap()
        .unwrap();
    assert_eq!(
        mapped["sourcePoint"],
        json!({"x": 400.0, "y": 200.0, "coordinateSpace": "screenshot"})
    );
    assert_eq!(
        mapped["destinationPoint"],
        json!({"x": 1600.0, "y": 800.0, "coordinateSpace": "screenshot"})
    );
    assert_eq!(
        mapped["path"],
        json!([mapped["sourcePoint"], mapped["destinationPoint"]])
    );
    // Logical points and element references are never touched.
    for untouched in [
        json!({"point": {"x": 100, "y": 50, "coordinateSpace": "css"}}),
        json!({"x": 100, "y": 50, "coordinateSpace": "css", "deltaY": 40}),
        json!({"x": 100, "y": 50}),
        json!({"ref": {"backendNodeId": 7}, "targetRef": {"x": 1, "y": 2, "coordinateSpace": "screenshot"}}),
        json!({"region": {"x": 1, "y": 2, "width": 3, "height": 4}}),
    ] {
        assert_eq!(
            mapped_args(&untouched, &tab_ref(), &shots, Some(&scale)).unwrap(),
            None
        );
    }
}

fn code(result: Result<Option<Value>, Value>) -> String {
    let refusal = result.unwrap_err();
    assert_eq!(refusal["error"]["effectStarted"], false);
    refusal["error"]["code"].as_str().unwrap().to_owned()
}

#[test]
fn a_point_that_cannot_be_placed_is_refused_and_never_guessed() {
    let value = reply((1000.0, 700.0), 1.0, None);
    let good = shot("reg-1", &value, None, (1000.0, 700.0));
    let scale = good.frame.tab_scale(3).unwrap();
    let shots = VecDeque::from([good.clone()]);
    let point = |x: f64, id: Option<&str>| {
        let mut p = json!({"x": x, "y": 10, "coordinateSpace": "screenshot"});
        if let Some(id) = id {
            p["regionId"] = json!(id);
        }
        json!({ "point": p })
    };
    let map = |args: &Value, shots: &VecDeque<ShotMap>, scale: Option<&TabScale>| {
        mapped_args(args, &tab_ref(), shots, scale)
    };
    assert_eq!(
        code(map(&point(1000.0, None), &shots, Some(&scale))),
        "invalid_argument"
    );
    assert_eq!(
        code(map(&point(-1.0, None), &shots, Some(&scale))),
        "invalid_argument"
    );
    assert_eq!(
        code(map(&point(5.0, Some("reg-9")), &shots, Some(&scale))),
        "stale_reference"
    );
    assert_eq!(
        code(map(&point(5.0, None), &VecDeque::new(), Some(&scale))),
        "stale_reference"
    );
    assert_eq!(
        code(map(&point(5.0, None), &shots, Some(&TabScale::Unknown))),
        "stale_reference"
    );
    let mut earlier = good;
    earlier.generation = 2;
    assert_eq!(
        code(map(
            &point(5.0, None),
            &VecDeque::from([earlier]),
            Some(&scale)
        )),
        "stale_reference"
    );
}

#[test]
fn an_older_whole_picture_still_lands_after_a_newer_crop_changed_the_scale() {
    // The desktop app: a 1920 px page arrives as 1280 px, a crop of it at full size.
    let whole = reply((1920.0, 1080.0), 1280.0 / 1920.0, None);
    let cut = region(100, 100, 400, 300);
    let crop = reply((1920.0, 1080.0), 1.0, Some(&cut));
    let shots = VecDeque::from([
        shot("whole", &whole, None, (1280.0, 720.0)),
        shot("crop", &crop, Some(&cut), (400.0, 300.0)),
    ]);
    let newest = shots[1].frame.tab_scale(3).unwrap();
    let at = |id: &str| json!({"point": {"x": 320, "y": 180, "coordinateSpace": "screenshot", "regionId": id}});
    let mapped = mapped_args(&at("whole"), &tab_ref(), &shots, Some(&newest))
        .unwrap()
        .unwrap();
    assert_eq!(landed(&mapped["point"], Some(&newest)), (480.0, 270.0));
    let mapped = mapped_args(&at("crop"), &tab_ref(), &shots, Some(&newest))
        .unwrap()
        .unwrap();
    assert_eq!(landed(&mapped["point"], Some(&newest)), (420.0, 280.0));
}

#[test]
fn an_older_desktop_app_is_placed_by_its_rectangle_and_keeps_its_own_scale() {
    let whole = json!({"width": 1280, "height": 720, "pixelWidth": 1280, "pixelHeight": 720, "cssWidth": 1920, "cssHeight": 1080});
    let cut = region(100, 200, 400, 300);
    let mut crop = json!({"width": 400, "height": 300, "pixelWidth": 400, "pixelHeight": 300, "cssWidth": 400, "cssHeight": 300});
    let first = shot("whole", &whole, None, (1280.0, 720.0));
    let kept = first.frame.tab_scale(3).unwrap();
    let second = shot("crop", &crop, Some(&cut), (200.0, 150.0));
    assert_eq!(
        second.frame.tab_scale(3),
        None,
        "it still holds the whole capture's scale"
    );
    let shots = VecDeque::from([first, second.clone()]);
    let at = |id: &str| json!({"point": {"x": 64, "y": 36, "coordinateSpace": "screenshot", "regionId": id}});
    // whole, crop, then a click on the whole picture.
    let mapped = mapped_args(&at("whole"), &tab_ref(), &shots, Some(&kept))
        .unwrap()
        .unwrap();
    assert_eq!(landed(&mapped["point"], Some(&kept)), (96.0, 54.0));
    let mapped = mapped_args(&at("crop"), &tab_ref(), &shots, Some(&kept))
        .unwrap()
        .unwrap();
    let got = landed(&mapped["point"], Some(&kept));
    assert!(
        (got.0 - 228.0).abs() <= 1.0 && (got.1 - 272.0).abs() <= 1.0,
        "{got:?}"
    );
    // No whole capture yet: it takes the CSS point as it is.
    let mapped = mapped_args(&at("crop"), &tab_ref(), &shots, None)
        .unwrap()
        .unwrap();
    assert_eq!(landed(&mapped["point"], None), (228.0, 272.0));
    // Pinch zoomed: the rectangle does not say where the picture lies.
    crop["visualViewport"] =
        json!({"offsetX": 40, "offsetY": 10, "scale": 2, "width": 960, "height": 540});
    let shots = VecDeque::from([shot("crop", &crop, Some(&cut), (400.0, 300.0))]);
    assert_eq!(
        code(mapped_args(&at("crop"), &tab_ref(), &shots, None)),
        "stale_reference"
    );
}

#[test]
fn a_pinch_zoomed_page_maps_through_its_visual_viewport() {
    // 1440x900 at 2x, pinched to 200%: the capture shows 720x450 CSS pixels from (100, 50).
    let mut whole = reply((720.0, 450.0), 4.0, None);
    whole["cssWidth"] = json!(1440);
    whole["cssHeight"] = json!(900);
    whole["visualViewport"] =
        json!({"offsetX": 100, "offsetY": 50, "scale": 2, "width": 720, "height": 450});
    let shots = VecDeque::from([shot("reg-1", &whole, None, (1280.0, 800.0))]);
    let scale = shots[0].frame.tab_scale(3).unwrap();
    let args = json!({"point": {"x": 640, "y": 400, "coordinateSpace": "screenshot"}});
    let mapped = mapped_args(&args, &tab_ref(), &shots, Some(&scale))
        .unwrap()
        .unwrap();
    assert_eq!(landed(&mapped["point"], Some(&scale)), (360.0, 225.0));
}

#[test]
fn a_capture_without_an_answer_leaves_the_scale_unknown() {
    let tabs = Mutex::new(Bindings::default());
    let tab = tab_ref();
    let held = || {
        let table = tabs.lock().expect("table");
        table.tab_scales.get(tab.tab_id.as_str()).copied()
    };
    let whole = reply((1920.0, 1080.0), 2.0 / 3.0, None);
    SentCapture::begin(&tabs, &tab).replied(&tabs, &whole, None);
    let known = held();
    assert!(matches!(known, Some(TabScale::Known { .. })));
    // Refused before it was taken: nothing changed.
    for code in [
        "user_in_control",
        "not_sent",
        "browser_unavailable",
        "helper_unavailable",
        "browser_not_installed",
    ] {
        let refusal = json!({"error": {"code": code}});
        SentCapture::begin(&tabs, &tab).failed(&tabs, &refusal);
        assert_eq!(held(), known, "{code}");
    }
    // Dropped by a stop, or failed later: the backend may have recorded another scale.
    drop(SentCapture::begin(&tabs, &tab));
    assert_eq!(held(), Some(TabScale::Unknown));
    SentCapture::begin(&tabs, &tab).replied(&tabs, &whole, None);
    let lost = json!({"error": {"code": "lost_channel"}});
    SentCapture::begin(&tabs, &tab).failed(&tabs, &lost);
    assert_eq!(held(), Some(TabScale::Unknown));
}
