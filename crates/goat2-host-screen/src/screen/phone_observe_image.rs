//! Fail-closed screenshot extraction for `screen.phone().observe({ screenshot / includeMedia })`.

use base64::Engine as _;
use goat2_phone::{CurtainSnapshot, ObservedElement};
use serde_json::{Value, json};

use super::{AppImage, Effect, PhoneError, PhoneReply};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: &[u8; 2] = &[0xFF, 0xD8];

/// Strips raw `screenshotBase64` from an observe reply and, when `include_image` is requested and
/// all fail-closed privacy/lock checks pass, attaches the decoded image as `reply.image` with a
/// matching `imageRef` and `imageIncluded: true` so `goat_screen_run` returns a real image block.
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
        if bytes.len() > image_bytes_limit as usize {
            return Err(PhoneError::new(
                "image_too_large",
                "The phone screenshot exceeded the cell's image limit.",
                Effect::NotSent,
            )
            .with_next_step("Raise the cell's imageBytes limit or take fewer screenshots."));
        }
        let image_ref = crate::util::new_id("img");
        if let Some(obj) = reply.value.as_object_mut() {
            obj.insert("imageRef".into(), json!(image_ref));
            obj.insert("imageIncluded".into(), json!(true));
            obj.insert("mimeType".into(), json!(mime_type));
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
        obj.insert("imageIncluded".into(), json!(false));
    }
    reply.image = None;
    Ok(())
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
