//! Fail-closed screenshot extraction for `screen.phone().observe({ screenshot / includeMedia })`,
//! and the cut of an observe reply's `elements` to the cell's return limit.

use base64::Engine as _;
use goat2_phone::{BoundingBox, CurtainSnapshot, ObservedElement};
use image::ImageEncoder as _;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use serde_json::{Value, json};

use super::{
    AppImage, Effect, PHONE_IMAGE_BUDGET_NEXT_STEP, PHONE_RESULT_WRAPPER_BYTES, PhoneError,
    PhoneReply,
};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: &[u8; 2] = &[0xFF, 0xD8];

/// Steps tried in order to shrink a screenshot that does not fit the cell's remaining image
/// budget: (each side scaled to this percent, JPEG quality). A hopeless budget costs at most this
/// many encodes.
const REENCODE_STEPS: [(u32, u8); 6] =
    [(100, 80), (100, 60), (75, 60), (50, 60), (35, 50), (25, 40)];

/// Most pixel memory a screenshot may take when decoded for re-encoding (a 4K phone screen
/// decodes to about 40 MB).
const REENCODE_MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;

/// Strips raw `screenshotBase64` from an observe reply and, when `include_image` is requested and
/// all fail-closed privacy/lock checks pass, attaches the decoded image as `reply.image` with a
/// matching `imageRef` and `imageIncluded: true` so `goat_screen_run` returns a real image block.
///
/// `image_bytes_limit` is what is left of the cell's image budget. A screenshot over it is
/// re-encoded as a smaller JPEG (`imageReencoded: true`, `imageScale` = factor applied to each
/// side), only after every privacy check passed; when no copy fits, the call fails
/// `image_too_large` and nothing is attached.
pub(super) fn attach_observe_image(
    reply: &mut PhoneReply,
    include_image: bool,
    curtain_before: CurtainSnapshot,
    curtain_after: CurtainSnapshot,
    image_bytes_limit: u32,
) -> Result<(), PhoneError> {
    let raw_b64 = reply
        .value
        .as_object_mut()
        .and_then(|obj| obj.remove("screenshotBase64"));

    if !include_image {
        return Ok(());
    }

    let curtain_clear = !curtain_before.active
        && !curtain_after.active
        && curtain_before.epoch == curtain_after.epoch;
    let flag_false = |key: &str| reply.value.get(key).and_then(Value::as_bool) == Some(false);
    let tier_a_clear = curtain_clear
        && flag_false("locked")
        && flag_false("secureScreenDetected")
        && flag_false("privacyCurtainActive");

    let elements_malformed = reply
        .value
        .get("elementsMalformed")
        .and_then(Value::as_bool)
        == Some(true);
    let parsed_elements: Option<Vec<ObservedElement>> = if elements_malformed {
        None
    } else {
        reply
            .value
            .get("elements")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .map(|item| serde_json::from_value::<ObservedElement>(item.clone()).ok())
                    .collect()
            })
    };
    let secure_elements: Option<Vec<&ObservedElement>> = parsed_elements
        .as_ref()
        .map(|els| els.iter().filter(|el| el.is_secure).collect());

    let has_pw_field_val = reply.value.get("hasPasswordField");
    let has_pw_malformed = has_pw_field_val.is_some_and(|v| !v.is_null() && !v.is_boolean());
    let has_pw_true = has_pw_field_val.and_then(Value::as_bool) == Some(true);

    let masked_regions_val = reply.value.get("maskedRegions");
    let masked_regions_malformed =
        masked_regions_val.is_some_and(|v| !v.is_null() && !v.is_array());
    let has_masked_regions = masked_regions_val
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty());

    let tier_b_regions = if tier_a_clear && !has_pw_malformed && !masked_regions_malformed {
        match secure_elements.as_deref() {
            Some([]) if !has_pw_true && !has_masked_regions => Some(Vec::new()),
            Some(sec) => validate_tier_b_masked_regions(&reply.value, sec),
            None => None,
        }
    } else {
        None
    };

    if let Some(masked_regions) = tier_b_regions
        && let Some(b64) = raw_b64.as_ref().and_then(Value::as_str)
        && let Ok(raw_bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
        && let Some(raw_mime_type) = detect_image_mime(&raw_bytes)
    {
        let (bytes, mime_type, tier_b_applied) = if masked_regions.is_empty() {
            (raw_bytes, raw_mime_type, false)
        } else {
            let secure_bounds: Vec<BoundingBox> = secure_elements
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|el| el.bounds)
                .collect();
            let Some(redacted_png) = redact_phone_image_regions(
                &raw_bytes,
                &reply.value,
                &masked_regions,
                &secure_bounds,
            ) else {
                if let Some(obj) = reply.value.as_object_mut() {
                    obj.remove("imageRef");
                    obj.remove("imageReencoded");
                    obj.remove("imageScale");
                    obj.insert("imageIncluded".into(), json!(false));
                }
                reply.image = None;
                return Ok(());
            };
            (redacted_png, "image/png", true)
        };
        let limit = image_bytes_limit as usize;
        let (bytes, mime_type, scale) = if bytes.len() <= limit {
            (bytes, mime_type, None)
        } else {
            let Some((jpeg, scale)) = reencode_to_fit(&bytes, limit) else {
                return Err(PhoneError::new(
                    "image_too_large",
                    "The phone screenshot did not fit the cell's remaining image budget, even re-encoded smaller.",
                    Effect::NotSent,
                )
                .with_next_step(PHONE_IMAGE_BUDGET_NEXT_STEP));
            };
            (jpeg, "image/jpeg", Some(scale))
        };
        let image_ref = crate::util::new_id("img");
        if let Some(obj) = reply.value.as_object_mut() {
            obj.insert("imageRef".into(), json!(image_ref));
            obj.insert("imageIncluded".into(), json!(true));
            obj.insert("mimeType".into(), json!(mime_type));
            if tier_b_applied {
                obj.insert("tierBRedacted".into(), json!(true));
            }
            match scale {
                Some(scale) => {
                    obj.insert("imageReencoded".into(), json!(true));
                    obj.insert("imageScale".into(), json!(scale));
                }
                None => {
                    obj.remove("imageReencoded");
                    obj.remove("imageScale");
                }
            }
        }
        reply.image = Some(AppImage {
            image_ref,
            mime_type,
            bytes,
        });
        return Ok(());
    }

    if let Some(obj) = reply.value.as_object_mut() {
        obj.remove("imageRef");
        obj.remove("imageReencoded");
        obj.remove("imageScale");
        obj.insert("imageIncluded".into(), json!(false));
    }
    reply.image = None;
    Ok(())
}

/// Decodes a PNG/JPEG screenshot and returns the first JPEG copy from [`REENCODE_STEPS`] that
/// fits `limit` bytes, with the scale applied to each side; `None` when the image cannot be
/// decoded or no step fits.
fn reencode_to_fit(bytes: &[u8], limit: usize) -> Option<(Vec<u8>, f64)> {
    if limit == 0 {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(REENCODE_MAX_DECODED_BYTES);
    reader.limits(limits);
    let rgb = reader.decode().ok()?.into_rgb8();
    let (width, height) = rgb.dimensions();
    for (percent, quality) in REENCODE_STEPS {
        let resized;
        let source = if percent == 100 {
            &rgb
        } else {
            let scaled = |side: u32| (side.saturating_mul(percent) / 100).max(1);
            resized =
                image::imageops::resize(&rgb, scaled(width), scaled(height), FilterType::Triangle);
            &resized
        };
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(source)
            .ok()?;
        if out.len() <= limit {
            return Some((out, f64::from(percent) / 100.0));
        }
    }
    None
}

/// Priority tier for 4-tier bottom-bar-preserving observe element trimming:
/// - Tier 1: `is_secure` elements and bottom 25% navigation/action bars
/// - Tier 2: interactive controls (buttons, inputs, links, toggles, tabs, clickable nodes)
/// - Tier 3: top 15% headers / navigation bars
/// - Tier 4: remaining body content
fn observe_element_tier(element: &Value, viewport_height: f64) -> u8 {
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

fn infer_viewport_height(value: &Value, elements: &[Value]) -> f64 {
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

/// Normalizes optional sidecar `keyboard_summary` into `keyboardSummary`.
pub(super) fn normalize_keyboard_summary(value: &mut Value) {
    if let Some(obj) = value.as_object_mut()
        && !obj.contains_key("keyboardSummary")
        && let Some(kb) = obj.remove("keyboard_summary")
    {
        obj.insert("keyboardSummary".into(), kb);
    }
}

/// Decodes the pixel dimensions `(width, height)` of an encoded PNG/JPEG screenshot without
/// allocating the full pixel buffer.
pub(super) fn image_pixel_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
        .filter(|&(w, h)| w > 0 && h > 0)
}

/// Extracts logical `(width, height)` viewport dimensions from an observe JSON payload, if present.
pub(super) fn extract_logical_viewport(value: &Value) -> Option<(f64, f64)> {
    let pair = |w: Option<f64>, h: Option<f64>| -> Option<(f64, f64)> {
        let (w, h) = (w?, h?);
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
    };
    for (wk, hk) in [
        ("viewportWidth", "viewportHeight"),
        ("viewport_width", "viewport_height"),
        ("screenWidth", "screenHeight"),
        ("screen_width", "screen_height"),
    ] {
        if let Some(dims) = pair(
            value.get(wk).and_then(Value::as_f64),
            value.get(hk).and_then(Value::as_f64),
        ) {
            return Some(dims);
        }
    }
    for container in ["viewport", "screenSize", "screen_size", "geometry"] {
        if let Some(obj) = value.get(container).and_then(Value::as_object) {
            for (wk, hk) in [
                ("pointWidth", "pointHeight"),
                ("point_width", "point_height"),
                ("width", "height"),
            ] {
                if let Some(dims) = pair(
                    obj.get(wk).and_then(Value::as_f64),
                    obj.get(hk).and_then(Value::as_f64),
                ) {
                    return Some(dims);
                }
            }
        }
    }
    None
}

/// Cuts an observe reply's `elements` to `max_elements` and `return_bytes` using 4-tier
/// bottom-bar-preserving priority (Tier 1: `is_secure` + bottom 25% navigation/action bars ->
/// Tier 2: interactive controls -> Tier 3: top 15% headers/navigation -> Tier 4: body content),
/// restoring original `@eN` document order among kept elements.
///
/// Records `totalElements` (before any cut), `returnedElements`, and `elementsTruncated`.
/// Only `elements` shrinks, so lock, secure, curtain flags, and `keyboardSummary` always stay.
///
/// Run after [`attach_observe_image`]: its secure-element check must see the full list.
pub(super) fn fit_observe_elements(
    value: &mut Value,
    max_elements: Option<usize>,
    return_bytes: usize,
) {
    normalize_keyboard_summary(value);
    let Some(slot) = value.get_mut("elements").and_then(Value::as_array_mut) else {
        return;
    };
    let elements = std::mem::take(slot);
    let total = elements.len();
    let max_count = max_elements.map_or(total, |max| max.min(total));
    let viewport_height = infer_viewport_height(value, &elements);

    let Some(obj) = value.as_object_mut() else {
        return;
    };
    // Measure the rest of the reply with the widest count fields it can end up with: the count
    // only shrinks, and `false` is one byte longer than `true`.
    obj.insert("totalElements".into(), json!(total));
    obj.insert("returnedElements".into(), json!(max_count));
    obj.insert("elementsTruncated".into(), json!(false));
    let budget = return_bytes.saturating_sub(PHONE_RESULT_WRAPPER_BYTES);
    let base_used = json_len(value);

    // Fast path: everything fits both count and byte budgets without reordering.
    let sizes: Vec<usize> = elements.iter().map(json_len).collect();
    let all_elements_bytes: usize = sizes
        .iter()
        .copied()
        .sum::<usize>()
        .saturating_add(total.saturating_sub(1));
    if total <= max_count && base_used.saturating_add(all_elements_bytes) <= budget {
        if let Some(obj) = value.as_object_mut() {
            obj.insert("returnedElements".into(), json!(total));
            obj.insert("elementsTruncated".into(), json!(false));
            obj.insert("elements".into(), Value::Array(elements));
        }
        return;
    }

    // 4-tier priority ranking: (tier ASC, original_index ASC).
    let mut ranked: Vec<(u8, usize)> = elements
        .iter()
        .enumerate()
        .map(|(idx, el)| (observe_element_tier(el, viewport_height), idx))
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut keep_flags = vec![false; total];
    let mut used = base_used;
    let mut kept = 0usize;
    for (_tier, idx) in ranked {
        if kept >= max_count {
            break;
        }
        let next = used
            .saturating_add(sizes[idx])
            .saturating_add(usize::from(kept > 0));
        if next > budget {
            continue;
        }
        keep_flags[idx] = true;
        used = next;
        kept += 1;
    }

    // Restore original `@eN` document order among retained elements.
    let kept_elements: Vec<Value> = elements
        .into_iter()
        .enumerate()
        .filter_map(|(idx, el)| keep_flags[idx].then_some(el))
        .collect();

    if let Some(obj) = value.as_object_mut() {
        obj.insert("returnedElements".into(), json!(kept_elements.len()));
        obj.insert(
            "elementsTruncated".into(),
            json!(kept_elements.len() < total),
        );
        obj.insert("elements".into(), Value::Array(kept_elements));
    }
}

/// Compact JSON length of `value` without building the string.
fn json_len(value: &Value) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    match serde_json::to_writer(&mut counter, value) {
        Ok(()) => counter.0,
        Err(_) => usize::MAX,
    }
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(PNG_SIGNATURE) {
        Some("image/png")
    } else if bytes.starts_with(JPEG_SIGNATURE) {
        Some("image/jpeg")
    } else {
        None
    }
}

fn valid_box(b: &BoundingBox) -> bool {
    b.x.is_finite()
        && b.y.is_finite()
        && b.width.is_finite()
        && b.height.is_finite()
        && b.width > 0.0
        && b.height > 0.0
}

const TIER_B_COVER_TOLERANCE_PT: f64 = 1.0;

/// Validates Tier-B partial password masking metadata (`hasPasswordField: true` + non-empty valid
/// `maskedRegions` covering every `is_secure` element's bounds). Returns `None` (fail closed) on
/// any missing, malformed, or uncovered secure field.
fn validate_tier_b_masked_regions(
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
    // Fail closed when any two viewport/scale metadata fields disagree by more than 1 pixel
    // across the image dimensions (even a few percent drift can shift coordinates by tens of
    // pixels on high-resolution screens, exceeding blackout padding).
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
fn redact_phone_image_regions(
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

#[cfg(test)]
#[path = "phone_observe_image_tests.rs"]
mod tier_b_tests;
