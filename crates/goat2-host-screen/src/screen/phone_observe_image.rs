//! Fail-closed screenshot extraction for `screen.phone().observe({ screenshot / includeMedia })`,
//! and the cut of an observe reply's `elements` to the cell's return limit.

use base64::Engine as _;
use goat2_phone::{CurtainSnapshot, ObservedElement};
use image::codecs::jpeg::JpegEncoder;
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
    let elements_clear = reply
        .value
        .get("elements")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().all(|item| {
                serde_json::from_value::<ObservedElement>(item.clone())
                    .is_ok_and(|el| !el.is_secure)
            })
        });

    let pixels_allowed = curtain_clear
        && flag_false("locked")
        && flag_false("secureScreenDetected")
        && flag_false("privacyCurtainActive")
        && elements_clear;

    if pixels_allowed
        && let Some(b64) = raw_b64.as_ref().and_then(Value::as_str)
        && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
        && let Some(mime_type) = detect_image_mime(&bytes)
    {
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
