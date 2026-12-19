//! Tier-B password-field screenshot blackout redaction and 4-tier observe element priority helpers.

use goat2_phone::{BoundingBox, ObservedElement};
use image::ImageEncoder as _;
use image::codecs::png::PngEncoder;
use serde_json::Value;

use super::REENCODE_MAX_DECODED_BYTES;

const TIER_B_COVER_TOLERANCE_PT: f64 = 1.0;

/// Priority tier for 4-tier bottom-bar-preserving observe element trimming:
/// - Tier 1: `is_secure` elements and bottom 25% navigation/action bars
/// - Tier 2: interactive controls (buttons, inputs, links, toggles, tabs, clickable nodes)
/// - Tier 3: top 15% headers / navigation bars
/// - Tier 4: remaining body content
pub(super) fn observe_element_tier(element: &Value, viewport_height: f64) -> u8 {
    let is_secure = element
        .get("isSecure")
        .or_else(|| element.get("is_secure"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_secure {
        return 1;
    }

    let role = element
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let enabled = element
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let clickable = element
        .get("clickable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let center_y = element.get("bounds").and_then(|b| {
        let y = b.get("y")?.as_f64()?;
        let h = b.get("height")?.as_f64()?;
        (y.is_finite() && h.is_finite() && h >= 0.0).then_some(y + h * 0.5)
    });

    let is_bottom_bar_role = matches!(
        role.as_str(),
        "tab_bar" | "tabbar" | "toolbar" | "bottom_bar" | "action_bar"
    );
    if is_bottom_bar_role
        || (viewport_height > 0.0 && center_y.is_some_and(|cy| cy >= viewport_height * 0.75))
    {
        return 1;
    }

    let is_interactive_role = role.contains("button")
        || role.contains("text_field")
        || role.contains("textfield")
        || role.contains("edit_text")
        || role.contains("edittext")
        || role.contains("search")
        || role.contains("link")
        || role.contains("switch")
        || role.contains("check")
        || role.contains("radio")
        || role.contains("toggle")
        || role.contains("tab")
        || role.contains("menu_item")
        || role.contains("menuitem")
        || role.contains("slider")
        || role.contains("spinner")
        || role.contains("picker")
        || role.contains("cell")
        || role.contains("key")
        || role.contains("input");
    if enabled && (is_interactive_role || clickable) {
        return 2;
    }

    let is_header_role = matches!(
        role.as_str(),
        "navigation_bar" | "navigationbar" | "header" | "heading" | "status_bar"
    );
    if is_header_role
        || (viewport_height > 0.0 && center_y.is_some_and(|cy| cy <= viewport_height * 0.15))
    {
        return 3;
    }

    4
}

pub(super) fn infer_viewport_height(value: &Value, elements: &[Value]) -> f64 {
    for key in [
        "viewportHeight",
        "viewport_height",
        "screenHeight",
        "screen_height",
    ] {
        if let Some(h) = value
            .get(key)
            .and_then(Value::as_f64)
            .filter(|h| h.is_finite() && *h > 0.0)
        {
            return h;
        }
    }
    for container in ["viewport", "screenSize", "screen_size", "geometry"] {
        if let Some(obj) = value.get(container).and_then(Value::as_object) {
            for key in ["pointHeight", "point_height", "height"] {
                if let Some(h) = obj
                    .get(key)
                    .and_then(Value::as_f64)
                    .filter(|h| h.is_finite() && *h > 0.0)
                {
                    return h;
                }
            }
        }
    }
    elements
        .iter()
        .filter_map(|el| {
            let b = el.get("bounds")?;
            let y = b.get("y")?.as_f64()?;
            let h = b.get("height")?.as_f64()?;
            (y.is_finite() && h.is_finite() && h > 0.0).then_some(y + h)
        })
        .fold(0.0_f64, f64::max)
}

fn valid_box(b: &BoundingBox) -> bool {
    b.x.is_finite()
        && b.y.is_finite()
        && b.width.is_finite()
        && b.height.is_finite()
        && b.width > 0.0
        && b.height > 0.0
}

/// Validates Tier-B partial password masking metadata (`hasPasswordField: true` + non-empty valid
/// `maskedRegions` covering every `is_secure` element's bounds). Returns `None` (fail closed) on
/// any missing, malformed, or uncovered secure field.
pub(super) fn validate_tier_b_masked_regions(
    value: &Value,
    secure_elements: &[&ObservedElement],
) -> Option<Vec<BoundingBox>> {
    if value.get("hasPasswordField").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let raw_regions = value.get("maskedRegions").and_then(Value::as_array)?;
    if raw_regions.is_empty() {
        return None;
    }
    let mut regions = Vec::with_capacity(raw_regions.len());
    for raw in raw_regions {
        let rect = serde_json::from_value::<BoundingBox>(raw.clone()).ok()?;
        if !valid_box(&rect) {
            return None;
        }
        regions.push(rect);
    }
    for el in secure_elements {
        if !valid_box(&el.bounds) {
            return None;
        }
        let el_right = el.bounds.x + el.bounds.width;
        let el_bottom = el.bounds.y + el.bounds.height;
        let covered = regions.iter().any(|r| {
            r.x <= el.bounds.x + TIER_B_COVER_TOLERANCE_PT
                && r.y <= el.bounds.y + TIER_B_COVER_TOLERANCE_PT
                && (r.x + r.width) >= el_right - TIER_B_COVER_TOLERANCE_PT
                && (r.y + r.height) >= el_bottom - TIER_B_COVER_TOLERANCE_PT
        });
        if !covered {
            return None;
        }
    }
    Some(regions)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ViewportScale {
    Explicit(f64, f64),
    Absent,
    Invalid,
}

fn extract_viewport_scale(value: &Value, img_w: u32, img_h: u32) -> ViewportScale {
    let pair = |w: Option<f64>, h: Option<f64>| -> Option<(f64, f64)> {
        let (w, h) = (w?, h?);
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
            .then(|| (f64::from(img_w) / w, f64::from(img_h) / h))
    };
    let mut saw_metadata = false;
    let mut candidates: Vec<(f64, f64)> = Vec::new();
    for (wk, hk) in [
        ("viewportWidth", "viewportHeight"),
        ("viewport_width", "viewport_height"),
        ("screenWidth", "screenHeight"),
        ("screen_width", "screen_height"),
    ] {
        let wv = value.get(wk).filter(|v| !v.is_null());
        let hv = value.get(hk).filter(|v| !v.is_null());
        if wv.is_some() || hv.is_some() {
            saw_metadata = true;
            let Some(scale) = pair(wv.and_then(Value::as_f64), hv.and_then(Value::as_f64)) else {
                return ViewportScale::Invalid;
            };
            candidates.push(scale);
        }
    }
    for key in ["viewport", "screenSize", "screen_size", "geometry"] {
        if let Some(raw) = value.get(key).filter(|v| !v.is_null()) {
            saw_metadata = true;
            let Some(obj) = raw.as_object() else {
                return ViewportScale::Invalid;
            };
            let mut found_in_obj = false;
            for (wk, hk) in [
                ("pointWidth", "pointHeight"),
                ("point_width", "point_height"),
                ("width", "height"),
            ] {
                let wv = obj.get(wk).filter(|v| !v.is_null());
                let hv = obj.get(hk).filter(|v| !v.is_null());
                if wv.is_some() || hv.is_some() {
                    found_in_obj = true;
                    let Some(scale) = pair(wv.and_then(Value::as_f64), hv.and_then(Value::as_f64))
                    else {
                        return ViewportScale::Invalid;
                    };
                    candidates.push(scale);
                }
            }
            if !found_in_obj {
                return ViewportScale::Invalid;
            }
        }
    }
    for key in ["scaleFactor", "scale_factor"] {
        if let Some(raw) = value.get(key).filter(|v| !v.is_null()) {
            saw_metadata = true;
            let Some(sf) = raw.as_f64().filter(|sf| sf.is_finite() && *sf > 0.0) else {
                return ViewportScale::Invalid;
            };
            candidates.push((sf, sf));
        }
    }
    let mut declared_pixels: Option<bool> = None;
    for key in ["coordinateSpace", "coordinate_space"] {
        if let Some(raw) = value.get(key).filter(|v| !v.is_null()) {
            saw_metadata = true;
            let is_pixels = match raw.as_str() {
                Some(s) if s.eq_ignore_ascii_case("pixels") => true,
                Some(s) if s.eq_ignore_ascii_case("points") => false,
                _ => return ViewportScale::Invalid,
            };
            if declared_pixels.is_some_and(|prev| prev != is_pixels) {
                return ViewportScale::Invalid;
            }
            declared_pixels = Some(is_pixels);
        }
    }
    for key in ["boundsInPixels", "bounds_in_pixels"] {
        if let Some(raw) = value.get(key).filter(|v| !v.is_null()) {
            saw_metadata = true;
            let Some(is_pixels) = raw.as_bool() else {
                return ViewportScale::Invalid;
            };
            if declared_pixels.is_some_and(|prev| prev != is_pixels) {
                return ViewportScale::Invalid;
            }
            declared_pixels = Some(is_pixels);
        }
    }
    if declared_pixels == Some(true) {
        candidates.push((1.0, 1.0));
    }
    if !saw_metadata {
        return ViewportScale::Absent;
    }
    let Some(&(first_x, first_y)) = candidates.first() else {
        return ViewportScale::Invalid;
    };
    const MAX_PIXEL_DISAGREEMENT: f64 = 1.0;
    let min_x = candidates.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let max_x = candidates.iter().map(|c| c.0).fold(0.0_f64, f64::max);
    let min_y = candidates.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let max_y = candidates.iter().map(|c| c.1).fold(0.0_f64, f64::max);
    let px_drift_x = (max_x - min_x) * (f64::from(img_w) / min_x);
    let px_drift_y = (max_y - min_y) * (f64::from(img_h) / min_y);
    if !px_drift_x.is_finite()
        || !px_drift_y.is_finite()
        || px_drift_x > MAX_PIXEL_DISAGREEMENT
        || px_drift_y > MAX_PIXEL_DISAGREEMENT
    {
        return ViewportScale::Invalid;
    }
    ViewportScale::Explicit(first_x, first_y)
}

/// Defense-in-depth host-side blackout of every `maskedRegions` rectangle and every `is_secure`
/// element box on a Tier-B phone screenshot. Fails closed (`None`) whenever explicit viewport/scale
/// or pixel coordinate-space metadata is missing, invalid, or contradictory, when any region lies
/// outside the image geometry, or when image decode/encode fails.
pub(super) fn redact_phone_image_regions(
    bytes: &[u8],
    value: &Value,
    regions: &[BoundingBox],
    secure_bounds: &[BoundingBox],
) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(REENCODE_MAX_DECODED_BYTES);
    reader.limits(limits);
    let mut rgba = reader.decode().ok()?.into_rgba8();
    let (img_w, img_h) = rgba.dimensions();
    if img_w == 0 || img_h == 0 {
        return None;
    }
    let (scale_x, scale_y) = match extract_viewport_scale(value, img_w, img_h) {
        ViewportScale::Explicit(sx, sy) => (sx, sy),
        ViewportScale::Absent | ViewportScale::Invalid => return None,
    };
    const BASE_PAD_PX: i64 = 4;
    let pad_x = BASE_PAD_PX.max((TIER_B_COVER_TOLERANCE_PT * scale_x).ceil() as i64 + 2);
    let pad_y = BASE_PAD_PX.max((TIER_B_COVER_TOLERANCE_PT * scale_y).ceil() as i64 + 2);
    let max_x = i64::from(img_w);
    let max_y = i64::from(img_h);
    let edge_slack_x = (TIER_B_COVER_TOLERANCE_PT * scale_x).ceil() + 1.0;
    let edge_slack_y = (TIER_B_COVER_TOLERANCE_PT * scale_y).ceil() + 1.0;
    let black = image::Rgba([0, 0, 0, 255]);
    for rect in regions.iter().chain(secure_bounds.iter()) {
        let raw_x0 = rect.x * scale_x;
        let raw_y0 = rect.y * scale_y;
        let raw_x1 = (rect.x + rect.width) * scale_x;
        let raw_y1 = (rect.y + rect.height) * scale_y;
        if !raw_x0.is_finite()
            || !raw_y0.is_finite()
            || !raw_x1.is_finite()
            || !raw_y1.is_finite()
            || raw_x0 < -edge_slack_x
            || raw_y0 < -edge_slack_y
            || raw_x1 > f64::from(img_w) + edge_slack_x
            || raw_y1 > f64::from(img_h) + edge_slack_y
        {
            return None;
        }
        let x0 = (raw_x0.floor() as i64 - pad_x).clamp(0, max_x) as u32;
        let y0 = (raw_y0.floor() as i64 - pad_y).clamp(0, max_y) as u32;
        let x1 = (raw_x1.ceil() as i64 + pad_x).clamp(0, max_x) as u32;
        let y1 = (raw_y1.ceil() as i64 + pad_y).clamp(0, max_y) as u32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                rgba.put_pixel(x, y, black);
            }
        }
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(rgba.as_raw(), img_w, img_h, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}
