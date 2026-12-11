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
            let all_bounds: Vec<BoundingBox> = parsed_elements
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|el| el.bounds)
                .collect();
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
                &all_bounds,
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

/// Cuts an observe reply's `elements` to `max_elements`, then drops trailing elements until the
/// reply, wrapped as the cell wraps it, fits `return_bytes`. Records `totalElements` (before any
/// cut), `returnedElements` and `elementsTruncated`. Only `elements` shrinks, so lock, secure
/// and curtain flags always stay. When even an empty list does not fit, the reply is left over
/// the limit and the cell refuses it `reply_too_large`.
///
/// Run after [`attach_observe_image`]: its secure-element check must see the full list.
pub(super) fn fit_observe_elements(
    value: &mut Value,
    max_elements: Option<usize>,
    return_bytes: usize,
) {
    let Some(slot) = value.get_mut("elements").and_then(Value::as_array_mut) else {
        return;
    };
    let mut elements = std::mem::take(slot);
    let total = elements.len();
    let by_count = max_elements.map_or(total, |max| max.min(total));
    elements.truncate(by_count);
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    // Measure the rest of the reply with the widest count fields it can end up with: the count
    // only shrinks, and `false` is one byte longer than `true`.
    obj.insert("totalElements".into(), json!(total));
    obj.insert("returnedElements".into(), json!(by_count));
    obj.insert("elementsTruncated".into(), json!(false));
    let budget = return_bytes.saturating_sub(PHONE_RESULT_WRAPPER_BYTES);
    let mut used = json_len(value);
    let mut kept = 0;
    for (index, element) in elements.iter().enumerate() {
        // Compact JSON arrays are `[a,b,...]`: each element after the first adds one comma.
        let next = used
            .saturating_add(json_len(element))
            .saturating_add(usize::from(index > 0));
        if next > budget {
            break;
        }
        used = next;
        kept = index + 1;
    }
    elements.truncate(kept);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("returnedElements".into(), json!(kept));
        obj.insert("elementsTruncated".into(), json!(kept < total));
        obj.insert("elements".into(), Value::Array(elements));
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
            let w = obj
                .get("pointWidth")
                .or_else(|| obj.get("point_width"))
                .or_else(|| obj.get("width"))
                .and_then(Value::as_f64);
            let h = obj
                .get("pointHeight")
                .or_else(|| obj.get("point_height"))
                .or_else(|| obj.get("height"))
                .and_then(Value::as_f64);
            let Some(scale) = pair(w, h) else {
                return ViewportScale::Invalid;
            };
            candidates.push(scale);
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
    if !saw_metadata {
        return ViewportScale::Absent;
    }
    let Some(&(first_x, first_y)) = candidates.first() else {
        return ViewportScale::Invalid;
    };
    // Fail closed when multiple viewport/scale metadata fields disagree materially.
    const MAX_RELATIVE_SCALE_DRIFT: f64 = 0.05;
    for &(sx, sy) in &candidates[1..] {
        let dx = (sx - first_x).abs() / first_x.max(sx);
        let dy = (sy - first_y).abs() / first_y.max(sy);
        if dx > MAX_RELATIVE_SCALE_DRIFT || dy > MAX_RELATIVE_SCALE_DRIFT {
            return ViewportScale::Invalid;
        }
    }
    ViewportScale::Explicit(first_x, first_y)
}

/// Backward-compatible Android 1:1 pixel-scale verifier for Tier-B sidecars that omit ALL
/// explicit viewport/scale metadata. Succeeds ONLY when:
/// 1. `platform` is explicitly Android (`physical_android` or `android_emulator`),
/// 2. `all_bounds` is non-empty, EVERY element and masked box fits within `[0..img_w, 0..img_h]`,
///    and the observed element tree spans >75% of both screenshot axes (`max_x1 > 0.75 * img_w`
///    and `max_y1 > 0.75 * img_h`) — ruling out both downscaled images and `>= 1.5x/2x/3x`
///    logical-point coordinate spaces, and
/// 3. every interior pixel inside every masked/secure box is already solid `#808080`.
fn verified_android_premasked_scale(
    value: &Value,
    rgba: &image::RgbaImage,
    regions: &[BoundingBox],
    secure_bounds: &[BoundingBox],
    all_bounds: &[BoundingBox],
) -> Option<(f64, f64)> {
    let platform = value.get("platform").and_then(Value::as_str)?;
    if !matches!(platform, "physical_android" | "android_emulator") {
        return None;
    }
    if all_bounds.is_empty() {
        return None;
    }
    let (img_w, img_h) = rgba.dimensions();
    let max_w = f64::from(img_w);
    let max_h = f64::from(img_h);
    let mut max_right = 0.0_f64;
    let mut max_bottom = 0.0_f64;
    for rect in all_bounds {
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.width < 0.0
            || rect.height < 0.0
            || rect.x < -1.0
            || rect.y < -1.0
            || rect.x + rect.width > max_w + 1.0
            || rect.y + rect.height > max_h + 1.0
        {
            return None;
        }
        max_right = max_right.max(rect.x + rect.width);
        max_bottom = max_bottom.max(rect.y + rect.height);
    }
    // Elements must span >75% of both axes in pixel coordinates to prove 1:1 scale (ruling out
    // 1.5x / 2x / 3x point spaces where all coordinates would sit in a smaller sub-quadrant).
    if max_right <= max_w * 0.75 || max_bottom <= max_h * 0.75 {
        return None;
    }
    let mask_gray = image::Rgba([0x80, 0x80, 0x80, 255]);
    for rect in regions.iter().chain(secure_bounds.iter()) {
        if !valid_box(rect)
            || rect.x < 0.0
            || rect.y < 0.0
            || rect.x + rect.width > max_w
            || rect.y + rect.height > max_h
        {
            return None;
        }
        let x0 = rect.x.floor() as u32;
        let y0 = rect.y.floor() as u32;
        let x1 = (rect.x + rect.width).ceil() as u32;
        let y1 = (rect.y + rect.height).ceil() as u32;
        if x1 <= x0 || y1 <= y0 || x1 > img_w || y1 > img_h {
            return None;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                if *rgba.get_pixel(x, y) != mask_gray {
                    return None;
                }
            }
        }
    }
    Some((1.0, 1.0))
}

/// Defense-in-depth host-side blackout of every `maskedRegions` rectangle and every `is_secure`
/// element box on a Tier-B phone screenshot. Fails closed (`None`) if viewport scale is invalid,
/// contradictory, or missing (unless verified Android `#808080` pre-masked with full 1:1
/// coordinate-space proof), geometry is out-of-bounds, or image decode/encode fails.
fn redact_phone_image_regions(
    bytes: &[u8],
    value: &Value,
    regions: &[BoundingBox],
    secure_bounds: &[BoundingBox],
    all_bounds: &[BoundingBox],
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
        ViewportScale::Absent => {
            verified_android_premasked_scale(value, &rgba, regions, secure_bounds, all_bounds)?
        }
        ViewportScale::Invalid => return None,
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
mod tier_b_tests {
    use super::*;

    fn make_red_png_base64(width: u32, height: u32) -> String {
        let mut img = image::RgbaImage::new(width, height);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([255, 0, 0, 255]);
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(out)
    }

    fn base_reply(b64: &str) -> PhoneReply {
        PhoneReply {
            value: json!({
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "hasPasswordField": true,
                "viewportWidth": 100.0,
                "viewportHeight": 200.0,
                "maskedRegions": [{ "x": 10.0, "y": 50.0, "width": 80.0, "height": 20.0 }],
                "elements": [
                    {
                        "elementRef": { "snapshotId": "snap_1", "refId": "@e1" },
                        "role": "static_text",
                        "label": "Sign in",
                        "value": "Sign in",
                        "bounds": { "x": 10.0, "y": 10.0, "width": 80.0, "height": 20.0 },
                        "enabled": true,
                        "isSecure": false
                    },
                    {
                        "elementRef": { "snapshotId": "snap_1", "refId": "@e2" },
                        "role": "secure_text_field",
                        "label": "Password",
                        "value": null,
                        "bounds": { "x": 10.0, "y": 50.0, "width": 80.0, "height": 20.0 },
                        "enabled": true,
                        "isSecure": true
                    }
                ],
                "screenshotBase64": b64,
            }),
            effect: Effect::NotSent,
            image: None,
        }
    }

    #[test]
    fn phone_observe_image_allows_tier_b_redacted_png_and_blocks_tier_a_curtain() {
        let b64 = make_red_png_base64(200, 400);
        let clear = CurtainSnapshot {
            active: false,
            epoch: 7,
        };

        // 1) Valid Tier-B password screen: host paints black over maskedRegions and keeps public pixels.
        let mut ok_reply = base_reply(&b64);
        attach_observe_image(&mut ok_reply, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(ok_reply.value["imageIncluded"], json!(true));
        assert_eq!(ok_reply.value["tierBRedacted"], json!(true));
        let image = ok_reply.image.expect("Tier-B redacted PNG attached");
        assert_eq!(image.mime_type, "image/png");
        let decoded = image::load_from_memory(&image.bytes).unwrap().into_rgba8();
        // Inside secure field (x=10..90 -> px 20..180, y=50..70 -> px 100..140): solid black.
        assert_eq!(*decoded.get_pixel(100, 120), image::Rgba([0, 0, 0, 255]));
        // Inside public label (x=10..90 -> px 20..180, y=10..30 -> px 20..60): stays bright red.
        assert_eq!(*decoded.get_pixel(100, 40), image::Rgba([255, 0, 0, 255]));

        // 2) Tier-A curtain / lock / secureScreenDetected always fails closed even with maskedRegions.
        for (field, val) in [
            ("locked", json!(true)),
            ("secureScreenDetected", json!(true)),
            ("privacyCurtainActive", json!(true)),
        ] {
            let mut blocked = base_reply(&b64);
            blocked.value[field] = val;
            attach_observe_image(&mut blocked, true, clear, clear, 512 * 1024).unwrap();
            assert_eq!(
                blocked.value["imageIncluded"],
                json!(false),
                "Tier-A {field}=true must withhold pixels"
            );
            assert!(blocked.image.is_none());
        }
        let mut curtain_active = base_reply(&b64);
        attach_observe_image(
            &mut curtain_active,
            true,
            clear,
            CurtainSnapshot {
                active: true,
                epoch: 8,
            },
            512 * 1024,
        )
        .unwrap();
        assert_eq!(curtain_active.value["imageIncluded"], json!(false));
        assert!(curtain_active.image.is_none());

        // 3) Uncovered secure field or missing hasPasswordField / viewport fails closed.
        let mut uncovered = base_reply(&b64);
        uncovered.value["maskedRegions"] =
            json!([{ "x": 10.0, "y": 50.0, "width": 20.0, "height": 20.0 }]);
        attach_observe_image(&mut uncovered, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(uncovered.value["imageIncluded"], json!(false));
        assert!(uncovered.image.is_none());

        let mut no_flag = base_reply(&b64);
        no_flag.value["hasPasswordField"] = json!(false);
        attach_observe_image(&mut no_flag, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(no_flag.value["imageIncluded"], json!(false));
        assert!(no_flag.image.is_none());

        let mut no_viewport = base_reply(&b64);
        no_viewport
            .value
            .as_object_mut()
            .unwrap()
            .remove("viewportWidth");
        no_viewport
            .value
            .as_object_mut()
            .unwrap()
            .remove("viewportHeight");
        attach_observe_image(&mut no_viewport, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(no_viewport.value["imageIncluded"], json!(false));
        assert!(no_viewport.image.is_none());

        // 4) P1-4: Empty elements list with hasPasswordField=true + valid maskedRegions MUST still
        //    run host-side blackout (never pass raw unredacted pixels through).
        let mut empty_els_with_regions = base_reply(&b64);
        empty_els_with_regions.value["elements"] = json!([]);
        attach_observe_image(&mut empty_els_with_regions, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(empty_els_with_regions.value["imageIncluded"], json!(true));
        assert_eq!(empty_els_with_regions.value["tierBRedacted"], json!(true));
        let empty_img = empty_els_with_regions.image.expect("host-redacted png");
        let empty_dec = image::load_from_memory(&empty_img.bytes)
            .unwrap()
            .into_rgba8();
        assert_eq!(*empty_dec.get_pixel(100, 120), image::Rgba([0, 0, 0, 255]));

        // 5) P1-4: Contradictory or malformed metadata with empty secure elements MUST fail closed.
        let mut pw_true_no_regions = base_reply(&b64);
        pw_true_no_regions.value["elements"] = json!([]);
        pw_true_no_regions.value["maskedRegions"] = json!([]);
        attach_observe_image(&mut pw_true_no_regions, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(pw_true_no_regions.value["imageIncluded"], json!(false));
        assert!(pw_true_no_regions.image.is_none());

        let mut pw_false_with_regions = base_reply(&b64);
        pw_false_with_regions.value["elements"] = json!([]);
        pw_false_with_regions.value["hasPasswordField"] = json!(false);
        attach_observe_image(&mut pw_false_with_regions, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(pw_false_with_regions.value["imageIncluded"], json!(false));
        assert!(pw_false_with_regions.image.is_none());

        let mut malformed_els = base_reply(&b64);
        malformed_els.value["elements"] = json!([]);
        malformed_els.value["hasPasswordField"] = json!(false);
        malformed_els.value["maskedRegions"] = json!([]);
        malformed_els.value["elementsMalformed"] = json!(true);
        attach_observe_image(&mut malformed_els, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(malformed_els.value["imageIncluded"], json!(false));
        assert!(malformed_els.image.is_none());
    }

    fn make_android_premasked_png_base64(
        width: u32,
        height: u32,
        gray_rect: (u32, u32, u32, u32),
    ) -> String {
        let mut img = image::RgbaImage::new(width, height);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            if x >= gray_rect.0 && x < gray_rect.2 && y >= gray_rect.1 && y < gray_rect.3 {
                *pixel = image::Rgba([0x80, 0x80, 0x80, 255]);
            } else {
                *pixel = image::Rgba([255, 0, 0, 255]);
            }
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(out)
    }

    #[test]
    fn tier_b_android_premasked_gray_png_without_viewport_is_preserved_and_overpainted_black() {
        let clear = CurtainSnapshot {
            active: false,
            epoch: 3,
        };
        let b64_premasked = make_android_premasked_png_base64(200, 400, (10, 50, 90, 70));

        // 1) Android payload omitting viewportWidth/viewportHeight with full-screen 1:1 element
        //    bounds proof and verified #808080 region: preserved and overpainted black.
        let mut android_ok = base_reply(&b64_premasked);
        let obj = android_ok.value.as_object_mut().unwrap();
        obj.remove("viewportWidth");
        obj.remove("viewportHeight");
        obj.insert("platform".into(), json!("physical_android"));
        obj["elements"].as_array_mut().unwrap().push(json!({
            "elementRef": { "snapshotId": "snap_1", "refId": "@e3" },
            "role": "button",
            "label": "Submit",
            "value": null,
            "bounds": { "x": 10.0, "y": 330.0, "width": 180.0, "height": 50.0 },
            "enabled": true,
            "isSecure": false
        }));
        attach_observe_image(&mut android_ok, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(android_ok.value["imageIncluded"], json!(true));
        assert_eq!(android_ok.value["tierBRedacted"], json!(true));
        let img = android_ok
            .image
            .expect("Android pre-masked Tier-B PNG kept");
        let dec = image::load_from_memory(&img.bytes).unwrap().into_rgba8();
        assert_eq!(*dec.get_pixel(50, 60), image::Rgba([0, 0, 0, 255]));
        assert_eq!(*dec.get_pixel(50, 20), image::Rgba([255, 0, 0, 255]));

        // 1b) Android payload omitting viewport whose elements sit inside top-left sub-quadrant
        //     (cannot distinguish 1x from 2x/3x) MUST fail closed even if pixels at 1x are #808080.
        let mut android_ambiguous_scale = base_reply(&b64_premasked);
        let obj = android_ambiguous_scale.value.as_object_mut().unwrap();
        obj.remove("viewportWidth");
        obj.remove("viewportHeight");
        obj.insert("platform".into(), json!("physical_android"));
        attach_observe_image(&mut android_ambiguous_scale, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(android_ambiguous_scale.value["imageIncluded"], json!(false));
        assert!(android_ambiguous_scale.image.is_none());

        // 1c) Contradictory viewport metadata on Android MUST fail closed and NEVER fall back to
        //     the #808080 gray-patch check.
        let mut android_contradictory = base_reply(&b64_premasked);
        let obj = android_contradictory.value.as_object_mut().unwrap();
        obj.insert("platform".into(), json!("physical_android"));
        obj.insert("scaleFactor".into(), json!(3.0)); // contradicts 200/100 = 2.0
        obj["elements"].as_array_mut().unwrap().push(json!({
            "elementRef": { "snapshotId": "snap_1", "refId": "@e3" },
            "role": "button",
            "label": "Submit",
            "value": null,
            "bounds": { "x": 10.0, "y": 330.0, "width": 180.0, "height": 50.0 },
            "enabled": true,
            "isSecure": false
        }));
        attach_observe_image(&mut android_contradictory, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(android_contradictory.value["imageIncluded"], json!(false));
        assert!(android_contradictory.image.is_none());

        // 2) Android payload without viewport whose pixels inside maskedRegion are NOT #808080:
        //    MUST fail closed (`imageIncluded: false`).
        let b64_unmasked = make_red_png_base64(200, 400);
        let mut android_unmasked = base_reply(&b64_unmasked);
        let obj = android_unmasked.value.as_object_mut().unwrap();
        obj.remove("viewportWidth");
        obj.remove("viewportHeight");
        obj.insert("platform".into(), json!("physical_android"));
        attach_observe_image(&mut android_unmasked, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(android_unmasked.value["imageIncluded"], json!(false));
        assert!(android_unmasked.image.is_none());

        // 3) iOS / missing platform without viewport MUST fail closed even if pixels are #808080
        //    (cannot infer 1x vs 2x/3x safely).
        for plat in [Some("physical_ios"), Some("ios_simulator"), None] {
            let mut ios_no_vp = base_reply(&b64_premasked);
            let obj = ios_no_vp.value.as_object_mut().unwrap();
            obj.remove("viewportWidth");
            obj.remove("viewportHeight");
            if let Some(p) = plat {
                obj.insert("platform".into(), json!(p));
            }
            attach_observe_image(&mut ios_no_vp, true, clear, clear, 512 * 1024).unwrap();
            assert_eq!(
                ios_no_vp.value["imageIncluded"],
                json!(false),
                "platform {plat:?} without viewport must fail closed"
            );
            assert!(ios_no_vp.image.is_none());
        }

        // 4) High-scale (6x) 1pt-tolerance edge case: isSecure element extends 0.9pt beyond
        //    maskedRegion; scale-aware enclosure + direct secure element blackout must cover every
        //    pixel of the secure element (never leave an unredacted red edge).
        let b64_hiscale = make_red_png_base64(600, 1200);
        let mut hiscale = base_reply(&b64_hiscale);
        hiscale.value["maskedRegions"] =
            json!([{ "x": 10.9, "y": 50.9, "width": 78.2, "height": 18.2 }]);
        attach_observe_image(&mut hiscale, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(hiscale.value["imageIncluded"], json!(true));
        let hi_img = hiscale.image.expect("high-scale redacted PNG");
        let hi_dec = image::load_from_memory(&hi_img.bytes).unwrap().into_rgba8();
        // Element starts at x=10.0pt -> px 60, y=50.0pt -> px 300; must be solid black.
        assert_eq!(*hi_dec.get_pixel(60, 300), image::Rgba([0, 0, 0, 255]));
        assert_eq!(*hi_dec.get_pixel(539, 419), image::Rgba([0, 0, 0, 255]));

        // 5) Out-of-bounds maskedRegion or contradictory viewportWidth vs scaleFactor fails closed.
        let mut oob = base_reply(&b64_unmasked);
        oob.value["maskedRegions"] = json!([{ "x": 10.0, "y": 50.0, "width": 80.0, "height": 20.0 }, { "x": 500.0, "y": 50.0, "width": 20.0, "height": 20.0 }]);
        attach_observe_image(&mut oob, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(oob.value["imageIncluded"], json!(false));
        assert!(oob.image.is_none());

        let mut mismatch = base_reply(&b64_unmasked);
        mismatch.value["scaleFactor"] = json!(3.0); // contradicts 200/100 = 2.0
        attach_observe_image(&mut mismatch, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(mismatch.value["imageIncluded"], json!(false));
        assert!(mismatch.image.is_none());
    }
}
