//! Screenshot image handling for tab calls: PNG/JPEG dimensions and storing the image for the cell.

use super::*;

pub(super) fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes.get(..8)? != PNG_SIGNATURE || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

pub(super) fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let be16 = |at: usize| -> Option<u32> {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let mut at = 2usize;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            at += 2;
            continue;
        }
        let length = be16(at + 2)? as usize;
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let height = be16(at + 5)?;
            let width = be16(at + 7)?;
            return (width > 0 && height > 0).then_some((width, height));
        }
        if marker == 0xDA || length < 2 {
            return None;
        }
        at += 2 + length;
    }
}

pub(super) fn store_screenshot_image(
    value: &Value,
    images: &Mutex<Vec<AppImage>>,
    image_bytes: usize,
    observation_id: String,
) -> Result<Value, Value> {
    let Some(encoded) = value.get("base64").and_then(Value::as_str) else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot without image data.",
            "Take the screenshot again.",
        ));
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot that could not be decoded.",
            "Take the screenshot again.",
        ));
    };
    let (mime_type, dims) = if bytes.starts_with(&PNG_SIGNATURE) {
        ("image/png", png_dimensions(&bytes))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        ("image/jpeg", jpeg_dimensions(&bytes))
    } else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot that is not a valid PNG or JPEG.",
            "Take the screenshot again.",
        ));
    };
    let pixel_width = value
        .get("pixelWidth")
        .and_then(Value::as_u64)
        .or_else(|| dims.map(|(w, _)| u64::from(w)))
        .or_else(|| value.get("width").and_then(Value::as_u64));
    let pixel_height = value
        .get("pixelHeight")
        .and_then(Value::as_u64)
        .or_else(|| dims.map(|(_, h)| u64::from(h)))
        .or_else(|| value.get("height").and_then(Value::as_u64));
    let width = value.get("width").and_then(Value::as_u64).or(pixel_width);
    let height = value.get("height").and_then(Value::as_u64).or(pixel_height);
    let scale = value
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
        .or_else(|| match (pixel_width, width) {
            (Some(pw), Some(cw)) if cw > 0 => Some(pw as f64 / cw as f64),
            _ => None,
        })
        .unwrap_or(1.0);

    let mut held = images.lock().unwrap();
    let total: usize = held.iter().map(|i| i.bytes.len()).sum();
    if total.saturating_add(bytes.len()) > image_bytes {
        return Err(refused(
            "image_too_large",
            "The screenshot exceeded the cell's image limit.",
            "Raise the cell's imageBytes limit or take fewer screenshots.",
        ));
    }
    let image_ref = crate::util::new_id("img");
    held.push(AppImage {
        image_ref: image_ref.clone(),
        mime_type,
        bytes,
    });
    let mut meta = json!({
        "imageRef": image_ref,
        "mimeType": mime_type,
        "observationId": observation_id,
        "regionId": crate::util::new_id("reg"),
        "scale": scale,
    });
    if let Some(w) = width {
        meta["width"] = json!(w);
    }
    if let Some(h) = height {
        meta["height"] = json!(h);
    }
    if let Some(pw) = pixel_width {
        meta["pixelWidth"] = json!(pw);
    }
    if let Some(ph) = pixel_height {
        meta["pixelHeight"] = json!(ph);
    }
    for key in ["cssWidth", "cssHeight", "dpr", "pageScaleFactor"] {
        if let Some(v) = value
            .get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            meta[key] = json!(v);
        }
    }
    if let Some(vp) = value.get("visualViewport").and_then(Value::as_object) {
        meta["visualViewport"] = Value::Object(vp.clone());
    }
    Ok(meta)
}
