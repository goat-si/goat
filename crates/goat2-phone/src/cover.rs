//! GOAT's host-side cover recheck for a ref tap the sidecar refused with an AX cover/occlusion
//! error (`target_covered`, `occluded_by_higher_window`, `target_obscured_by_ime`).
//!
//! Real SwiftUI, UIKit, React Native, and Android accessibility trees constantly contain
//! overlapping chrome, full-screen backdrops, floating bars, sibling badges, scroll-bar sliders,
//! and parent/child boxes. Non-secure UI overlaps must never block taps; only real security and
//! target-validity guards fail closed here (disabled or secure targets, degenerate bounds,
//! missing/ambiguous refs, truncated/malformed trees, or a secure/password element covering the
//! target center).

use serde_json::Value;

use crate::protocol::BoundingBox;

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

/// GOAT's verdict on a ref tap the sidecar refused with an AX cover/occlusion error.
#[derive(Debug, Clone, PartialEq)]
pub enum CoverRecheck {
    /// No secure element covers the target's center. Tap the point `(x, y)` (the element's
    /// center); `ignored_containers` names the roles of the non-secure overlapping elements set
    /// aside, in tree order.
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
    /// GOAT cannot judge (no matching snapshot, incomplete tree, disabled/secure target, or
    /// unknown/degenerate target); the refusal stands.
    Unknown(&'static str),
}

/// Reads the snapshot elements from an observe receipt's `detail`. `None` when the list is
/// missing, truncated or has an entry without a ref, role or bounds: a partial tree cannot prove
/// that no secure element covers a target.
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

fn positive(b: &BoundingBox) -> bool {
    [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite()) && b.width > 0.0 && b.height > 0.0
}

fn contains_point(b: &BoundingBox, x: f64, y: f64) -> bool {
    positive(b) && x >= b.x && x <= b.x + b.width && y >= b.y && y <= b.y + b.height
}

/// Decides whether a security guard blocks tapping the center of `target_ref`.
///
/// Non-secure overlapping UI elements (containers, backdrops, floating bars, badges, scroll bars,
/// nested controls, modals, keyboards) never block taps; their roles are recorded in
/// `ignored_containers` for auditability. Only disabled/secure targets or a secure element
/// covering the target center fail closed.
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
    let (px, py) = t.center();

    let mut ignored_containers = Vec::new();
    for (j, o) in elements.iter().enumerate() {
        if j == ti || !contains_point(&o.bounds, px, py) {
            continue;
        }
        if o.is_secure {
            return CoverRecheck::Covered {
                by_ref: o.ref_id.clone(),
                by_role: o.role.clone(),
                reason: "secure_element",
            };
        }
        if !ignored_containers.contains(&o.role) {
            ignored_containers.push(o.role.clone());
        }
    }
    CoverRecheck::Clear {
        x: px,
        y: py,
        ignored_containers,
    }
}

/// Bounds rounding slack, in points.
const EPS: f64 = 0.5;

fn norm(role: &str) -> String {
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

fn is_secure_role(role: &str) -> bool {
    role.contains("secure") || role.contains("password")
}

fn is_editable_text_role(role: &str) -> bool {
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

/// Finds a safe text-area focus point inside `target_ref` that prefers avoiding interactive child
/// controls (such as inline attachment chips inside a composer, #6590) while strictly refusing
/// disabled/secure/non-editable targets and any point covered by a secure element.
///
/// Non-secure overlapping overlays (backdrops, chrome, modals, keyboards, etc.) never block
/// focusing the editable field.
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
    // Prefer a point inside the editable target that avoids inline interactive children (e.g.
    // attachment chips inside a composer); if every candidate hits an inner child, fall back to
    // any candidate not covered by a secure element so non-secure UI never blocks typing.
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
