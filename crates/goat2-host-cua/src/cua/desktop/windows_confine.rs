//! Windows confinement for desktop input and capture.
//!
//! A failed background pointer dispatch never promotes the window. Legacy GDI 32-bit captures
//! store a zero alpha byte for an opaque pixel; those bytes are forced to `0xFF` before the
//! picture is kept. Interaction lease directories must be readable by the current user only.

use serde_json::{Map, Value, json};

/// Codes whose failure must not become a foreground retry.
const POINTER_FAILURE_CODES: &[&str] = &["background_pointer_failed", "background_uipi_blocked"];

fn failure_code(map: &Map<String, Value>) -> Option<&str> {
    map.get("code")
        .and_then(Value::as_str)
        .or_else(|| {
            map.get("error")
                .and_then(Value::as_object)
                .and_then(|err| err.get("code"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            map.get("refusal")
                .and_then(Value::as_object)
                .and_then(|refusal| refusal.get("code"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|code| !code.is_empty())
}

/// What to do after a background pointer dispatch fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerFailureAction {
    /// Do not promote. A later call may ask for headed delivery explicitly.
    FailClosed,
}

/// A failed background dispatch is never promoted, even when the caller may use headed delivery
/// on a later call.
pub fn after_background_pointer_failure(_explicit_headed: bool) -> PointerFailureAction {
    PointerFailureAction::FailClosed
}

/// Drop a driver's foreground escalation hint on a background pointer failure so nothing downstream
/// can treat the failure as permission to raise the window, and strip misleading `delivery_failed`
/// escalations from unverifiable replies that carry no failure error code.
pub fn strip_silent_foreground_promotion(map: &mut Map<String, Value>) {
    let code = failure_code(map);
    if code.is_some_and(|code| POINTER_FAILURE_CODES.contains(&code)) {
        map.remove("escalation");
        map.insert("promotion".into(), json!("refused"));
        map.insert("headed_required".into(), Value::Bool(true));
        return;
    }
    let unverifiable = map.get("effect").and_then(Value::as_str) == Some("unverifiable");
    let delivery_failed_escalation = map
        .get("escalation")
        .and_then(Value::as_object)
        .and_then(|esc| esc.get("reason"))
        .and_then(Value::as_str)
        == Some("delivery_failed");
    if unverifiable && code.is_none() && delivery_failed_escalation {
        map.remove("escalation");
    }
}

/// True when every ACE names only `user_sid` and at least one ACE is present.
/// A null or empty DACL is not user-only.
pub fn aces_are_user_only(ace_sids: &[&[u8]], user_sid: &[u8]) -> bool {
    !ace_sids.is_empty() && ace_sids.iter().all(|sid| *sid == user_sid)
}

/// Force the alpha byte of a legacy GDI 32-bit `BI_RGB` bitmap to opaque `0xFF`.
/// Returns whether `bytes` was that kind of bitmap and was rewritten.
pub fn normalize_legacy_gdi_alpha(bytes: &mut [u8]) -> bool {
    if bytes.len() < 54 || bytes[0] != b'B' || bytes[1] != b'M' {
        return false;
    }
    let Ok(off_bytes) = bytes[10..14].try_into() else {
        return false;
    };
    let Ok(header_bytes) = bytes[14..18].try_into() else {
        return false;
    };
    let off = u32::from_le_bytes(off_bytes) as usize;
    let header = u32::from_le_bytes(header_bytes);
    if header < 40 || off > bytes.len() {
        return false;
    }
    let Ok(width_bytes) = bytes[18..22].try_into() else {
        return false;
    };
    let Ok(height_bytes) = bytes[22..26].try_into() else {
        return false;
    };
    let Ok(planes_bytes) = bytes[26..28].try_into() else {
        return false;
    };
    let Ok(bpp_bytes) = bytes[28..30].try_into() else {
        return false;
    };
    let Ok(comp_bytes) = bytes[30..34].try_into() else {
        return false;
    };
    let width = i32::from_le_bytes(width_bytes);
    let height = i32::from_le_bytes(height_bytes);
    let planes = u16::from_le_bytes(planes_bytes);
    let bpp = u16::from_le_bytes(bpp_bytes);
    let compression = u32::from_le_bytes(comp_bytes);
    if planes != 1 || bpp != 32 || compression != 0 || width <= 0 || height == 0 {
        return false;
    }
    let width = width as usize;
    let height = height.unsigned_abs() as usize;
    let Some(stride) = width.checked_mul(4) else {
        return false;
    };
    let Some(rows) = stride.checked_mul(height) else {
        return false;
    };
    let Some(end) = off.checked_add(rows) else {
        return false;
    };
    if end > bytes.len() {
        return false;
    }
    for row in 0..height {
        let start = off + row * stride;
        for px in 0..width {
            bytes[start + px * 4 + 3] = 0xFF;
        }
    }
    true
}

/// Pixel size of a legacy 32-bit GDI bitmap, after or before alpha normalization.
pub fn legacy_gdi_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 54 || bytes[0] != b'B' || bytes[1] != b'M' {
        return None;
    }
    let header = u32::from_le_bytes(bytes[14..18].try_into().ok()?);
    if header < 40 {
        return None;
    }
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    if width <= 0 || height == 0 || bpp != 32 {
        return None;
    }
    Some((width as u32, height.unsigned_abs()))
}

/// Force every 4th byte of a packed BGRA buffer to opaque `0xFF`.
pub fn normalize_bgra_alpha(bytes: &mut [u8]) -> bool {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(4) {
        return false;
    }
    for px in bytes.chunks_exact_mut(4) {
        px[3] = 0xFF;
    }
    true
}

/// A PNG whose every pixel has alpha 0 but some color is the legacy GDI capture written out as PNG.
/// Those pixels become opaque. A genuinely blank image is left alone.
pub fn normalize_png_gdi_alpha(bytes: &mut Vec<u8>) -> bool {
    let Ok(image) = crate::screen::bounded_image::decode(bytes) else {
        return false;
    };
    let Some(rgba) = image.as_rgba8() else {
        return false;
    };
    if !rgba.pixels().all(|pixel| pixel[3] == 0) {
        return false;
    }
    if rgba
        .pixels()
        .all(|pixel| pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0)
    {
        return false;
    }
    let mut opaque = rgba.clone();
    for pixel in opaque.pixels_mut() {
        pixel[3] = 0xFF;
    }
    let mut encoded = Vec::new();
    if image::DynamicImage::ImageRgba8(opaque)
        .write_to(
            &mut std::io::Cursor::new(&mut encoded),
            image::ImageFormat::Png,
        )
        .is_err()
    {
        return false;
    }
    *bytes = encoded;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_failure_never_promotes_and_strips_escalation() {
        assert_eq!(
            after_background_pointer_failure(true),
            PointerFailureAction::FailClosed
        );
        assert!(!aces_are_user_only(&[], b"user"));
        assert!(aces_are_user_only(&[b"user"], b"user"));
        assert!(!aces_are_user_only(&[b"user", b"other"], b"user"));
        let mut map = json!({"code": "background_pointer_failed", "escalation": {"recommended": "foreground"}});
        strip_silent_foreground_promotion(map.as_object_mut().unwrap());
        assert!(map.get("escalation").is_none());
        assert_eq!(map["promotion"], "refused");
        assert_eq!(map["headed_required"], true);
        assert_eq!(map["code"], "background_pointer_failed");

        let mut uipi = json!({
            "effect": "refused",
            "error": {"code": "background_uipi_blocked"},
            "escalation": {"target": "foreground", "reason": "delivery_failed"}
        });
        strip_silent_foreground_promotion(uipi.as_object_mut().unwrap());
        assert!(uipi.get("escalation").is_none());
        assert_eq!(uipi["promotion"], "refused");
        assert_eq!(uipi["headed_required"], true);
        assert_eq!(uipi["error"]["code"], "background_uipi_blocked");
    }

    #[test]
    fn unverifiable_reply_without_error_code_strips_delivery_failed_escalation() {
        let mut reply = json!({
            "effect": "unverifiable",
            "route": "background",
            "escalation": {"target": "foreground", "reason": "delivery_failed"}
        });
        strip_silent_foreground_promotion(reply.as_object_mut().unwrap());
        assert!(reply.get("escalation").is_none());
        assert!(reply.get("promotion").is_none());
        assert!(reply.get("headed_required").is_none());

        // Non-delivery_failed escalation reasons stay intact.
        let mut unconfirmed = json!({
            "effect": "unverifiable",
            "escalation": {"target": "foreground", "reason": "effect_unconfirmed"}
        });
        strip_silent_foreground_promotion(unconfirmed.as_object_mut().unwrap());
        assert_eq!(unconfirmed["escalation"]["reason"], "effect_unconfirmed");

        // Replies carrying a real failure error code keep their escalation (unless pointer-confined).
        for mut coded in [
            json!({
                "effect": "unverifiable",
                "code": "send_failed",
                "escalation": {"target": "foreground", "reason": "delivery_failed"}
            }),
            json!({
                "effect": "unverifiable",
                "error": {"code": "send_failed"},
                "escalation": {"target": "foreground", "reason": "delivery_failed"}
            }),
            json!({
                "effect": "unverifiable",
                "refusal": {"code": "send_failed"},
                "escalation": {"target": "foreground", "reason": "delivery_failed"}
            }),
        ] {
            strip_silent_foreground_promotion(coded.as_object_mut().unwrap());
            assert_eq!(coded["escalation"]["reason"], "delivery_failed");
        }

        // Refused replies without pointer-failure codes are not altered here.
        let mut refused = json!({
            "effect": "refused",
            "escalation": {"target": "foreground", "reason": "delivery_failed"}
        });
        strip_silent_foreground_promotion(refused.as_object_mut().unwrap());
        assert_eq!(refused["escalation"]["reason"], "delivery_failed");
    }

    #[test]
    fn legacy_gdi_alpha_becomes_opaque() {
        let mut bmp = vec![0_u8; 58];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[10..14].copy_from_slice(&54_u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40_u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&1_i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1_i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1_u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&32_u16.to_le_bytes());
        bmp[54] = 1;
        bmp[55] = 2;
        bmp[56] = 3;
        bmp[57] = 0;
        assert!(normalize_legacy_gdi_alpha(&mut bmp));
        assert_eq!(bmp[57], 0xFF);
        assert_eq!(legacy_gdi_size(&bmp), Some((1, 1)));
        assert_eq!(&bmp[54..57], &[1, 2, 3]);
    }

    #[test]
    fn a_png_export_of_a_zero_alpha_gdi_bitmap_becomes_opaque() {
        let mut image = image::RgbaImage::new(1, 1);
        image.put_pixel(0, 0, image::Rgba([9, 8, 7, 0]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(normalize_png_gdi_alpha(&mut bytes));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [9, 8, 7, 255]);
    }

    #[test]
    fn a_png_wider_than_the_decode_limit_is_left_alone() {
        // Zero alpha with colour: only its 16,385 px side keeps this picture from being rewritten.
        let image = image::RgbaImage::from_pixel(16_385, 1, image::Rgba([9, 8, 7, 0]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let before = bytes.clone();
        assert!(!normalize_png_gdi_alpha(&mut bytes));
        assert_eq!(bytes, before);
    }
}
