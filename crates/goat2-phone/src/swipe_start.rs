//! Where a swipe an agent asked for starts. A flick that begins in the outer band of the screen can
//! set off a gesture of the system (home, notifications, back) instead of scrolling, so its start
//! moves along its own line to the inner end of the band where that is safe. The reply names the
//! move and what lay under the start, so a swipe that a keyboard or a control swallowed can be told
//! from one that found nothing to scroll.

use serde_json::{Map, Value, json};

use crate::SwipeRequest;
use crate::cover::CoverElement;
use crate::protocol::{BoundingBox, DigitizerEdge, SwipeMotion};
use crate::swipe::{CachedObservationGuard, segment_intersects_box};

/// The part of the screen at each end of the travelled axis where system gestures begin.
const EDGE_BAND: f64 = 0.2;
/// The least part of the asked way that a moved swipe still has to cover.
const MIN_WAY_LEFT: f64 = 0.5;
/// Shortest swipe the drivers take.
const MIN_DURATION_MS: u64 = 60;
/// Bounds rounding slack between rows of one list, in points.
const ROW_SLACK: f64 = 2.0;

/// The swipe to send, and the fields its reply gets.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SwipeStart {
    pub request: SwipeRequest,
    pub report: Map<String, Value>,
}

/// Plans `asked` against the last observation of the device. Without one that is still current the
/// swipe stays as it is and nothing is reported.
pub(crate) fn plan(asked: &SwipeRequest, seen: Option<&CachedObservationGuard>) -> SwipeStart {
    let mut request = asked.clone();
    let mut report = Map::new();
    let Some(seen) = seen.filter(|seen| !seen.unshown && !seen.mutated_since_observe) else {
        return SwipeStart { request, report };
    };
    if let Some((x, y, way)) = start_inside_band(asked, seen) {
        report.insert(
            "startShifted".into(),
            json!({
                "from": { "x": asked.start_x, "y": asked.start_y },
                "to": { "x": x, "y": y },
                "reason": "system_edge_band",
            }),
        );
        (request.start_x, request.start_y) = (x, y);
        // The same speed over a shorter way.
        request.duration_ms = ((asked.duration_ms as f64 * way) as u64).max(MIN_DURATION_MS);
    }
    if let Some(on) = started_on(seen, request.start_x, request.start_y) {
        report.insert("swipeStartedOn".into(), on);
    }
    SwipeStart { request, report }
}

/// The moved start and the part of the way that is left, when the start may move.
fn start_inside_band(
    asked: &SwipeRequest,
    seen: &CachedObservationGuard,
) -> Option<(f64, f64, f64)> {
    // An edge names a system gesture, and "place" drags whatever lies under the start.
    if asked.edge != DigitizerEdge::None || asked.motion != SwipeMotion::Flick {
        return None;
    }
    let (width, height) = seen.viewport?;
    let (x0, y0, x1, y1) = (asked.start_x, asked.start_y, asked.end_x, asked.end_y);
    let on_screen = |x: f64, y: f64| (0.0..=width).contains(&x) && (0.0..=height).contains(&y);
    if !on_screen(x0, y0) || !on_screen(x1, y1) {
        return None;
    }
    let sideways = (x1 - x0).abs() > (y1 - y0).abs();
    let (from, to, side) = if sideways {
        (x0, x1, width)
    } else {
        (y0, y1, height)
    };
    let (low, high) = (side * EDGE_BAND, side * (1.0 - EDGE_BAND));
    let limit = if from < low && to > from {
        low
    } else if from > high && to < from {
        high
    } else {
        return None;
    };
    let skipped = (limit - from) / (to - from);
    let left = 1.0 - skipped;
    if left < MIN_WAY_LEFT {
        return None;
    }
    let (x, y) = (x0 + (x1 - x0) * skipped, y0 + (y1 - y0) * skipped);
    // The way that was asked for is judged, not the shorter one.
    let touches_secure = !seen.secure_boxes_complete
        || seen
            .secure_boxes
            .iter()
            .any(|b| segment_intersects_box(x0, y0, x1, y1, b));
    let elements = seen.cover_elements.as_deref()?;
    if touches_secure
        || seen.secure_screen_detected
        || seen.keyboard.reaches(y0)
        || takes_drags_at(elements, x0, y0)
        || takes_drags_at(elements, x, y)
        || !same_surface(elements, (x0, y0), (x, y))
        || (sideways && !pages_sideways(elements, (x0, y0), (x, y)))
    {
        return None;
    }
    Some((x, y, left))
}

fn at(elements: &[CoverElement], x: f64, y: f64) -> impl Iterator<Item = &CoverElement> {
    elements.iter().filter(move |e| e.contains(x, y))
}

fn area(b: &BoundingBox) -> f64 {
    b.width * b.height
}

/// The innermost element at a point; of two equal ones the later, which is drawn on top.
fn innermost(elements: &[CoverElement], x: f64, y: f64) -> Option<&CoverElement> {
    at(elements, x, y).reduce(|best, e| {
        if area(&e.bounds) <= area(&best.bounds) {
            e
        } else {
            best
        }
    })
}

/// Something here follows the finger itself, so where the finger lands matters.
fn takes_drags_at(elements: &[CoverElement], x: f64, y: f64) -> bool {
    at(elements, x, y).any(|e| takes_drags(&e.plain_role()))
}

fn takes_drags(role: &str) -> bool {
    [
        "slider",
        "seekbar",
        "switch",
        "toggle",
        "stepper",
        "picker",
        "scrollbar",
        "handle",
        "grabber",
        "map",
        "canvas",
        "mtkview",
        "key",
    ]
    .iter()
    .any(|part| role.contains(part))
}

fn scrolls(role: &str) -> bool {
    [
        "scroll",
        "table",
        "collection",
        "list",
        "grid",
        "webview",
        "webarea",
        "recycler",
    ]
    .iter()
    .any(|part| role.contains(part))
}

/// Both points lie in one scrolling area, on rows of one list, or on the same element.
fn same_surface(elements: &[CoverElement], from: (f64, f64), to: (f64, f64)) -> bool {
    if at(elements, from.0, from.1).any(|e| scrolls(&e.plain_role()) && e.contains(to.0, to.1)) {
        return true;
    }
    let rows = at(elements, from.0, from.1).any(|a| {
        at(elements, to.0, to.1).any(|b| {
            a.ref_id != b.ref_id
                && a.plain_role() == b.plain_role()
                && (a.bounds.x - b.bounds.x).abs() <= ROW_SLACK
                && (a.bounds.width - b.bounds.width).abs() <= ROW_SLACK
        })
    });
    let inner = |(x, y)| innermost(elements, x, y).map(|e| &e.ref_id);
    rows || (inner(from).is_some() && inner(from) == inner(to))
}

/// Both points lie in an area that shows it scrolls sideways, because something in it runs past its
/// side, and on no row of a list. On a row, a start moved off the edge turns "back" into an action
/// of that row, such as archive.
fn pages_sideways(elements: &[CoverElement], from: (f64, f64), to: (f64, f64)) -> bool {
    let is_list = |e: &CoverElement| {
        let role = e.plain_role();
        ["table", "list", "recycler", "row"]
            .iter()
            .any(|part| role.contains(part))
    };
    if at(elements, from.0, from.1).any(is_list) || at(elements, to.0, to.1).any(is_list) {
        return false;
    }
    at(elements, from.0, from.1)
        .filter(|area| scrolls(&area.plain_role()) && area.contains(to.0, to.1))
        .any(|area| {
            let (a, right) = (&area.bounds, area.bounds.x + area.bounds.width);
            elements.iter().any(|e| {
                let b = &e.bounds;
                let level = b.y >= a.y - ROW_SLACK && b.y + b.height <= a.y + a.height + ROW_SLACK;
                let inside = b.x < right && b.x + b.width > a.x;
                let past = b.x + b.width > right + ROW_SLACK || b.x < a.x - ROW_SLACK;
                level && inside && past && b.y <= from.1 && b.y + b.height >= from.1
            })
        })
}

/// What lies under the start: its ref, role and kind, never its text.
fn started_on(seen: &CachedObservationGuard, x: f64, y: f64) -> Option<Value> {
    let under = innermost(seen.cover_elements.as_deref()?, x, y);
    if seen.keyboard.reaches(y) {
        return Some(json!({ "kind": "keyboard" }));
    }
    let under = under.filter(|e| !e.is_secure)?;
    let role = under.plain_role();
    let control = takes_drags(&role)
        || ["button", "field", "edit", "tab"]
            .iter()
            .any(|part| role.contains(part) && !scrolls(&role));
    Some(json!({
        "ref": under.ref_id,
        "role": under.role,
        "kind": if control { "control" } else { "content" },
    }))
}

#[cfg(test)]
#[path = "swipe_start_tests.rs"]
mod tests;
