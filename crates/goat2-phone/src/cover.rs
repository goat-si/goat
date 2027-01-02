//! Recheck AX tap refusals (`target_covered`, `occluded_by_higher_window`,
//! `target_obscured_by_ime`). Ignore ordinary overlap. Reject ambiguous or invalid refs, disabled
//! or secure targets, degenerate bounds, unsafe trees and secure center covers.

use serde_json::Value;

use crate::protocol::BoundingBox;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CoverElement {
    pub ref_id: String,
    pub role: String,
    pub label: String,
    pub bounds: BoundingBox,
    pub enabled: bool,
    pub is_secure: bool,
    pub focused: bool,
    /// iOS mirrors a read-only value as a colocated label. Editors use labels for names.
    pub mirrored_text: bool,
    /// A view a photo picker draws in that says it is not secure.
    pub picker_host: bool,
}

impl CoverElement {
    pub(crate) fn contains(&self, x: f64, y: f64) -> bool {
        contains_point(&self.bounds, x, y)
    }

    pub(crate) fn plain_role(&self) -> String {
        norm(&self.role)
    }
}

/// GOAT's verdict on a ref tap the sidecar refused with an AX cover/occlusion error.
#[derive(Debug, Clone, PartialEq)]
pub enum CoverRecheck {
    /// Tap `(x, y)` only with a clear center. Record ignored non-secure roles in tree order.
    Clear {
        x: f64,
        y: f64,
        ignored_containers: Vec<String>,
    },
    /// A real security occluder (a secure/password element) covers the target; the refusal stands.
    Covered {
        by_ref: String,
        by_role: String,
        reason: &'static str,
    },
    /// Keep the refusal on missing or incomplete evidence or invalid targets.
    Unknown(&'static str),
}

/// Require refs, roles and bounds. Truncated trees need `surfaceAttested: true`, explicit false
/// lock, secure-screen, curtain and password flags, and no returned secure elements.
pub(crate) fn parse_cover_elements(detail: &Value) -> Option<Vec<CoverElement>> {
    let non_false = |key: &str| matches!(detail.get(key), Some(v) if v != &Value::Bool(false));
    if non_false("elementsMalformed") {
        return None;
    }
    let is_truncated = non_false("truncated") || non_false("elementsTruncated");
    if is_truncated {
        let explicitly_attested_safe = detail.get("locked") == Some(&Value::Bool(false))
            && detail.get("secureScreenDetected") == Some(&Value::Bool(false))
            && detail.get("privacyCurtainActive") == Some(&Value::Bool(false))
            && detail.get("hasPasswordField") == Some(&Value::Bool(false))
            && detail.get("surfaceAttested") == Some(&Value::Bool(true))
            && detail
                .get("surface_attested")
                .is_none_or(|v| v == &Value::Bool(true));
        if !explicitly_attested_safe {
            return None;
        }
    }
    let raw: Vec<&Value> = detail
        .get("elements")?
        .as_array()?
        .iter()
        .filter(|el| !is_boundless_picker_host(detail, el))
        .collect();
    let mut elements: Vec<CoverElement> = raw
        .iter()
        .map(|el| {
            let ref_id = el
                .get("elementRef")
                .and_then(|r| r.get("refId"))
                .or_else(|| el.get("refId"))
                .and_then(Value::as_str)?;
            let b = el.get("bounds")?;
            let num = |key: &str| b.get(key).and_then(Value::as_f64);
            Some(CoverElement {
                ref_id: ref_id.to_owned(),
                role: el.get("role")?.as_str()?.to_owned(),
                label: el
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                bounds: BoundingBox {
                    x: num("x")?,
                    y: num("y")?,
                    width: num("width")?,
                    height: num("height")?,
                },
                enabled: el.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                is_secure: el.get("isSecure").and_then(Value::as_bool).unwrap_or(false),
                focused: el
                    .get("focused")
                    .or_else(|| el.get("isFocused"))
                    .or_else(|| el.get("is_focused"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                mirrored_text: false,
                picker_host: el.get("isSecure") == Some(&Value::Bool(false))
                    && is_picker_host(&norm(el.get("role")?.as_str()?)),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    mark_mirrored_texts(&mut elements, &raw);
    if is_truncated && elements.iter().any(is_secure_element) {
        return None;
    }
    Some(elements)
}

fn mark_mirrored_texts(elements: &mut [CoverElement], raw: &[&Value]) {
    const SLACK: f64 = 2.0;
    let texts: Vec<(usize, &str, &str)> = elements
        .iter()
        .enumerate()
        .filter(|(_, el)| norm(&el.role) == "textview" && !el.is_secure && !el.focused)
        .map(|(i, _)| {
            let text = |key: &str| raw[i].get(key).and_then(Value::as_str).unwrap_or_default();
            (i, text("label").trim(), text("value").trim())
        })
        .collect();
    let same_place = |a: &BoundingBox, b: &BoundingBox| {
        [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
            .iter()
            .all(|d| d.abs() <= SLACK)
    };
    let mut mirrored = Vec::new();
    for (i, label, value) in &texts {
        for (j, other_label, other_value) in &texts {
            if i != j
                && label.is_empty()
                && other_value.is_empty()
                && !value.is_empty()
                && value == other_label
                && same_place(&elements[*i].bounds, &elements[*j].bounds)
            {
                mirrored.extend([*i, *j]);
            }
        }
    }
    for i in mirrored {
        elements[i].mirrored_text = true;
    }
}

/// Remote picker or Metal grid canvas. Cells have separate entries.
fn is_picker_host(role: &str) -> bool {
    !is_secure_role(role) && (role == "mtkview" || role.starts_with("phpicker"))
}

/// Skip a boundless picker host only if explicitly non-secure on an unlocked screen free of secure
/// content and password fields.
fn is_boundless_picker_host(detail: &Value, el: &Value) -> bool {
    let clear = |from: &Value, key: &str| from.get(key).is_none_or(|v| v == &Value::Bool(false));
    el.get("role")
        .and_then(Value::as_str)
        .is_some_and(|role| is_picker_host(&norm(role)))
        && el.get("bounds").is_none_or(Value::is_null)
        && el.get("isSecure") == Some(&Value::Bool(false))
        && clear(el, "is_secure")
        && [
            "locked",
            "secureScreenDetected",
            "hasPasswordField",
            "secureOverlay",
            "secureOverlayDetected",
        ]
        .iter()
        .all(|key| clear(detail, key))
}

/// Edge cells may extend beyond their picker. Larger targets behind it remain covered.
fn is_drawn_by_picker(target: &CoverElement, host: &CoverElement) -> bool {
    let t = &target.bounds;
    let role = norm(&target.role);
    // Any other control under the picker belongs to the app behind it.
    (role.contains("cell") || matches!(role.as_str(), "image" | "photo"))
        && host.picker_host
        && !host.is_secure
        && box_area(t) < box_area(&host.bounds)
        && overlap_area(t, &host.bounds) >= box_area(t) * 0.5
}

fn positive(b: &BoundingBox) -> bool {
    [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite()) && b.width > 0.0 && b.height > 0.0
}

fn contains_point(b: &BoundingBox, x: f64, y: f64) -> bool {
    positive(b) && x >= b.x && x <= b.x + b.width && y >= b.y && y <= b.y + b.height
}

fn is_secure_element(el: &CoverElement) -> bool {
    el.is_secure || is_secure_role(&norm(&el.role))
}

fn box_area(b: &BoundingBox) -> f64 {
    if positive(b) { b.width * b.height } else { 0.0 }
}

fn overlap_area(a: &BoundingBox, b: &BoundingBox) -> f64 {
    if !positive(a) || !positive(b) {
        return 0.0;
    }
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    if x1 > x0 && y1 > y0 {
        (x1 - x0) * (y1 - y0)
    } else {
        0.0
    }
}

fn is_passive_label_or_icon(role: &str) -> bool {
    matches!(role, "statictext" | "text" | "label" | "image" | "icon")
}

/// Partial overlap excludes enclosing ancestors and contained controls.
fn is_partial_occluder(target: &CoverElement, o: &CoverElement) -> bool {
    let t = &target.bounds;
    if !positive(&o.bounds) || encloses(&o.bounds, t) || is_drawn_by_picker(target, o) {
        return false;
    }
    if !encloses(t, &o.bounds) {
        return true;
    }
    let role = norm(&o.role);
    if is_passive_label_or_icon(&role) {
        return false;
    }
    let t_area = box_area(t);
    t_area > 0.0 && overlap_area(t, &o.bounds) >= t_area * 0.5
}

fn collect_ignored_containers_at(
    elements: &[CoverElement],
    target_index: usize,
    px: f64,
    py: f64,
) -> Vec<String> {
    let mut ignored = Vec::new();
    for (j, o) in elements.iter().enumerate() {
        if j == target_index || !contains_point(&o.bounds, px, py) {
            continue;
        }
        if !ignored.contains(&o.role) {
            ignored.push(o.role.clone());
        }
    }
    ignored
}

/// Record non-secure overlaps in `ignored_containers` without blocking taps. For a partial center
/// cover, probe inset points such as the exposed strip beside a drawer. Reject secure covers at the
/// center or proposed tap point.
pub(crate) fn recheck_ref_tap_cover(elements: &[CoverElement], target_ref: &str) -> CoverRecheck {
    let mut matches = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.ref_id == target_ref);
    let Some((ti, target)) = matches.next() else {
        return CoverRecheck::Unknown("target_not_in_snapshot");
    };
    if matches.next().is_some() {
        return CoverRecheck::Unknown("ambiguous_target_ref");
    }
    let t = &target.bounds;
    if !positive(t) {
        return CoverRecheck::Unknown("degenerate_target_bounds");
    }
    if !target.enabled || is_secure_element(target) {
        return CoverRecheck::Unknown("target_disabled_or_secure");
    }
    let (cx, cy) = t.center();

    let mut center_ignored_containers = Vec::new();
    let mut center_partial_occluders: Vec<&CoverElement> = Vec::new();
    for (j, o) in elements.iter().enumerate() {
        if j == ti || !contains_point(&o.bounds, cx, cy) {
            continue;
        }
        if is_secure_element(o) {
            return CoverRecheck::Covered {
                by_ref: o.ref_id.clone(),
                by_role: o.role.clone(),
                reason: "secure_element",
            };
        }
        if !center_ignored_containers.contains(&o.role) {
            center_ignored_containers.push(o.role.clone());
        }
        if is_partial_occluder(target, o) {
            center_partial_occluders.push(o);
        }
    }

    if center_partial_occluders.is_empty() {
        return CoverRecheck::Clear {
            x: cx,
            y: cy,
            ignored_containers: center_ignored_containers,
        };
    }

    const TAP_INSET: f64 = 6.0;
    const OCCLUDER_PAD: f64 = 4.0;
    let margin_x = TAP_INSET.min(t.width * 0.25);
    let margin_y = TAP_INSET.min(t.height * 0.25);
    let min_x = t.x + margin_x;
    let max_x = t.x + t.width - margin_x;
    let min_y = t.y + margin_y;
    let max_y = t.y + t.height - margin_y;

    let mut candidates: Vec<(f64, f64)> = Vec::new();
    if max_x >= min_x && max_y >= min_y {
        let clamped_cx = cx.clamp(min_x, max_x);
        let clamped_cy = cy.clamp(min_y, max_y);
        let q1_x = (t.x + t.width * 0.25).clamp(min_x, max_x);
        let q3_x = (t.x + t.width * 0.75).clamp(min_x, max_x);
        let q1_y = (t.y + t.height * 0.25).clamp(min_y, max_y);
        let q3_y = (t.y + t.height * 0.75).clamp(min_y, max_y);

        // Probe exposed strips before searching the grid.
        for o in &center_partial_occluders {
            let o_right = o.bounds.x + o.bounds.width;
            if o_right < max_x {
                let rx = ((o_right + max_x) * 0.5)
                    .max(o_right + OCCLUDER_PAD)
                    .min(max_x);
                candidates.extend([(rx, clamped_cy), (rx, q1_y), (rx, q3_y)]);
            }
            let o_left = o.bounds.x;
            if o_left > min_x {
                let lx = ((min_x + o_left) * 0.5)
                    .min(o_left - OCCLUDER_PAD)
                    .max(min_x);
                candidates.extend([(lx, clamped_cy), (lx, q1_y), (lx, q3_y)]);
            }
            let o_bottom = o.bounds.y + o.bounds.height;
            if o_bottom < max_y {
                let by = ((o_bottom + max_y) * 0.5)
                    .max(o_bottom + OCCLUDER_PAD)
                    .min(max_y);
                candidates.extend([(clamped_cx, by), (q1_x, by), (q3_x, by)]);
            }
            let o_top = o.bounds.y;
            if o_top > min_y {
                let ty = ((min_y + o_top) * 0.5).min(o_top - OCCLUDER_PAD).max(min_y);
                candidates.extend([(clamped_cx, ty), (q1_x, ty), (q3_x, ty)]);
            }
        }

        // Grid fallback handles L-shaped or multi-sibling partial occlusions.
        let steps = 4usize;
        for iy in 0..=steps {
            let fy = iy as f64 / steps as f64;
            let py = min_y + (max_y - min_y) * fy;
            for ix in 0..=steps {
                let fx = ix as f64 / steps as f64;
                let px = min_x + (max_x - min_x) * fx;
                candidates.push((px, py));
            }
        }
    }

    let partial_occluders: Vec<&CoverElement> = elements
        .iter()
        .enumerate()
        .filter(|(j, o)| *j != ti && !is_secure_element(o) && is_partial_occluder(target, o))
        .map(|(_, o)| o)
        .collect();
    let secure_elements: Vec<&CoverElement> = elements
        .iter()
        .enumerate()
        .filter(|(j, o)| *j != ti && is_secure_element(o))
        .map(|(_, o)| o)
        .collect();

    let mut secure_blocking_exposed: Option<&CoverElement> = None;
    for (px, py) in candidates {
        if !contains_point(t, px, py) {
            continue;
        }
        if partial_occluders
            .iter()
            .any(|o| contains_point(&o.bounds, px, py))
        {
            continue;
        }
        if let Some(sec) = secure_elements
            .iter()
            .find(|o| contains_point(&o.bounds, px, py))
        {
            secure_blocking_exposed.get_or_insert(*sec);
            continue;
        }
        let ignored_containers = collect_ignored_containers_at(elements, ti, px, py);
        return CoverRecheck::Clear {
            x: px,
            y: py,
            ignored_containers,
        };
    }

    if let Some(sec) = secure_blocking_exposed {
        return CoverRecheck::Covered {
            by_ref: sec.ref_id.clone(),
            by_role: sec.role.clone(),
            reason: "secure_element",
        };
    }

    CoverRecheck::Clear {
        x: cx,
        y: cy,
        ignored_containers: center_ignored_containers,
    }
}

/// Bounds rounding slack, in points.
const EPS: f64 = 0.5;

pub(crate) fn norm(role: &str) -> String {
    role.strip_prefix("AX")
        .unwrap_or(role)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn encloses(outer: &BoundingBox, inner: &BoundingBox) -> bool {
    inner.x >= outer.x - EPS
        && inner.y >= outer.y - EPS
        && inner.x + inner.width <= outer.x + outer.width + EPS
        && inner.y + inner.height <= outer.y + outer.height + EPS
}

pub(crate) fn is_secure_role(role: &str) -> bool {
    role.contains("secure") || role.contains("password")
}

pub(crate) fn is_editable_text_role(role: &str) -> bool {
    matches!(
        role,
        "textfield" | "textarea" | "searchfield" | "edittext" | "textbox" | "combobox" | "textview"
    )
}

fn is_passive_or_wrapper(role: &str) -> bool {
    matches!(
        role,
        "statictext"
            | "text"
            | "label"
            | "group"
            | "container"
            | "other"
            | "generic"
            | "view"
            | "viewgroup"
            | "scrollarea"
            | "scrollview"
            | "pane"
            | "frame"
    ) || role.ends_with("layout")
}

/// Roles on iOS that never take typed text themselves.
fn is_non_text_role(role: &str) -> bool {
    matches!(
        role,
        "statictext"
            | "text"
            | "label"
            | "heading"
            | "image"
            | "icon"
            | "link"
            | "switch"
            | "toggle"
            | "slider"
            | "stepper"
            | "tab"
            | "tabbar"
            | "navigationbar"
            | "toolbar"
            | "statusbar"
            | "scrollbar"
            | "pageindicator"
            | "progressindicator"
            | "activityindicator"
            | "keyboardkey"
    )
}

/// Reject iOS non-input roles and read-only views only without a field over their center. Defer
/// uncertain cases, Safari buttons that become fields and mirrored text with an open keyboard to
/// the driver.
pub(crate) fn takes_no_text(
    elements: &[CoverElement],
    target_ref: &str,
    in_safari: bool,
    keyboard_visible: bool,
) -> bool {
    let mut matches = elements.iter().filter(|e| e.ref_id == target_ref);
    let (Some(target), None) = (matches.next(), matches.next()) else {
        return false;
    };
    if is_secure_element(target) || target.focused || !positive(&target.bounds) {
        return false;
    }
    let role = norm(&target.role);
    let takes_none = (target.mirrored_text && !keyboard_visible)
        || is_non_text_role(&role)
        || (role == "button" && !in_safari);
    let (cx, cy) = center(&target.bounds);
    takes_none
        && !elements.iter().any(|e| {
            e.ref_id != target.ref_id
                && contains_point(&e.bounds, cx, cy)
                && !e.mirrored_text
                && (is_secure_element(e) || is_editable_text_role(&norm(&e.role)))
        })
}

fn center(b: &BoundingBox) -> (f64, f64) {
    (b.x + b.width / 2.0, b.y + b.height / 2.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldIdentity {
    pub(crate) app: Option<String>,
    role: String,
    label: String,
    bounds: BoundingBox,
}

impl FieldIdentity {
    fn fits(&self, element: &CoverElement) -> bool {
        norm(&element.role) == self.role && element.label == self.label
    }
}

fn is_open_field(element: &CoverElement) -> bool {
    element.enabled
        && !element.mirrored_text
        && positive(&element.bounds)
        && is_editable_text_role(&norm(&element.role))
}

/// Identify an unfocused plain field by unique role and label in `app`.
pub(crate) fn unfocused_field(
    elements: &[CoverElement],
    target_ref: &str,
    app: Option<&str>,
) -> Option<FieldIdentity> {
    let mut matches = elements.iter().filter(|e| e.ref_id == target_ref);
    let (Some(target), None) = (matches.next(), matches.next()) else {
        return None;
    };
    if is_secure_element(target) || target.focused || !is_open_field(target) {
        return None;
    }
    let field = FieldIdentity {
        app: app.map(str::to_owned),
        role: norm(&target.role),
        label: target.label.clone(),
        bounds: target.bounds,
    };
    (elements.iter().filter(|e| field.fits(e)).count() == 1).then_some(field)
}

#[derive(Debug, Clone, PartialEq)]
pub enum RefoundField {
    /// The field moved, and every key is listed and lies below it.
    Clear { ref_id: String },
    /// Confirm unchanged bounds on a second read while the keyboard settles.
    LookAgain { ref_id: String, bounds: BoundingBox },
    /// The keyboard covers the place the driver reports for the field, or probably does.
    UnderKeyboard,
    /// Another app is in front.
    OtherApp,
    /// No field, or more than one, fits.
    Missing,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct KeyboardView {
    /// The driver reported an on-screen keyboard (with bounds or keys), or listed a key.
    pub visible: bool,
    /// The driver said that it listed every key.
    complete: bool,
    /// The highest place known to belong to the keyboard. It may begin above that.
    top: Option<f64>,
    screen_height: Option<f64>,
}

fn union_boxes(a: Option<BoundingBox>, b: Option<BoundingBox>) -> Option<BoundingBox> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = (a.x + a.width).max(b.x + b.width);
            let y1 = (a.y + a.height).max(b.y + b.height);
            Some(BoundingBox {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            })
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn parse_positive_box(value: &Value) -> Option<BoundingBox> {
    let field = |key: &str| value.get(key).and_then(Value::as_f64);
    let b = BoundingBox {
        x: field("x")?,
        y: field("y")?,
        width: field("width")?,
        height: field("height")?,
    };
    positive(&b).then_some(b)
}

fn parse_summary_frame_y(bounds: &Value) -> Option<f64> {
    let y = bounds
        .get("y")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())?;
    let dim_ok = |key: &str| match bounds.get(key) {
        None | Some(Value::Null) => true,
        Some(v) => v.as_f64().is_some_and(|n| n.is_finite() && n > 0.0),
    };
    (dim_ok("width") && dim_ok("height")).then_some(y)
}

/// Extracts the on-screen keyboard bounding box from an observation or scroll receipt, ignoring
/// ghost keyboard summaries (`visible: true`, `bounds: None`, zero on-screen keys).
pub(crate) fn extract_keyboard_bounds(
    detail: &Value,
    viewport: Option<(f64, f64)>,
) -> Option<BoundingBox> {
    let summary = ["keyboardSummary", "keyboard_summary"]
        .iter()
        .find_map(|key| detail.get(*key));
    let of_summary = |key: &str| summary.and_then(|s| s.get(key));
    let reported = of_summary("visible").and_then(Value::as_bool) == Some(true);
    let summary_box = if reported {
        of_summary("bounds").and_then(|bounds| {
            parse_positive_box(bounds).or_else(|| {
                let y = parse_summary_frame_y(bounds)?;
                let (vw, vh) = viewport?;
                (vh > y).then_some(BoundingBox {
                    x: 0.0,
                    y,
                    width: vw,
                    height: vh - y,
                })
            })
        })
    } else {
        None
    };
    let explicit_box = ["keyboardBounds", "keyboard_bounds"]
        .iter()
        .find_map(|key| detail.get(*key))
        .and_then(parse_positive_box);
    let keys_box = detail
        .get("elements")
        .and_then(Value::as_array)
        .and_then(|elements| {
            elements
                .iter()
                .filter(|el| {
                    el.get("role")
                        .and_then(Value::as_str)
                        .is_some_and(|r| norm(r) == "keyboardkey")
                })
                .filter_map(|el| el.get("bounds").and_then(parse_positive_box))
                .fold(None, |acc, b| union_boxes(acc, Some(b)))
        });
    union_boxes(union_boxes(summary_box, explicit_box), keys_box)
}

impl KeyboardView {
    pub(crate) fn reaches(&self, y: f64) -> bool {
        self.top.is_some_and(|top| y >= top)
    }

    pub(crate) fn read(detail: &Value, elements: &[CoverElement]) -> Self {
        let summary = ["keyboardSummary", "keyboard_summary"]
            .iter()
            .find_map(|key| detail.get(*key));
        let of_summary = |key: &str| summary.and_then(|summary| summary.get(key));
        let reported = of_summary("visible").and_then(Value::as_bool) == Some(true);
        let keys_top = elements
            .iter()
            .filter(|e| norm(&e.role) == "keyboardkey" && positive(&e.bounds))
            .map(|e| e.bounds.y)
            .reduce(f64::min);
        let frame = of_summary("bounds")
            .filter(|_| reported)
            .and_then(parse_summary_frame_y);
        let omitted_key_count = of_summary("omittedKeyCount")
            .or_else(|| of_summary("omitted_key_count"))
            .and_then(Value::as_u64);
        let has_omitted_keys = omitted_key_count.is_some_and(|n| n > 0);
        let has_action_keys = of_summary("actionKeys")
            .or_else(|| of_summary("action_keys"))
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        let top = keys_top.into_iter().chain(frame).reduce(f64::min);
        // A summary with `visible: true`, `bounds: None`, and zero on-screen keys is an iOS ghost
        // keyboard (e.g. hardware keyboard connected) and must not be treated as occluding.
        let has_on_screen_presence = top.is_some() || has_omitted_keys || has_action_keys;
        let visible = (reported && has_on_screen_presence) || top.is_some();
        Self {
            visible,
            complete: !has_omitted_keys && (omitted_key_count == Some(0) || !visible),
            top,
            screen_height: detail.get("viewportHeight").and_then(Value::as_f64),
        }
    }
}

/// Lowest place, as a part of the screen height, that no iOS keyboard reaches.
const ABOVE_ANY_KEYBOARD: f64 = 0.5;

/// Match unique role and label in the same app, requiring focus if reported.
pub(crate) fn refind_field(
    elements: &[CoverElement],
    keyboard: KeyboardView,
    field: &FieldIdentity,
) -> RefoundField {
    let focus_reported = elements.iter().any(|e| e.focused);
    let mut fitting = elements.iter().filter(|e| field.fits(e));
    let (Some(found), None) = (fitting.next(), fitting.next()) else {
        return RefoundField::Missing;
    };
    if is_secure_element(found) || !is_open_field(found) || (focus_reported && !found.focused) {
        return RefoundField::Missing;
    }
    let y = center(&found.bounds).1;
    if keyboard.top.is_some_and(|top| y >= top) {
        return RefoundField::UnderKeyboard;
    }
    let ref_id = found.ref_id.clone();
    let moved = (found.bounds.y - field.bounds.y).abs() > EPS;
    if keyboard.complete && keyboard.top.is_some() && moved {
        return RefoundField::Clear { ref_id };
    }
    // Keys may be missing from the list, so they say little about a low field that never moved.
    let low = keyboard
        .screen_height
        .is_none_or(|height| y > height * ABOVE_ANY_KEYBOARD);
    if keyboard.visible && !keyboard.complete && !moved && low {
        return RefoundField::UnderKeyboard;
    }
    RefoundField::LookAgain {
        ref_id,
        bounds: found.bounds,
    }
}

/// Prefer focus points away from child controls (#6590). Ignore ordinary overlays but reject
/// disabled, secure or non-editable targets and points covered by secure elements.
pub(crate) fn find_safe_fill_focus_point(
    elements: &[CoverElement],
    target_ref: &str,
) -> Option<(f64, f64)> {
    let mut matches = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.ref_id == target_ref);
    let (ti, target) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let t = &target.bounds;
    if !positive(t) || !target.enabled || target.is_secure {
        return None;
    }
    let target_role = norm(&target.role);
    if is_secure_role(&target_role) || !is_editable_text_role(&target_role) {
        return None;
    }
    let others: Vec<&CoverElement> = elements
        .iter()
        .enumerate()
        .filter(|(j, e)| *j != ti && positive(&e.bounds))
        .map(|(_, e)| e)
        .collect();

    let avoids_secure = |px: f64, py: f64| -> bool {
        if !contains_point(t, px, py) {
            return false;
        }
        others.iter().all(|o| {
            !contains_point(&o.bounds, px, py) || (!o.is_secure && !is_secure_role(&norm(&o.role)))
        })
    };

    let avoids_inner_interactive_child = |px: f64, py: f64| -> bool {
        others.iter().all(|o| {
            if !contains_point(&o.bounds, px, py) || !encloses(t, &o.bounds) {
                return true;
            }
            is_passive_or_wrapper(&norm(&o.role))
        })
    };

    let inset_x = (t.width * 0.1).clamp(4.0, 16.0).min(t.width * 0.45);
    let inset_y = (t.height * 0.2).clamp(4.0, 14.0).min(t.height * 0.45);
    let candidates = [
        (t.x + t.width - inset_x, t.y + t.height - inset_y),
        (t.x + inset_x, t.y + t.height - inset_y),
        (t.x + t.width - inset_x, t.y + t.height * 0.5),
        (t.x + inset_x, t.y + t.height * 0.5),
        (t.x + t.width * 0.5, t.y + t.height - inset_y),
        (t.x + t.width - inset_x, t.y + inset_y),
        (t.x + inset_x, t.y + inset_y),
        (t.x + t.width * 0.5, t.y + inset_y),
        (t.x + t.width * 0.75, t.y + t.height * 0.5),
        (t.x + t.width * 0.25, t.y + t.height * 0.5),
    ];
    // If every candidate hits a child, still require a point free of secure covers.
    candidates
        .into_iter()
        .find(|&(px, py)| avoids_secure(px, py) && avoids_inner_interactive_child(px, py))
        .or_else(|| {
            candidates
                .into_iter()
                .find(|&(px, py)| avoids_secure(px, py))
        })
}

#[cfg(test)]
#[path = "cover_tests.rs"]
mod tests;
