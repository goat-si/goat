use serde_json::{Value, json};

use super::*;
use crate::protocol::{ActionEffect, CommandReceipt, CommandVerdict};
use crate::swipe::parse_cached_observation;

fn seen(elements: Value) -> CachedObservationGuard {
    parse_cached_observation(&CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: None,
        nothing_sent: true,
        detail: json!({
            "platform": "ios_simulator",
            "locked": false,
            "secureScreenDetected": false,
            "viewportWidth": 400.0,
            "viewportHeight": 1000.0,
            "elements": elements,
        }),
    })
}

fn el(ref_id: &str, role: &str, x: f64, y: f64, width: f64, height: f64) -> Value {
    json!({
        "refId": ref_id, "role": role, "label": "secret label", "isSecure": false,
        "bounds": { "x": x, "y": y, "width": width, "height": height },
    })
}

/// A list of 100 point rows on a 400 x 1000 screen.
fn rows() -> Vec<Value> {
    let mut all = vec![el("@e0", "other", 0.0, 0.0, 400.0, 1000.0)];
    all.extend((0..10).map(|i| {
        let y = f64::from(i) * 100.0;
        el(&format!("@r{i}"), "cell", 0.0, y, 400.0, 100.0)
    }));
    all
}

fn flick(start: (f64, f64), end: (f64, f64)) -> SwipeRequest {
    SwipeRequest {
        start_x: start.0,
        start_y: start.1,
        end_x: end.0,
        end_y: end.1,
        duration_ms: 400,
        motion: SwipeMotion::Flick,
        edge: DigitizerEdge::None,
    }
}

fn start_of(plan: &SwipeStart) -> (f64, f64) {
    (plan.request.start_x.round(), plan.request.start_y.round())
}

#[test]
fn a_scroll_from_the_bottom_band_starts_inside_it_on_its_own_line() {
    let seen = seen(json!(rows()));
    let plan = plan(&flick((200.0, 950.0), (200.0, 350.0)), Some(&seen));
    assert_eq!(start_of(&plan), (200.0, 800.0));
    assert_eq!((plan.request.end_x, plan.request.end_y), (200.0, 350.0));
    assert_eq!(plan.request.duration_ms, 300, "the speed stays");
    assert_eq!(plan.report["startShifted"]["from"]["y"], 950.0);
    assert_eq!(plan.report["startShifted"]["reason"], "system_edge_band");
    assert_eq!(plan.report["swipeStartedOn"]["kind"], "content");
    assert_eq!(plan.report["swipeStartedOn"]["role"], "cell");
    let told = Value::Object(plan.report).to_string();
    assert!(!told.contains("secret label"), "{told}");
}

#[test]
fn top_and_side_bands_count_on_the_axis_that_is_travelled() {
    let mut elements = rows();
    elements.push(el("@s", "scroll_view", 0.0, 0.0, 400.0, 1000.0));
    let seen = seen(json!(elements));
    for (from, to, start) in [
        ((200.0, 50.0), (200.0, 800.0), (200.0, 200.0)),
        // Nothing shows that this screen scrolls sideways: a swipe back must not act on a row.
        ((390.0, 500.0), (90.0, 500.0), (390.0, 500.0)),
        ((10.0, 500.0), (310.0, 500.0), (10.0, 500.0)),
        // Across the band, along the side or out of the screen: no system gesture starts there.
        ((10.0, 700.0), (10.0, 300.0), (10.0, 700.0)),
        ((200.0, 850.0), (200.0, 990.0), (200.0, 850.0)),
        ((200.0, 500.0), (200.0, 100.0), (200.0, 500.0)),
    ] {
        assert_eq!(
            start_of(&plan(&flick(from, to), Some(&seen))),
            start,
            "{from:?}"
        );
    }
}

#[test]
fn deliberate_and_unclear_starts_stay_where_they_were_asked() {
    let asked = flick((200.0, 950.0), (200.0, 350.0));
    let list = seen(json!(rows()));
    let unchanged = |what: &str, request: &SwipeRequest, seen: Option<&CachedObservationGuard>| {
        let plan = plan(request, seen);
        assert_eq!(&plan.request, request, "{what}");
        assert!(!plan.report.contains_key("startShifted"), "{what}");
    };
    unchanged("no observation", &asked, None);
    let edge = SwipeRequest {
        edge: DigitizerEdge::Bottom,
        ..asked.clone()
    };
    unchanged("an edge gesture", &edge, Some(&list));
    let place = SwipeRequest {
        motion: SwipeMotion::Place,
        ..asked.clone()
    };
    unchanged("a drag", &place, Some(&list));
    let short = flick((200.0, 950.0), (200.0, 700.0));
    unchanged("too little way left", &short, Some(&list));
    let outside = flick((200.0, 1040.0), (200.0, 350.0));
    unchanged("outside the screen", &outside, Some(&list));

    let mut unknown_size = list.clone();
    unknown_size.viewport = None;
    unchanged("unknown screen size", &asked, Some(&unknown_size));
    let mut old = list.clone();
    old.mutated_since_observe = true;
    unchanged("the screen changed since", &asked, Some(&old));
    let mut partial = list.clone();
    partial.secure_boxes_complete = false;
    unchanged("secure elements may be missing", &asked, Some(&partial));

    for role in ["slider", "map", "sheet_handle", "AXKeyboardKey", "MTKView"] {
        let mut elements = rows();
        elements.push(el("@c", role, 0.0, 900.0, 400.0, 100.0));
        unchanged(role, &asked, Some(&seen(json!(elements))));
    }
    let two_areas = json!([
        el("@a", "image", 0.0, 0.0, 400.0, 850.0),
        el("@b", "toolbar", 0.0, 850.0, 400.0, 150.0),
    ]);
    unchanged("another part of the screen", &asked, Some(&seen(two_areas)));
}

#[test]
fn a_way_over_a_password_field_is_never_shortened_past_it() {
    let mut elements = rows();
    let mut field = el("@p", "text_field", 0.0, 900.0, 400.0, 90.0);
    field["isSecure"] = json!(true);
    elements.push(field);
    let asked = flick((200.0, 950.0), (200.0, 350.0));
    let plan = plan(&asked, Some(&seen(json!(elements))));
    assert_eq!(
        plan.request, asked,
        "the screening has to see the asked start"
    );
    assert!(plan.report.is_empty());
}

#[test]
fn a_start_on_the_keyboard_or_a_control_is_named() {
    let mut elements = rows();
    elements.push(el("@k", "keyboard_key", 10.0, 640.0, 30.0, 40.0));
    elements.push(el("@v", "slider", 0.0, 500.0, 400.0, 40.0));
    let seen = seen(json!(elements));
    let kind = |y: f64| {
        let plan = plan(&flick((200.0, y), (200.0, 300.0)), Some(&seen));
        plan.report["swipeStartedOn"]["kind"].clone()
    };
    assert_eq!(kind(700.0), "keyboard");
    assert_eq!(kind(520.0), "control");
    assert_eq!(kind(450.0), "content");
}

#[test]
fn a_sideways_start_moves_only_in_an_area_that_scrolls_sideways() {
    let strip = |role: &str| {
        let mut all = vec![
            el("@e0", "other", 0.0, 0.0, 400.0, 1000.0),
            el("@s", role, 0.0, 400.0, 400.0, 200.0),
        ];
        all.extend((0..3).map(|i| {
            let x = f64::from(i) * 180.0;
            el(&format!("@c{i}"), "cell", x, 400.0, 170.0, 200.0)
        }));
        seen(json!(all))
    };
    let flicks = [
        ((390.0, 500.0), (90.0, 500.0), 320.0),
        ((10.0, 500.0), (310.0, 500.0), 80.0),
    ];
    for (from, to, x) in flicks {
        let moved = plan(&flick(from, to), Some(&strip("collection_view")));
        assert_eq!(start_of(&moved), (x, 500.0));
        let kept = plan(&flick(from, to), Some(&strip("table")));
        assert_eq!(start_of(&kept), from, "a list row has actions of its own");
    }
}
