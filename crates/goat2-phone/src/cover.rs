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
    pub focused: bool,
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
                focused: el
                    .get("focused")
                    .or_else(|| el.get("isFocused"))
                    .or_else(|| el.get("is_focused"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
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

fn bounds_area(b: &BoundingBox) -> f64 {
    b.width * b.height
}

fn is_dismiss_backdrop_label(label: &str) -> bool {
    let trimmed = label.trim();
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "dismiss"
            | "close"
            | "dismiss popup"
            | "dismiss context menu"
            | "dismiss menu"
            | "dismiss sheet"
            | "dismiss drawer"
            | "backdrop"
            | "scrim"
    ) || matches!(trimmed, "닫기" | "배경" | "閉じる" | "关闭" | "關閉")
}

/// Strictly fail-closed exemption for a full-viewport iOS/mobile transparent dismiss backdrop
/// (e.g. a safe-area-sized `"닫기"` / `"Dismiss"` backdrop button wrapping interactive controls).
/// Evaluated strictly after `is_modal` and `keyboard` checks so real modals/keyboards always
/// keep the refusal.
fn is_fullscreen_dismiss_backdrop(
    overlay: &CoverElement,
    role: &str,
    target: &CoverElement,
    viewport_w: f64,
    viewport_h: f64,
    drawn_after_target: bool,
) -> bool {
    if overlay.is_secure || overlay.focused || is_modal(role) {
        return false;
    }
    if !matches!(role, "button" | "other" | "generic" | "group") {
        return false;
    }
    let trimmed = overlay.label.trim();
    let label_allowed = is_dismiss_backdrop_label(trimmed)
        || (trimmed.is_empty() && (role == "button" || !drawn_after_target));
    if !label_allowed {
        return false;
    }
    if !positive(&overlay.bounds) || !viewport_w.is_finite() || !viewport_h.is_finite() {
        return false;
    }
    if viewport_w <= 0.0 || viewport_h <= 0.0 {
        return false;
    }
    let overlay_area = bounds_area(&overlay.bounds);
    let viewport_area = viewport_w * viewport_h;
    if overlay.bounds.width < 0.85 * viewport_w
        || overlay.bounds.height < 0.65 * viewport_h
        || overlay_area < 0.60 * viewport_area
        || overlay.bounds.y > 0.15 * viewport_h
    {
        return false;
    }
    encloses(&overlay.bounds, &target.bounds) && bounds_area(&target.bounds) <= 0.35 * overlay_area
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

    let viewport_w = (screen.x + screen.width).max(screen.width);
    let viewport_h = (screen.y + screen.height).max(screen.height);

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
        // Full-viewport dismiss/scrim backdrop wrapping the target (evaluated strictly after
        // modal and keyboard checks above).
        if is_fullscreen_dismiss_backdrop(o, &role, target, viewport_w, viewport_h, j > ti) {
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

#[cfg(test)]
#[path = "cover_tests.rs"]
mod tests;
