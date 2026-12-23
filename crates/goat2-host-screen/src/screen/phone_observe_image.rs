//! Fail-closed screenshot extraction for `screen.phone().observe({ screenshot / includeMedia })`,
//! capture `ScreenContext` consistency verification, per-caller screenshot cache isolation,
//! and the cut of an observe reply's `elements` to the cell's return limit.

use base64::Engine as _;
use goat2_phone::{BoundingBox, CurtainSnapshot, ObservedElement};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use serde_json::{Value, json};

use super::{
    AppImage, Effect, PHONE_IMAGE_BUDGET_NEXT_STEP, PHONE_RESULT_WRAPPER_BYTES, PhoneError,
    PhoneReply,
};
use crate::screen::image_ingest::picture_fingerprint;

#[path = "phone_observe_redaction.rs"]
mod redaction;
#[path = "phone_screen_context.rs"]
mod screen_context;

use redaction::{
    infer_viewport_height, observe_element_tier, redact_phone_image_regions,
    validate_tier_b_masked_regions,
};
pub use screen_context::{
    CachedPhoneScreenshot, CallerScreenshotCache, LastPhoneShot, MAX_CACHED_SCREENSHOTS,
    ScreenContext, ScreenContextMismatch, ScreenOrientation, ScreenshotCallerKey,
    extract_pre_capture_context, extract_screen_context, validate_post_image_consistency,
    validate_screen_context_consistency,
};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: &[u8; 2] = &[0xFF, 0xD8];

/// JPEG quality of a screenshot re-encoded at its full size.
const REENCODE_FULL_QUALITY: u8 = 80;
/// JPEG quality of a screenshot that also had to be made smaller.
const REENCODE_SCALED_QUALITY: u8 = 60;
/// A budget of at least this percent of the full-size JPEG gets a full-size try at
/// [REENCODE_SCALED_QUALITY]: the lower quality alone often saves that much, and text stays sharp.
const REENCODE_FULL_AGAIN_PERCENT: usize = 70;
/// The smallest copy tried: (each side scaled to this percent, JPEG quality).
const REENCODE_SMALLEST: (u32, u8) = (25, 40);
/// Scaled copies tried before the smallest one: the calculated size, and one correction.
const REENCODE_SCALED_TRIES: usize = 2;

/// Most pixel memory a screenshot may take when decoded for re-encoding (a 4K phone screen
/// decodes to about 40 MB).
pub(super) const REENCODE_MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;

/// Strips raw `screenshotBase64` from an observe reply and, when `include_image` is requested and
/// all fail-closed privacy/lock/context checks pass, attaches the decoded image as `reply.image`.
#[cfg(test)]
pub(super) fn attach_observe_image(
    reply: &mut PhoneReply,
    include_image: bool,
    curtain_before: CurtainSnapshot,
    curtain_after: CurtainSnapshot,
    image_bytes_limit: u32,
) -> Result<(), PhoneError> {
    attach_observe_image_with_context(
        reply,
        include_image,
        curtain_before,
        curtain_after,
        image_bytes_limit,
        None,
    )
}

/// Same as [`attach_observe_image`], additionally validating pre/post-capture [`ScreenContext`]
/// consistency (dimensions, 180-degree rotation, foreground app, active window) so mismatched or
/// stale captures are never served across app switches or rotations.
#[cfg(test)]
pub(super) fn attach_observe_image_with_context(
    reply: &mut PhoneReply,
    include_image: bool,
    curtain_before: CurtainSnapshot,
    curtain_after: CurtainSnapshot,
    image_bytes_limit: u32,
    pre_context: Option<&ScreenContext>,
) -> Result<(), PhoneError> {
    attach_observe_image_or_unchanged(
        reply,
        include_image,
        curtain_before,
        curtain_after,
        image_bytes_limit,
        pre_context,
        None,
    )
    .map(|_| ())
}

/// Same as [`attach_observe_image_with_context`], and when `last` is given and the admitted, redacted
/// screenshot is that very picture, answers `unchanged: true` with its imageRef and no image, before
/// any re-encoding. Returns what to remember of the picture the caller now has, or None when the
/// screenshot was withheld or not asked for.
pub(super) fn attach_observe_image_or_unchanged(
    reply: &mut PhoneReply,
    include_image: bool,
    curtain_before: CurtainSnapshot,
    curtain_after: CurtainSnapshot,
    image_bytes_limit: u32,
    pre_context: Option<&ScreenContext>,
    last: Option<&LastPhoneShot>,
) -> Result<Option<LastPhoneShot>, PhoneError> {
    let raw_b64 = reply
        .value
        .as_object_mut()
        .and_then(|obj| obj.remove("screenshotBase64"));

    if !include_image {
        return Ok(None);
    }

    let embedded_pre = match extract_pre_capture_context(&reply.value) {
        Ok(ctx) => ctx,
        Err(mismatch) => {
            withhold_reply_image(reply, Some(mismatch));
            return Ok(None);
        }
    };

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
        let img_dims = image_pixel_dimensions(&raw_bytes);
        let post_ctx = extract_screen_context(&reply.value, img_dims);
        // Validate EVERY available pre-capture context (both the host pre-probe and any driver-
        // embedded `preCaptureContext`) so a partial host probe never shadows a driver-reported
        // window switch, dimension change, or ABA flip.
        let mut ctx_result: Result<(), ScreenContextMismatch> = Ok(());
        let pre_contexts: [Option<&ScreenContext>; 2] = [pre_context, embedded_pre.as_ref()];
        let mut checked_any_pre = false;
        for pre in pre_contexts.into_iter().flatten() {
            checked_any_pre = true;
            if img_dims.is_none()
                && (pre.width_px.is_some() || pre.height_px.is_some() || pre.orientation.is_some())
            {
                ctx_result = Err(ScreenContextMismatch::ImageDimensionsMismatch);
                break;
            }
            if let Err(mismatch) = validate_screen_context_consistency(pre, &post_ctx, img_dims) {
                ctx_result = Err(mismatch);
                break;
            }
        }
        if ctx_result.is_ok() && !checked_any_pre {
            if img_dims.is_none()
                && (post_ctx.width_px.is_some()
                    || post_ctx.height_px.is_some()
                    || post_ctx.orientation.is_some())
            {
                ctx_result = Err(ScreenContextMismatch::ImageDimensionsMismatch);
            } else {
                ctx_result = validate_post_image_consistency(&post_ctx, img_dims);
            }
        }
        if let Err(mismatch) = ctx_result {
            withhold_reply_image(reply, Some(mismatch));
            return Ok(None);
        }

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
                withhold_reply_image(reply, None);
                return Ok(None);
            };
            (redacted_png, "image/png", true)
        };
        // The picture passed every privacy check and is redacted; only now is it fingerprinted.
        let hash = picture_fingerprint(&bytes);
        if let Some(last) = last.filter(|last| last.hash == hash) {
            answer_unchanged(reply, last, tier_b_applied);
            return Ok(Some(LastPhoneShot {
                taken_at: std::time::Instant::now(),
                ..last.clone()
            }));
        }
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
        let shot = LastPhoneShot {
            hash,
            image_ref: image_ref.clone(),
            image_dims: image_pixel_dimensions(&bytes),
            scale,
            taken_at: std::time::Instant::now(),
        };
        reply.image = Some(AppImage {
            image_ref,
            mime_type,
            bytes,
        });
        return Ok(Some(shot));
    }

    withhold_reply_image(reply, None);
    Ok(None)
}

/// Names the picture the caller already has instead of sending it again. The size and scale are
/// that picture's, so screenshot points still count in its pixels.
fn answer_unchanged(reply: &mut PhoneReply, last: &LastPhoneShot, tier_b_applied: bool) {
    reply.image = None;
    let Some(obj) = reply.value.as_object_mut() else {
        return;
    };
    for key in ["imageRef", "mimeType", "imageReencoded", "imageScale"] {
        obj.remove(key);
    }
    obj.insert("unchanged".into(), json!(true));
    obj.insert("unchangedFromImageRef".into(), json!(last.image_ref));
    obj.insert("imageIncluded".into(), json!(false));
    if tier_b_applied {
        obj.insert("tierBRedacted".into(), json!(true));
    }
    if let Some((width, height)) = last.image_dims {
        obj.insert("imageWidth".into(), json!(width));
        obj.insert("imageHeight".into(), json!(height));
    }
    if let Some(scale) = last.scale {
        obj.insert("imageScale".into(), json!(scale));
    }
}

fn withhold_reply_image(reply: &mut PhoneReply, mismatch: Option<ScreenContextMismatch>) {
    if let Some(obj) = reply.value.as_object_mut() {
        obj.remove("imageRef");
        obj.remove("imageReencoded");
        obj.remove("imageScale");
        obj.insert("imageIncluded".into(), json!(false));
        if let Some(reason) = mismatch {
            obj.insert("contextMismatch".into(), json!(true));
            obj.insert("contextMismatchReason".into(), json!(reason.reason_code()));
        }
    }
    reply.image = None;
}

/// The percent of each side that brings a JPEG of `len` bytes to `limit`: its length grows with the
/// area, so each side takes the square root.
fn fitting_percent(limit: usize, len: usize) -> f64 {
    (limit as f64 / len.max(1) as f64).sqrt() * 100.0
}

/// Decodes a PNG/JPEG screenshot and returns a JPEG copy that fits `limit` bytes, with the scale
/// applied to each side; `None` when the image cannot be decoded or even the smallest copy does not
/// fit.
///
/// The size is calculated from the length of a full-size JPEG: the source itself when it is one, else
/// one encode at full size, which is returned when it already fits. A PNG's own length says little
/// about its JPEG and would make the copy far smaller than the budget allows. A budget just under that
/// length is first tried at full size with a lower quality. So most screenshots take one or two
/// encodes, and one that only the smallest copy can fit at most five.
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
    let encode = |percent: u32, quality: u8| -> Option<Vec<u8>> {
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
        Some(out)
    };
    let mut full_len = if bytes.starts_with(JPEG_SIGNATURE) {
        bytes.len()
    } else {
        let full = encode(100, REENCODE_FULL_QUALITY)?;
        if full.len() <= limit {
            return Some((full, 1.0));
        }
        full.len()
    };
    if limit.saturating_mul(100) >= full_len.saturating_mul(REENCODE_FULL_AGAIN_PERCENT) {
        let full = encode(100, REENCODE_SCALED_QUALITY)?;
        if full.len() <= limit {
            return Some((full, 1.0));
        }
        full_len = full.len();
    }
    let (smallest, smallest_quality) = REENCODE_SMALLEST;
    let mut percent = fitting_percent(limit, full_len);
    for _ in 0..REENCODE_SCALED_TRIES {
        let whole = (percent.floor() as u32).min(100);
        if whole <= smallest {
            break;
        }
        let out = encode(whole, REENCODE_SCALED_QUALITY)?;
        if out.len() <= limit {
            return Some((out, f64::from(whole) / 100.0));
        }
        // Small text compresses worse than the area says; leave a tenth of room for it.
        percent = f64::from(whole) * fitting_percent(limit, out.len()) / 100.0 * 0.9;
    }
    let out = encode(smallest, smallest_quality)?;
    (out.len() <= limit).then(|| (out, f64::from(smallest) / 100.0))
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
    if bytes.len() >= 24 && bytes.starts_with(PNG_SIGNATURE) && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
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

/// Normalizes explicit logical viewport metadata (`viewport: { width, height }`,
/// `coordinateSpace: "logical"`) and attached screenshot pixel dimensions (`imageWidth`,
/// `imageHeight`) onto an observe reply so callers never confuse resized screenshot pixel
/// coordinates with logical device point coordinates accepted by `phone.tap({ x, y })` /
/// `phone.swipe(...)`.
pub(super) fn attach_observe_coordinate_metadata(
    value: &mut Value,
    attached_image: Option<&AppImage>,
) {
    let logical_dims = extract_logical_viewport(value)
        .or_else(|| infer_logical_viewport_from_pixels_and_scale(value))
        .or_else(|| infer_logical_viewport_from_root_elements(value));
    let image_dims = attached_image.and_then(|img| image_pixel_dimensions(&img.bytes));

    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if let Some((vw, vh)) = logical_dims {
        match obj.get_mut("viewport").and_then(Value::as_object_mut) {
            Some(vp) => {
                vp.entry("width".to_owned()).or_insert_with(|| json!(vw));
                vp.entry("height".to_owned()).or_insert_with(|| json!(vh));
            }
            None => {
                obj.insert("viewport".into(), json!({ "width": vw, "height": vh }));
            }
        }
        obj.entry("coordinateSpace".to_owned())
            .or_insert_with(|| json!("logical"));
    }
    if let Some((iw, ih)) = image_dims {
        obj.insert("imageWidth".into(), json!(iw));
        obj.insert("imageHeight".into(), json!(ih));
    }
}

fn infer_logical_viewport_from_pixels_and_scale(value: &Value) -> Option<(f64, f64)> {
    let scale = value
        .get("scaleFactor")
        .or_else(|| value.get("scale_factor"))
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)?;
    let ctx = extract_screen_context(value, None);
    let (pw, ph) = (ctx.width_px?, ctx.height_px?);
    let (lw, lh) = (f64::from(pw) / scale, f64::from(ph) / scale);
    (lw.is_finite() && lh.is_finite() && lw > 0.0 && lh > 0.0).then_some((lw, lh))
}

fn infer_logical_viewport_from_root_elements(value: &Value) -> Option<(f64, f64)> {
    let elements = value.get("elements").and_then(Value::as_array)?;
    let mut best_w = 0.0_f64;
    let mut best_h = 0.0_f64;
    for el in elements {
        let Some(b) = el.get("bounds") else {
            continue;
        };
        let (Some(x), Some(y), Some(w), Some(h)) = (
            b.get("x").and_then(Value::as_f64),
            b.get("y").and_then(Value::as_f64),
            b.get("width").and_then(Value::as_f64),
            b.get("height").and_then(Value::as_f64),
        ) else {
            continue;
        };
        if [x, y, w, h].iter().all(|v| v.is_finite())
            && (-1.0..=1.0).contains(&x)
            && (-1.0..=1.0).contains(&y)
            && w >= 200.0
            && h >= 300.0
        {
            best_w = best_w.max(w);
            best_h = best_h.max(h);
        }
    }
    (best_w > 0.0 && best_h > 0.0).then_some((best_w, best_h))
}

/// Cuts an observe reply's `elements` to `max_elements` and `return_bytes` using 4-tier
/// bottom-bar-preserving priority, restoring original `@eN` document order among kept elements.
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
    obj.insert("totalElements".into(), json!(total));
    obj.insert("returnedElements".into(), json!(max_count));
    obj.insert("elementsTruncated".into(), json!(false));
    let budget = return_bytes.saturating_sub(PHONE_RESULT_WRAPPER_BYTES);
    let base_used = json_len(value);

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

#[cfg(test)]
use image::{ImageEncoder as _, codecs::png::PngEncoder};

#[cfg(test)]
#[path = "phone_observe_image_tests.rs"]
mod tier_b_tests;
