//! Port of v1 apps/server/src/screenCode/DesktopTargetPoints.ts @ 916b5ccc1b2: desktop pointer
//! coordinate resolution: converts macOS points and drag endpoints to window_points with
//! window_basis. On Linux and Windows, click, right-click, drag, scroll and move_cursor take
//! screenshot pixels sent with the driver's basis id for that capture, which the driver checks
//! at dispatch.
//!
//! pointerStateFor, which only copies a bound window's fields, is a struct literal here, and the
//! host says whether it is macOS (v1 read HostProcess's platform). Ids are minted by the caller.
//! Proven against v1 by golden_tests.rs.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::frames::{ElementFrames, Placed, Rect, same_rect};
use super::observations::js_number;
use crate::cua::js::{js_number_string, js_round, js_to_fixed1, js_trim};
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};

#[derive(Debug, Clone, PartialEq)]
pub struct ScreenshotBasis {
    pub region_id: String,
    pub basis: Rect,
    pub pixel_width: f64,
    pub pixel_height: f64,
    pub scale: f64,
    pub capture_id: Option<String>,
    /// The driver's window basis id for these pixels, sent with a point click off macOS.
    pub point_basis: Option<String>,
    /// Why the capture has no usable basis: the driver's reason, or GOAT's when it does not fit.
    pub point_basis_missing: Option<String>,
    /// The picture the agent was given, when it is not the capture one to one. Everything above
    /// counts in capture pixels.
    pub delivered: Option<super::shot_delivery::Delivered>,
}

const POINTER_METHODS: [&str; 5] = ["click", "right_click", "drag", "scroll", "move_cursor"];
pub const RESTARTED_POINTS: &str =
    "The driver restarted; take a new screenshot before using [x, y] pixels.";
/// Tools whose driver results carry a dispatch point and hit (cua-driver POINTER_RESULT_TOOLS).
const POINTER_RESULT_TOOLS: [&str; 6] = [
    "click",
    "right_click",
    "drag",
    "scroll",
    "move_cursor",
    "double_click",
];
const MOVED_WINDOW: &str = "The window moved or resized since it was read; observe again and use the new { window: [x, y] } window points (or [x, y] pixels from a new screenshot).";
const MOVED_DRAG: &str = "The window moved since it was read; observe it again.";
const UNSUPPORTED_NON_MAC_POINTS: &str = "On Linux and Windows this action does not take points. click, right-click, drag, scroll and move_cursor take [x, y] pixels of a screenshot whose window position the driver proved; pass an element number from observe() for anything else.";
const NON_MAC_WINDOW_POINTS: &str = "On Linux and Windows { window: [x, y] } points are unavailable; click [x, y] pixels of a screenshot, or pass an element number from observe().";
const NO_SCREENSHOT: &str =
    "That screenshot is gone; take a new screenshot and click its [x, y] pixels. Nothing was sent.";
const COORDS_FINITE: &str = "Point coordinates must be finite numbers.";

fn boxed(code: &'static str, next_step: impl Into<String>) -> Box<ScreenRunError> {
    Box::new(fail(code, next_step))
}

fn no_basis(reason: &str) -> ScreenRunError {
    // Basis reasons a new screenshot cannot fix: the driver cannot prove where the pixels sit.
    if reason == "none" || reason == "no_proven_origin" {
        fail(
            "unsupported",
            "This computer's driver did not prove where the window was when it took that screenshot, so its pixels cannot be clicked; pass an element number from observe(). Nothing was sent.",
        )
    } else {
        fail(
            "stale_reference",
            format!(
                "That screenshot's window position cannot be checked ({reason}); take a new screenshot and click its [x, y] pixels. Nothing was sent."
            ),
        )
    }
}

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}
fn finite(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite())
}
fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 {
        js_number_string(n)
    } else {
        js_to_fixed1(n)
    }
}
/// A key the call names (a JSON null counts: v1 tests args[key] !== undefined).
fn given(args: &Map<String, Value>, key: &str) -> bool {
    args.contains_key(key)
}
fn rect_json(r: Rect) -> Value {
    json!({"x": js_number(r.x), "y": js_number(r.y), "w": js_number(r.w), "h": js_number(r.h)})
}

fn format_pixel_out_of_bounds(
    px: f64,
    py: f64,
    wx: f64,
    wy: f64,
    shot: &ScreenshotBasis,
) -> String {
    format!(
        "Screenshot pixel ({}, {}) px at scale {}x maps to ({}, {}) pt, which is outside the {}×{} px ({}×{} pt) window. Nothing was sent.",
        fmt_num(px),
        fmt_num(py),
        fmt_num(shot.scale),
        js_to_fixed1(wx),
        js_to_fixed1(wy),
        js_number_string(shot.pixel_width),
        js_number_string(shot.pixel_height),
        js_number_string(js_round(shot.basis.w)),
        js_number_string(js_round(shot.basis.h)),
    )
}

fn format_window_point_out_of_bounds(wx: f64, wy: f64, basis: Rect) -> String {
    format!(
        "Window point ({}, {}) pt is outside the {}×{} pt window. Nothing was sent.",
        js_to_fixed1(wx),
        js_to_fixed1(wy),
        js_number_string(js_round(basis.w)),
        js_number_string(js_round(basis.h)),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointsStale {
    Input,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Element,
    Points,
    Nothing,
}

impl Needs {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Element => "element",
            Self::Points => "points",
            Self::Nothing => "nothing",
        }
    }
}

/// v1 PointResolutionState.
pub struct PointResolutionState<'a> {
    pub is_mac: bool,
    pub points_stale: Option<PointsStale>,
    pub frames: Option<&'a ElementFrames>,
    pub frames_basis: Option<Rect>,
    pub window_bounds: Option<Rect>,
    pub screenshots: Option<&'a HashMap<String, ScreenshotBasis>>,
    pub latest_screenshot: Option<&'a ScreenshotBasis>,
    pub resolve_token: &'a dyn Fn(&Map<String, Value>) -> Option<String>,
}

impl PointResolutionState<'_> {
    fn shot(&self, region_id: Option<&str>) -> Option<&ScreenshotBasis> {
        match region_id {
            Some(id) => self.screenshots.and_then(|s| s.get(id)),
            None => self.latest_screenshot,
        }
    }
}

fn usable(shot: Option<&ScreenshotBasis>) -> Option<&ScreenshotBasis> {
    shot.filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
}

/// A click or right-click at screenshot pixels off macOS: the pixels go unchanged with the basis id
/// of the capture they count in, and the driver refuses them unsent if the window moved since.
fn click_at_basis(
    args: &Map<String, Value>,
    forwarded: &mut Map<String, Value>,
    state: &PointResolutionState<'_>,
) -> Result<PointerOk, Box<ScreenRunError>> {
    forwarded.remove("coordinate_space");
    forwarded.remove("window_basis");
    forwarded.remove("capture_id");
    if given(args, "coordinate_space") || given(args, "window_basis") {
        return Err(boxed("unsupported", NON_MAC_WINDOW_POINTS));
    }
    let extra = ["from_x", "from_y", "to_x", "to_y"]
        .iter()
        .any(|k| given(args, k));
    let (Some(px), Some(py)) = (finite(args.get("x")), finite(args.get("y"))) else {
        return Err(boxed("invalid_argument", COORDS_FINITE));
    };
    if extra {
        return Err(boxed("invalid_argument", COORDS_FINITE));
    }
    if state.points_stale == Some(PointsStale::Restart) {
        return Err(boxed("stale_reference", RESTARTED_POINTS));
    }
    let Some(shot) = usable(state.shot(string(args.get("regionId")))) else {
        return Err(boxed("stale_reference", NO_SCREENSHOT));
    };
    let Some(point_basis) = &shot.point_basis else {
        return Err(Box::new(no_basis(
            shot.point_basis_missing.as_deref().unwrap_or("none"),
        )));
    };
    if px < 0.0 || py < 0.0 || px >= shot.pixel_width || py >= shot.pixel_height {
        return Err(boxed(
            "invalid_argument",
            format!(
                "Screenshot pixel ({}, {}) is outside the {}×{} px screenshot. Nothing was sent.",
                fmt_num(px),
                fmt_num(py),
                js_number_string(shot.pixel_width),
                js_number_string(shot.pixel_height)
            ),
        ));
    }
    forwarded.insert("snapshot_id".into(), json!(point_basis));
    Ok(PointerOk {
        window_point: None,
        needs: Needs::Points,
    })
}

fn non_mac_rejects_window_space(args: &Map<String, Value>) -> Result<(), Box<ScreenRunError>> {
    if given(args, "coordinate_space") || given(args, "window_basis") {
        Err(boxed("unsupported", NON_MAC_WINDOW_POINTS))
    } else {
        Ok(())
    }
}

fn non_mac_shot<'a>(
    args: &Map<String, Value>,
    state: &'a PointResolutionState<'_>,
) -> Result<&'a ScreenshotBasis, Box<ScreenRunError>> {
    if state.points_stale == Some(PointsStale::Restart) {
        return Err(boxed("stale_reference", RESTARTED_POINTS));
    }
    let Some(shot) = usable(state.shot(string(args.get("regionId")))) else {
        return Err(boxed("stale_reference", NO_SCREENSHOT));
    };
    if shot.point_basis.is_none() {
        return Err(Box::new(no_basis(
            shot.point_basis_missing.as_deref().unwrap_or("none"),
        )));
    }
    Ok(shot)
}

fn pixel_inside(px: f64, py: f64, shot: &ScreenshotBasis) -> Result<(), Box<ScreenRunError>> {
    if px < 0.0 || py < 0.0 || px >= shot.pixel_width || py >= shot.pixel_height {
        return Err(boxed(
            "invalid_argument",
            format!(
                "Screenshot pixel ({}, {}) is outside the {}x{} px screenshot. Nothing was sent.",
                fmt_num(px),
                fmt_num(py),
                js_number_string(shot.pixel_width),
                js_number_string(shot.pixel_height)
            ),
        ));
    }
    Ok(())
}

fn stamp_shot(forwarded: &mut Map<String, Value>, shot: &ScreenshotBasis) {
    forwarded.remove("coordinate_space");
    forwarded.remove("window_basis");
    forwarded.remove("capture_id");
    if let Some(basis) = &shot.point_basis {
        forwarded.insert("snapshot_id".into(), json!(basis));
    }
}

fn non_mac_scroll_center(
    args: &Map<String, Value>,
    forwarded: &mut Map<String, Value>,
    state: &PointResolutionState<'_>,
) -> Result<PointerOk, Box<ScreenRunError>> {
    non_mac_rejects_window_space(args)?;
    let shot = non_mac_shot(args, state)?;
    let cx = (shot.pixel_width / 2.0).floor();
    let cy = (shot.pixel_height / 2.0).floor();
    forwarded.insert("x".into(), js_number(cx));
    forwarded.insert("y".into(), js_number(cy));
    stamp_shot(forwarded, shot);
    Ok(PointerOk {
        window_point: None,
        needs: Needs::Points,
    })
}

fn non_mac_drag_pixels(
    args: &Map<String, Value>,
    forwarded: &mut Map<String, Value>,
    state: &PointResolutionState<'_>,
) -> Result<PointerOk, Box<ScreenRunError>> {
    non_mac_rejects_window_space(args)?;
    let (Some(fx), Some(fy), Some(tx), Some(ty)) = (
        finite(args.get("from_x")),
        finite(args.get("from_y")),
        finite(args.get("to_x")),
        finite(args.get("to_y")),
    ) else {
        return Err(boxed("invalid_argument", COORDS_FINITE));
    };
    let shot = non_mac_shot(args, state)?;
    pixel_inside(fx, fy, shot)?;
    pixel_inside(tx, ty, shot)?;
    stamp_shot(forwarded, shot);
    Ok(PointerOk {
        window_point: None,
        needs: Needs::Points,
    })
}

fn non_mac_drag_ends(
    args: &Map<String, Value>,
    forwarded: &mut Map<String, Value>,
    state: &PointResolutionState<'_>,
) -> Result<PointerOk, Box<ScreenRunError>> {
    let (Some(from_end), Some(to_end)) = (object(args.get("fromEnd")), object(args.get("toEnd")))
    else {
        return Err(boxed("invalid_argument", OBSERVE_AND_RETRY));
    };
    if from_end.contains_key("elementRef") || to_end.contains_key("elementRef") {
        return Err(boxed("unsupported", UNSUPPORTED_NON_MAC_POINTS));
    }
    for end in [from_end, to_end] {
        if end.get("coordinate_space").and_then(Value::as_str) == Some("window_points") {
            return Err(boxed("unsupported", NON_MAC_WINDOW_POINTS));
        }
    }
    let (Some(fx), Some(fy)) = (finite(from_end.get("x")), finite(from_end.get("y"))) else {
        return Err(boxed("invalid_argument", COORDS_FINITE));
    };
    let (Some(tx), Some(ty)) = (finite(to_end.get("x")), finite(to_end.get("y"))) else {
        return Err(boxed("invalid_argument", COORDS_FINITE));
    };
    let shot = non_mac_shot(args, state)?;
    pixel_inside(fx, fy, shot)?;
    pixel_inside(tx, ty, shot)?;
    forwarded.insert("from_x".into(), js_number(fx));
    forwarded.insert("from_y".into(), js_number(fy));
    forwarded.insert("to_x".into(), js_number(tx));
    forwarded.insert("to_y".into(), js_number(ty));
    stamp_shot(forwarded, shot);
    Ok(PointerOk {
        window_point: None,
        needs: Needs::Points,
    })
}

struct Endpoint {
    x: f64,
    y: f64,
    basis: Rect,
    needs: Needs,
}

fn resolve_endpoint(
    end: &Map<String, Value>,
    state: &PointResolutionState<'_>,
) -> Result<Endpoint, Box<ScreenRunError>> {
    if let Some(element) = object(end.get("elementRef")) {
        let Some(token) = (state.resolve_token)(element) else {
            return Err(boxed("stale_reference", OBSERVE_AND_RETRY));
        };
        let placed: Option<&Placed> = state.frames.and_then(|f| f.get(&token));
        let (Some(placed), Some(basis)) = (placed, state.frames_basis) else {
            return Err(boxed("stale_reference", MOVED_DRAG));
        };
        if basis.w <= 0.0 || basis.h <= 0.0 {
            return Err(boxed("stale_reference", MOVED_DRAG));
        }
        return Ok(Endpoint {
            x: placed.frame.x + placed.frame.w / 2.0 - basis.x,
            y: placed.frame.y + placed.frame.h / 2.0 - basis.y,
            basis,
            needs: Needs::Element,
        });
    }
    let (Some(x), Some(y)) = (finite(end.get("x")), finite(end.get("y"))) else {
        return Err(boxed("invalid_argument", OBSERVE_AND_RETRY));
    };
    if end.get("coordinate_space").and_then(Value::as_str) == Some("window_points") {
        let Some(basis) = state
            .frames_basis
            .or(state.window_bounds)
            .filter(|b| b.w > 0.0 && b.h > 0.0)
        else {
            return Err(boxed("stale_reference", MOVED_WINDOW));
        };
        if x < 0.0 || y < 0.0 || x > basis.w || y > basis.h {
            return Err(boxed(
                "invalid_argument",
                format_window_point_out_of_bounds(x, y, basis),
            ));
        }
        return Ok(Endpoint {
            x,
            y,
            basis,
            needs: Needs::Nothing,
        });
    }
    if state.points_stale == Some(PointsStale::Restart) {
        return Err(boxed("stale_reference", RESTARTED_POINTS));
    }
    let Some(shot) = usable(state.shot(string(end.get("regionId")))) else {
        return Err(boxed("stale_reference", MOVED_WINDOW));
    };
    let wx = (x * shot.basis.w) / shot.pixel_width;
    let wy = (y * shot.basis.h) / shot.pixel_height;
    if x < 0.0
        || y < 0.0
        || x >= shot.pixel_width
        || y >= shot.pixel_height
        || wx < 0.0
        || wy < 0.0
        || wx > shot.basis.w
        || wy > shot.basis.h
    {
        return Err(boxed(
            "invalid_argument",
            format_pixel_out_of_bounds(x, y, wx, wy, shot),
        ));
    }
    Ok(Endpoint {
        x: wx,
        y: wy,
        basis: shot.basis,
        needs: Needs::Points,
    })
}

fn combine_needs(a: Needs, b: Needs) -> Needs {
    if a == Needs::Element || b == Needs::Element {
        Needs::Element
    } else if a == Needs::Points || b == Needs::Points {
        Needs::Points
    } else {
        Needs::Nothing
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerOk {
    pub window_point: Option<(f64, f64)>,
    pub needs: Needs,
}

fn clear_points(forwarded: &mut Map<String, Value>) {
    for key in [
        "x",
        "y",
        "from_x",
        "from_y",
        "to_x",
        "to_y",
        "coordinate_space",
        "window_basis",
    ] {
        forwarded.remove(key);
    }
}

/// Resolves pointer coordinates on forwarded desktop input arguments, returning the window point
/// used and whether the call depends on an element or screenshot from the current driver.
pub fn apply_desktop_pointer_args(
    method: &str,
    args: &Map<String, Value>,
    forwarded: &mut Map<String, Value>,
    state: &PointResolutionState<'_>,
) -> Result<PointerOk, Box<ScreenRunError>> {
    for key in ["regionId", "fromEnd", "toEnd", "scrollCenter"] {
        forwarded.remove(key);
    }
    const COORD_KEYS: [&str; 6] = ["x", "y", "from_x", "from_y", "to_x", "to_y"];
    let has_any_coord_key = COORD_KEYS.iter().any(|k| given(args, k));
    let scroll_center = args.get("scrollCenter") == Some(&Value::Bool(true));
    let has_conflict_point = scroll_center
        || has_any_coord_key
        || [
            "coordinate_space",
            "window_basis",
            "regionId",
            "fromEnd",
            "toEnd",
        ]
        .iter()
        .any(|k| given(args, k));
    if given(forwarded, "element_token") && has_conflict_point {
        clear_points(forwarded);
        return Err(boxed(
            "invalid_argument",
            "Pass either an element target or point coordinates, not both.",
        ));
    }
    let is_mac = state.is_mac;
    let ok = |window_point, needs| {
        Ok(PointerOk {
            window_point,
            needs,
        })
    };
    let all_coords_finite = COORD_KEYS
        .iter()
        .all(|k| !given(args, k) || finite(args.get(*k)).is_some());

    if !POINTER_METHODS.contains(&method) {
        forwarded.remove("coordinate_space");
        forwarded.remove("window_basis");
        if !has_any_coord_key
            && !given(args, "coordinate_space")
            && !given(args, "window_basis")
            && !given(args, "regionId")
        {
            return ok(None, Needs::Nothing);
        }
        if !is_mac {
            return Err(boxed("unsupported", UNSUPPORTED_NON_MAC_POINTS));
        }
        let has_point =
            finite(args.get("x")).is_some() && finite(args.get("y")).is_some() && all_coords_finite;
        if !has_point {
            return Err(boxed("invalid_argument", COORDS_FINITE));
        }
        if state.points_stale == Some(PointsStale::Restart) {
            return Err(boxed("stale_reference", RESTARTED_POINTS));
        }
        return ok(None, Needs::Points);
    }

    let has_top_level_point_args = has_any_coord_key
        || given(args, "coordinate_space")
        || given(args, "window_basis")
        || given(args, "regionId");
    let ends = given(args, "fromEnd") || given(args, "toEnd");
    if (scroll_center && (has_top_level_point_args || ends)) || (ends && has_top_level_point_args) {
        clear_points(forwarded);
        return Err(boxed(
            "invalid_argument",
            "Pass either scrollCenter, drag endpoints, or point coordinates, not a combination.",
        ));
    }

    if method == "drag" && ends {
        if !is_mac {
            return non_mac_drag_ends(args, forwarded, state);
        }
        let (Some(from_end), Some(to_end)) =
            (object(args.get("fromEnd")), object(args.get("toEnd")))
        else {
            return Err(boxed("invalid_argument", OBSERVE_AND_RETRY));
        };
        let from = resolve_endpoint(from_end, state)?;
        let to = resolve_endpoint(to_end, state)?;
        if !same_rect(from.basis, to.basis) {
            return Err(boxed("stale_reference", MOVED_WINDOW));
        }
        forwarded.insert("from_x".into(), js_number(from.x));
        forwarded.insert("from_y".into(), js_number(from.y));
        forwarded.insert("to_x".into(), js_number(to.x));
        forwarded.insert("to_y".into(), js_number(to.y));
        forwarded.insert("coordinate_space".into(), json!("window_points"));
        forwarded.insert("window_basis".into(), rect_json(from.basis));
        return ok(Some((to.x, to.y)), combine_needs(from.needs, to.needs));
    }

    if method == "scroll" && !is_mac && !given(forwarded, "element_token") {
        let has_pixels = finite(args.get("x")).is_some() && finite(args.get("y")).is_some();
        if !has_pixels && !scroll_center {
            return Err(boxed("unsupported", UNSUPPORTED_NON_MAC_POINTS));
        }
    }

    if method == "scroll" && scroll_center {
        if !is_mac {
            return non_mac_scroll_center(args, forwarded, state);
        }
        let Some(basis) = state
            .frames_basis
            .or(state.window_bounds)
            .filter(|b| b.w > 0.0 && b.h > 0.0)
        else {
            return Err(boxed("stale_reference", MOVED_WINDOW));
        };
        let cx = (basis.w / 2.0).floor();
        let cy = (basis.h / 2.0).floor();
        forwarded.insert("x".into(), js_number(cx));
        forwarded.insert("y".into(), js_number(cy));
        forwarded.insert("coordinate_space".into(), json!("window_points"));
        forwarded.insert("window_basis".into(), rect_json(basis));
        return ok(Some((cx, cy)), Needs::Nothing);
    }

    let xy = finite(args.get("x")).zip(finite(args.get("y")));
    let drag_xy = (
        finite(args.get("from_x")),
        finite(args.get("from_y")),
        finite(args.get("to_x")),
        finite(args.get("to_y")),
    );
    let drag_xy = match drag_xy {
        (Some(a), Some(b), Some(c), Some(d)) => Some((a, b, c, d)),
        _ => None,
    };
    if !has_top_level_point_args {
        return ok(None, Needs::Nothing);
    }

    if !is_mac {
        if matches!(method, "click" | "right_click" | "move_cursor" | "scroll") {
            return click_at_basis(args, forwarded, state);
        }
        if method == "drag" {
            return non_mac_drag_pixels(args, forwarded, state);
        }
        forwarded.remove("coordinate_space");
        forwarded.remove("window_basis");
        return Err(boxed("unsupported", UNSUPPORTED_NON_MAC_POINTS));
    }

    if !all_coords_finite
        || (if method == "drag" {
            drag_xy.is_none()
        } else {
            xy.is_none()
        })
    {
        return Err(boxed("invalid_argument", COORDS_FINITE));
    }

    if args.get("coordinate_space").and_then(Value::as_str) == Some("window_points") {
        let Some(basis) = state
            .frames_basis
            .or(state.window_bounds)
            .filter(|b| b.w > 0.0 && b.h > 0.0)
        else {
            return Err(boxed("stale_reference", MOVED_WINDOW));
        };
        let outside = |wx: f64, wy: f64| wx < 0.0 || wy < 0.0 || wx > basis.w || wy > basis.h;
        if let Some((wx, wy)) = xy
            && outside(wx, wy)
        {
            return Err(boxed(
                "invalid_argument",
                format_window_point_out_of_bounds(wx, wy, basis),
            ));
        }
        if let Some((fx, fy, tx, ty)) = drag_xy {
            for (wx, wy) in [(fx, fy), (tx, ty)] {
                if outside(wx, wy) {
                    return Err(boxed(
                        "invalid_argument",
                        format_window_point_out_of_bounds(wx, wy, basis),
                    ));
                }
            }
        }
        forwarded.insert("coordinate_space".into(), json!("window_points"));
        forwarded.insert("window_basis".into(), rect_json(basis));
        return ok(xy, Needs::Nothing);
    }

    if state.points_stale == Some(PointsStale::Restart) {
        return Err(boxed("stale_reference", RESTARTED_POINTS));
    }

    let region_id = string(args.get("regionId"));
    let shot = state.shot(region_id);
    if region_id.is_some() && usable(shot).is_none() {
        return Err(boxed("stale_reference", MOVED_WINDOW));
    }
    if let Some(shot) = usable(shot) {
        let to_window = |px: f64, py: f64| {
            (
                (px * shot.basis.w) / shot.pixel_width,
                (py * shot.basis.h) / shot.pixel_height,
            )
        };
        let outside = |px: f64, py: f64, wx: f64, wy: f64| {
            px < 0.0
                || py < 0.0
                || px >= shot.pixel_width
                || py >= shot.pixel_height
                || wx < 0.0
                || wy < 0.0
                || wx > shot.basis.w
                || wy > shot.basis.h
        };
        if let Some((px, py)) = xy {
            let (wx, wy) = to_window(px, py);
            if outside(px, py, wx, wy) {
                return Err(boxed(
                    "invalid_argument",
                    format_pixel_out_of_bounds(px, py, wx, wy, shot),
                ));
            }
            forwarded.insert("x".into(), js_number(wx));
            forwarded.insert("y".into(), js_number(wy));
            forwarded.insert("coordinate_space".into(), json!("window_points"));
            forwarded.insert("window_basis".into(), rect_json(shot.basis));
            return ok(Some((wx, wy)), Needs::Points);
        }
        if let Some((fpx, fpy, tpx, tpy)) = drag_xy {
            let (fx, fy) = to_window(fpx, fpy);
            let (tx, ty) = to_window(tpx, tpy);
            for (px, py, wx, wy) in [(fpx, fpy, fx, fy), (tpx, tpy, tx, ty)] {
                if outside(px, py, wx, wy) {
                    return Err(boxed(
                        "invalid_argument",
                        format_pixel_out_of_bounds(px, py, wx, wy, shot),
                    ));
                }
            }
            forwarded.insert("from_x".into(), js_number(fx));
            forwarded.insert("from_y".into(), js_number(fy));
            forwarded.insert("to_x".into(), js_number(tx));
            forwarded.insert("to_y".into(), js_number(ty));
            forwarded.insert("coordinate_space".into(), json!("window_points"));
            forwarded.insert("window_basis".into(), rect_json(shot.basis));
            return ok(Some((tx, ty)), Needs::Points);
        }
    }
    ok(None, Needs::Points)
}

fn finite_point(value: Option<&Map<String, Value>>) -> Option<(f64, f64)> {
    let value = value?;
    Some((finite(value.get("x"))?, finite(value.get("y"))?))
}
fn non_blank(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|s| !js_trim(s).is_empty())
}

/// The driver's dispatch-time hit in observation terms; never guessed from cached frames.
fn observed_hit(value: Option<&Value>) -> Value {
    let hit = object(value);
    let role = non_blank(hit.and_then(|h| h.get("role")));
    let name = non_blank(hit.and_then(|h| h.get("label")));
    let id = non_blank(hit.and_then(|h| h.get("identifier")));
    // hit.index counts in the snapshot the driver's route used, which the reply does not name, so
    // it cannot be matched to an observe number.
    if role.is_none() && name.is_none() && id.is_none() {
        return Value::Null;
    }
    let mut out = Map::new();
    for (key, value) in [("role", role), ("name", name), ("id", id)] {
        if let Some(value) = value {
            out.insert(key.into(), json!(value));
        }
    }
    Value::Object(out)
}

/// Gives a pointer tool's result GOAT's point and hit: the driver's point when it is in window
/// points, else the window point GOAT sent, else none (other spaces have no basis here). Without a
/// tool, a result counts as a pointer's when GOAT sent a window point or the driver reported
/// either. None when the result is not a pointer's and stays as it is.
pub fn annotate_pointer_value(
    value: Option<&Value>,
    window_point: Option<(f64, f64)>,
    tool: Option<&str>,
) -> Option<Value> {
    let current = object(value);
    let pointer = match tool {
        None => {
            window_point.is_some()
                || current.is_some_and(|c| c.contains_key("point") || c.contains_key("hit"))
        }
        Some(tool) => POINTER_RESULT_TOOLS.contains(&tool),
    };
    if !pointer {
        return None;
    }
    let mut rest = current.cloned().unwrap_or_default();
    let driver_point = rest.remove("point");
    let hit = rest.remove("hit");
    let reported = object(driver_point.as_ref());
    let space = match reported.and_then(|r| r.get("coordinate_space")) {
        Some(v) if !v.is_null() => Some(v),
        _ => reported.and_then(|r| r.get("unit")),
    };
    let point = if space.and_then(Value::as_str) == Some("window_points") {
        finite_point(reported)
    } else {
        None
    }
    .or(window_point);
    if let Some((x, y)) = point {
        rest.insert(
            "point".into(),
            json!({"x": js_number(x), "y": js_number(y), "unit": "window_points"}),
        );
    }
    rest.insert("hit".into(), observed_hit(hit.as_ref()));
    Some(Value::Object(rest))
}

/// The window basis held by a tree read: its root window frame when present, else known bounds.
pub fn tree_window_basis(frames: &ElementFrames, window_bounds: Option<Rect>) -> Option<Rect> {
    frames
        .iter()
        .find_map(|(_, placed)| placed.window)
        .or(window_bounds)
}

/// v1 ComputerUsePrimitiveReply["image"]: the delivered picture and its pixel size.
#[derive(Debug, Clone, PartialEq)]
pub struct ImagePart {
    pub width: f64,
    pub height: f64,
    pub mime_type: String,
    pub bytes: String,
}

/// The driver's window basis for a capture, accepted only when it counts the delivered image's
/// pixels for the bound window; otherwise why there is none.
fn point_basis_of(
    state: &Map<String, Value>,
    width: f64,
    height: f64,
    window: Option<(i64, u64)>,
) -> Result<String, String> {
    let Some(basis) = object(state.get("window_basis")) else {
        return Err(string(state.get("basis_unavailable_reason"))
            .unwrap_or("none")
            .to_owned());
    };
    let Some(id) = string(basis.get("snapshot_id")) else {
        return Err("none".to_owned());
    };
    let number = |key: &str| basis.get(key).and_then(Value::as_f64);
    if number("capture_width") != Some(width) || number("capture_height") != Some(height) {
        return Err("capture_size_mismatch".to_owned());
    }
    if let Some((pid, window_id)) = window
        && (number("pid") != Some(pid as f64) || number("window_id") != Some(window_id as f64))
    {
        return Err("other_window".to_owned());
    }
    Ok(id.to_owned())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScreenshotCapture {
    /// v1 ScreenImageMetadata.
    pub metadata: Value,
    /// v1 ScreenImage: the metadata and the bytes.
    pub image: Value,
    pub shot_basis: ScreenshotBasis,
}

pub struct ScreenshotInput<'a> {
    pub call_id: u64,
    pub target_id: &'a str,
    pub observation_id: &'a str,
    pub state: &'a Map<String, Value>,
    pub image_part: Option<&'a ImagePart>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// The bound window (pid, window id); a driver basis for another window is not used.
    pub window: Option<(i64, u64)>,
}

/// Builds screenshot metadata, image payload and window-point basis from a driver capture reply.
pub fn build_screenshot_capture(
    input: ScreenshotInput<'_>,
    next_id: &mut dyn FnMut() -> String,
) -> Option<ScreenshotCapture> {
    let image_part = input.image_part?;
    let width = input.width.filter(|w| *w != 0.0 && !w.is_nan())?;
    let height = input.height.filter(|h| *h != 0.0 && !h.is_nan())?;
    if image_part.width != width || image_part.height != height {
        return None;
    }
    let state = input.state;
    let bounds = object(state.get("window_bounds"));
    let bound = |key: &str| bounds.and_then(|b| b.get(key)).and_then(Value::as_f64);
    let region_width = bound("width").filter(|w| *w > 0.0).unwrap_or(width);
    let region_height = bound("height").filter(|h| *h > 0.0).unwrap_or(height);
    let mime_type = if image_part.mime_type == "image/jpeg" {
        "image/jpeg"
    } else {
        "image/png"
    };
    let raw_backing_scale = state
        .get("screenshot_scale")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0);
    // Delivered image pixels per window point (width / regionWidth), so region.width * scale ===
    // pixelWidth even when the driver downscaled a large Retina capture to fit its image cap.
    let delivered_scale = if bound("width").is_some_and(|w| w > 0.0) {
        width / region_width
    } else {
        raw_backing_scale.unwrap_or(1.0)
    };
    let image_ref = next_id();
    let region_id = next_id();
    let x = bound("x").unwrap_or(0.0);
    let y = bound("y").unwrap_or(0.0);
    let mut metadata = Map::new();
    metadata.insert("imageRef".into(), json!(image_ref));
    metadata.insert("callId".into(), json!(input.call_id));
    metadata.insert("targetId".into(), json!(input.target_id));
    metadata.insert("observationId".into(), json!(input.observation_id));
    metadata.insert("regionId".into(), json!(region_id));
    metadata.insert(
        "region".into(),
        json!({
            "kind": "window", "x": js_number(x), "y": js_number(y),
            "width": js_number(region_width), "height": js_number(region_height),
        }),
    );
    metadata.insert("pixelWidth".into(), js_number(width));
    metadata.insert("pixelHeight".into(), js_number(height));
    metadata.insert("scale".into(), js_number(delivered_scale));
    if let Some(scale) = raw_backing_scale {
        metadata.insert("backingScale".into(), js_number(scale));
    }
    metadata.insert(
        "pointsPerPixel".into(),
        json!({"x": js_number(region_width / width), "y": js_number(region_height / height)}),
    );
    metadata.insert("mimeType".into(), json!(mime_type));
    let basis = point_basis_of(state, width, height, input.window);
    let shot_basis = ScreenshotBasis {
        region_id,
        basis: Rect {
            x,
            y,
            w: region_width,
            h: region_height,
        },
        pixel_width: width,
        pixel_height: height,
        scale: delivered_scale,
        capture_id: string(state.get("capture_id")).map(str::to_owned),
        point_basis: basis.as_ref().ok().cloned(),
        point_basis_missing: basis.err(),
        delivered: None,
    };
    let mut image = metadata.clone();
    image.insert("bytes".into(), json!(image_part.bytes));
    Some(ScreenshotCapture {
        metadata: Value::Object(metadata),
        image: Value::Object(image),
        shot_basis,
    })
}
