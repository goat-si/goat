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

#[cfg(test)]
#[path = "cover_tests.rs"]
mod tests;
