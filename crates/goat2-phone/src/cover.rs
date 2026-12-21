//! GOAT's own cover check for a ref tap the `agent-iphone` sidecar refused with `target_covered`.
//!
//! The sidecar hit-tests the target's center against every other element of the snapshot and
//! exempts only `group` / `container` roles, so a full-screen ancestor container of another
//! role (the iOS `tab` element that spans the whole screen, issue #4777) counts as covering every
//! element on screen. This check reads the same snapshot and tells an enclosing container apart from
//! a real occluder. It only ever widens a refusal into a tap when every element over the center is
//! explained: the software keyboard, a modal surface (alert, sheet, dialog, popover, menu) or any
//! overlapping element it cannot explain keep the refusal.
//!
//! The snapshot is a flat list in accessibility tree order (pre-order), so an ancestor always comes
//! before its descendants; elements carry no parent links or window layers.
//!
//! The sidecar also refuses a target under an element of a higher window layer whatever its place
//! in the list, so list order alone never clears a modal surface: any alert, sheet, dialog, popover
//! or menu in the snapshot keeps the refusal. Of the containers that come after the target, only
//! window-root roles that draw nothing (`tab`, `window`, `application`, ...) are set aside, and
//! only when they span the whole screen.

use serde_json::Value;

use crate::protocol::BoundingBox;

/// Bounds rounding slack, in points.
const EPS: f64 = 0.5;

/// The sidecar's `target_covered` reasons for an element of the same window drawn over the
/// target (`v0.1.0-alpha.10` through `v0.1.0-alpha.18` wording, including 5-point majority
/// occlusion sampling). Its higher-window-layer reason is never rechecked: a snapshot carries no
/// window layers, so a generic container listed before the target cannot be told apart from an
/// overlay in another window.
const SAME_LAYER_COVER_REASONS: [&str; 3] = [
    "target center point is obscured by an overlapping UI element",
    "target center point is obscured by a higher-paint-order UI element",
    "target is majority-occluded across 5-point sampling",
];

/// Whether a `target_covered` refusal's `detail` names a same-window overlap, the only kind GOAT
/// rechecks. A higher-layer, missing or unfamiliar reason keeps the refusal.
pub(crate) fn is_same_layer_cover_refusal(detail: &Value) -> bool {
    detail
        .get("reason")
        .and_then(Value::as_str)
        .is_some_and(|reason| SAME_LAYER_COVER_REASONS.contains(&reason.trim()))
}

/// One snapshot element as the cover check needs it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CoverElement {
    pub ref_id: String,
    pub role: String,
    pub label: String,
    pub bounds: BoundingBox,
    pub enabled: bool,
    pub is_secure: bool,
}

/// GOAT's verdict on a ref tap the sidecar refused with `target_covered`.
#[derive(Debug, Clone, PartialEq)]
pub enum CoverRecheck {
    /// Nothing over the target's center covers it. Tap the point `(x, y)` (the element's center);
    /// `ignored_containers` names the roles of the enclosing containers set aside, in tree order.
    Clear {
        x: f64,
        y: f64,
        ignored_containers: Vec<String>,
    },
    /// A real occluder covers the target; the refusal stands.
    Covered {
        by_ref: String,
        by_role: String,
        reason: &'static str,
    },
    /// GOAT cannot judge (no matching snapshot, incomplete tree, unknown or unusual target); the
    /// refusal stands.
    Unknown(&'static str),
}

/// Reads the snapshot elements from an observe receipt's `detail`. `None` when the list is
/// missing, truncated or has an entry without a ref, role or bounds: a partial tree cannot prove
/// that nothing covers a target.
pub(crate) fn parse_cover_elements(detail: &Value) -> Option<Vec<CoverElement>> {
    let flag = |key: &str| detail.get(key).and_then(Value::as_bool) == Some(true);
    if flag("truncated") || flag("elementsMalformed") {
        return None;
    }
    detail
        .get("elements")?
        .as_array()?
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
            })
        })
        .collect()
}

/// Lower-case alphanumerics of a role without an `AX` prefix: `AXNavigationBar`,
/// `navigation_bar` and `navigationBar` all become `navigationbar`.
fn norm(role: &str) -> String {
    role.strip_prefix("AX")
        .unwrap_or(role)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_keyboard(role: &str) -> bool {
    role == "key" || role.contains("keyboard")
}

fn is_modal(role: &str) -> bool {
    ["alert", "dialog", "sheet", "popover", "modal"]
        .iter()
        .any(|m| role.contains(m))
        || matches!(role, "menu" | "contextmenu" | "popupmenu")
}

/// Layout containers that draw no input surface of their own (iOS AX and Android view roles).
fn is_structural(role: &str) -> bool {
    matches!(
        role,
        "window"
            | "application"
            | "tab"
            | "tabgroup"
            | "tablist"
            | "tabpanel"
            | "tabbar"
            | "navigationbar"
            | "navbar"
            | "toolbar"
            | "group"
            | "container"
            | "other"
            | "generic"
            | "view"
            | "viewgroup"
            | "scrollarea"
            | "scrollview"
            | "list"
            | "table"
            | "collection"
            | "collectionview"
            | "cell"
            | "row"
            | "pane"
            | "page"
            | "frame"
    ) || role.ends_with("layout")
}

/// Window-root containers that draw nothing themselves: the only roles set aside when they come
/// after the target. A generic `other`, `view` or `*layout` drawn later may be a real overlay.
fn is_window_root(role: &str) -> bool {
    matches!(
        role,
        "tab" | "tabgroup" | "tablist" | "tabpanel" | "window" | "application"
    )
}

/// Passive content a control draws inside itself (its label, icon or image).
fn is_content(role: &str) -> bool {
    matches!(role, "statictext" | "text" | "label" | "image" | "icon")
}

/// Non-occluding iOS `UIScrollView` scroll bar indicator (`slider` with "Vertical/Horizontal scroll
/// bar, N page(s)" label) emitted inside system alerts and scroll views on iOS 26/27 (#6586).
fn is_scroll_bar_indicator(role: &str, label: &str, is_secure: bool) -> bool {
    if is_secure || role != "slider" {
        return false;
    }
    let lower = label.trim().to_ascii_lowercase();
    lower.starts_with("vertical scroll bar")
        || lower.starts_with("horizontal scroll bar")
        || label.trim().starts_with("세로 스크롤 막대")
        || label.trim().starts_with("가로 스크롤 막대")
}

fn positive(b: &BoundingBox) -> bool {
    [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite()) && b.width > 0.0 && b.height > 0.0
}

fn contains_point(b: &BoundingBox, x: f64, y: f64) -> bool {
    positive(b) && x >= b.x && x <= b.x + b.width && y >= b.y && y <= b.y + b.height
}

/// `inner` lies within `outer` (with rounding slack).
fn encloses(outer: &BoundingBox, inner: &BoundingBox) -> bool {
    inner.x >= outer.x - EPS
        && inner.y >= outer.y - EPS
        && inner.x + inner.width <= outer.x + outer.width + EPS
        && inner.y + inner.height <= outer.y + outer.height + EPS
}

/// Decides whether anything in `elements` really covers the center of `target_ref`.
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
    if !target.enabled || target.is_secure {
        return CoverRecheck::Unknown("target_disabled_or_secure");
    }
    let target_role = norm(&target.role);
    if is_keyboard(&target_role) || is_modal(&target_role) {
        return CoverRecheck::Unknown("target_on_overlay_surface");
    }
    let (px, py) = t.center();
    let covered = |e: &CoverElement, reason| CoverRecheck::Covered {
        by_ref: e.ref_id.clone(),
        by_role: e.role.clone(),
        reason,
    };
    let others = || {
        elements
            .iter()
            .enumerate()
            .filter(move |(j, e)| *j != ti && positive(&e.bounds))
    };

    // A modal surface takes every touch outside itself (a sheet's dimmed backdrop dismisses it) and
    // may sit in a higher window layer whatever its place in the list, so any modal keeps the
    // refusal.
    if let Some((_, m)) = others().find(|(_, e)| is_modal(&norm(&e.role))) {
        return covered(m, "modal_surface");
    }

    // The keyboard band: from the top of the highest keyboard element down, across its width, so
    // the gaps between keys count as keyboard too.
    let keyboard: Vec<&CoverElement> = others()
        .map(|(_, e)| e)
        .filter(|e| is_keyboard(&norm(&e.role)))
        .collect();
    if let Some(first) = keyboard.first() {
        let top = keyboard
            .iter()
            .map(|e| e.bounds.y)
            .fold(f64::INFINITY, f64::min);
        let left = keyboard
            .iter()
            .map(|e| e.bounds.x)
            .fold(f64::INFINITY, f64::min);
        let right = keyboard
            .iter()
            .map(|e| e.bounds.x + e.bounds.width)
            .fold(f64::NEG_INFINITY, f64::max);
        if py >= top && px >= left && px <= right {
            let by = keyboard
                .iter()
                .find(|e| contains_point(&e.bounds, px, py))
                .unwrap_or(first);
            return covered(by, "keyboard");
        }
    }

    // The screen as the snapshot knows it: the union of every element's bounds.
    let screen = others().map(|(_, e)| e.bounds).fold(*t, |acc, b| {
        let x = acc.x.min(b.x);
        let y = acc.y.min(b.y);
        BoundingBox {
            x,
            y,
            width: (acc.x + acc.width).max(b.x + b.width) - x,
            height: (acc.y + acc.height).max(b.y + b.height) - y,
        }
    });

    let mut ignored_containers = Vec::new();
    for (j, o) in others().filter(|(_, e)| contains_point(&e.bounds, px, py)) {
        let role = norm(&o.role);
        // Non-occluding iOS scroll bar indicator sliders emitted beside alert/list controls (#6586).
        if is_scroll_bar_indicator(&role, &o.label, o.is_secure) {
            continue;
        }
        // The target's own label, icon or inner wrapper.
        if encloses(t, &o.bounds) && (is_content(&role) || is_structural(&role)) {
            continue;
        }
        // A container around the target: its ancestor when it comes first, or a screen-sized
        // window root (the full-screen `tab` of #4777) that draws nothing over it.
        let ancestor = j < ti && is_structural(&role);
        let window_root = is_window_root(&role) && encloses(&o.bounds, &screen);
        if encloses(&o.bounds, t) && (ancestor || window_root) {
            if !ignored_containers.contains(&o.role) {
                ignored_containers.push(o.role.clone());
            }
            continue;
        }
        let reason = if encloses(&o.bounds, t) && is_structural(&role) {
            "container_above_target"
        } else {
            "overlapping_element"
        };
        return covered(o, reason);
    }
    CoverRecheck::Clear {
        x: px,
        y: py,
        ignored_containers,
    }
}

fn is_secure_role(role: &str) -> bool {
    role.contains("secure") || role.contains("password")
}

fn is_editable_text_role(role: &str) -> bool {
    matches!(
        role,
        "textfield" | "textarea" | "searchfield" | "edittext" | "textbox" | "combobox" | "textview"
    )
}

/// Finds a safe text-area focus point inside `target_ref` that avoids interactive child controls
/// (such as inline attachment chips inside a composer, #6590), keyboard bands, modals, and
/// secure elements.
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
    if is_keyboard(&target_role)
        || is_modal(&target_role)
        || is_secure_role(&target_role)
        || !is_editable_text_role(&target_role)
    {
        return None;
    }
    let others: Vec<(usize, &CoverElement)> = elements
        .iter()
        .enumerate()
        .filter(|(j, e)| *j != ti && positive(&e.bounds))
        .collect();
    if others.iter().any(|(_, e)| is_modal(&norm(&e.role))) {
        return None;
    }

    let keyboard: Vec<&CoverElement> = others
        .iter()
        .map(|(_, e)| *e)
        .filter(|e| is_keyboard(&norm(&e.role)))
        .collect();
    let in_keyboard_band = |px: f64, py: f64| -> bool {
        if keyboard.is_empty() {
            return false;
        }
        let top = keyboard
            .iter()
            .map(|e| e.bounds.y)
            .fold(f64::INFINITY, f64::min);
        let left = keyboard
            .iter()
            .map(|e| e.bounds.x)
            .fold(f64::INFINITY, f64::min);
        let right = keyboard
            .iter()
            .map(|e| e.bounds.x + e.bounds.width)
            .fold(f64::NEG_INFINITY, f64::max);
        py >= top && px >= left && px <= right
    };

    let screen = others.iter().map(|(_, e)| e.bounds).fold(*t, |acc, b| {
        let x = acc.x.min(b.x);
        let y = acc.y.min(b.y);
        BoundingBox {
            x,
            y,
            width: (acc.x + acc.width).max(b.x + b.width) - x,
            height: (acc.y + acc.height).max(b.y + b.height) - y,
        }
    });

    let point_is_safe = |px: f64, py: f64| -> bool {
        if !contains_point(t, px, py) || in_keyboard_band(px, py) {
            return false;
        }
        for &(j, o) in &others {
            if !contains_point(&o.bounds, px, py) {
                continue;
            }
            let role = norm(&o.role);
            if o.is_secure || is_secure_role(&role) {
                return false;
            }
            if is_scroll_bar_indicator(&role, &o.label, o.is_secure) {
                continue;
            }
            // Unlike tap recheck, interactive child elements (such as attachment chips or
            // inline buttons) inside the editable target are treated as obstacles so focusing
            // the input never taps them. Only passive text/label content or structural wrappers
            // are ignored inside the target.
            if encloses(t, &o.bounds)
                && (matches!(role.as_str(), "statictext" | "text" | "label")
                    || is_structural(&role))
            {
                continue;
            }
            let ancestor = j < ti && is_structural(&role);
            let window_root = is_window_root(&role) && encloses(&o.bounds, &screen);
            if encloses(&o.bounds, t) && (ancestor || window_root) {
                continue;
            }
            return false;
        }
        true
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
    candidates
        .into_iter()
        .find(|&(px, py)| point_is_safe(px, py))
}

#[cfg(test)]
#[path = "cover_tests.rs"]
mod tests;
