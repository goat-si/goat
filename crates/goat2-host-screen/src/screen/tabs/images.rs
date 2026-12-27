//! Screenshot image handling for tab calls: PNG/JPEG dimensions and storing the image for the cell.

use super::shot_map::captured_size;
use super::*;
use crate::screen::image_ingest::ingest_or_keep;
use crate::screen::screenshot_save::Destination;

/// JPEG quality of a saved .jpg when the call names none.
const SAVED_JPEG_QUALITY: u8 = 90;

pub(super) struct Output {
    pub full_page: bool,
    pub destination: Option<Destination>,
    pub include_image: bool,
}

impl Output {
    pub fn parse(args: &Value, options: &ShotOptions) -> Result<Self, Value> {
        let bad = || {
            invalid_arg(
                "Invalid screenshot options.",
                "Use fullPage without crop. Saving needs a new .png or .jpg path that matches the format; quality is for .jpg. includeImage: false requires path.",
            )
        };
        let flag = |key: &str, default| {
            args.get(key)
                .map_or(Ok(default), |v| v.as_bool().ok_or_else(bad))
        };
        let full_page = flag("fullPage", false)?;
        let include_image = flag("includeImage", true)?;
        if (full_page && options.region.is_some()) || (!include_image && args.get("path").is_none())
        {
            return Err(bad());
        }
        let destination = if let Some(raw) = args.get("path") {
            use goat2_contracts::screen_relay::ScreenTabImageFormat as Format;
            let raw = raw.as_str().ok_or_else(bad)?;
            let jpeg = raw.ends_with(".jpg") || raw.ends_with(".jpeg");
            let other = if jpeg { Format::Png } else { Format::Jpeg };
            if options.format == Some(other)
                || (options.quality.is_some() && !jpeg)
                || options.dedupe
            {
                return Err(bad());
            }
            Some(Destination::resolve(raw).ok_or_else(denied)?)
        } else {
            None
        };
        Ok(Self {
            full_page,
            destination,
            include_image,
        })
    }
}

fn denied() -> Value {
    refused(
        "permission_denied",
        "Cannot create this screenshot.",
        "Use a new .png or .jpg file under an existing workspace or thread scratch directory in a local full-access thread. Links and overwrites are refused.",
    )
}

/// Prepare optional inline bytes before writing, without exposing them to the
/// cell's last-image fallback if the save fails.
pub(super) async fn deliver(
    value: &Value,
    images: &Mutex<Vec<AppImage>>,
    ctx: &TabCallCtx<'_>,
    generation: u64,
    options: &ShotOptions,
    output: Output,
) -> Result<(Value, Option<ShotMap>), (Value, bool)> {
    if output.full_page != (value["fullPage"] == true)
        || (output.destination.is_some() && value["nativePixels"] != true)
    {
        return Err((
            refused(
                "unsupported_op",
                "The browser did not confirm the requested capture mode.",
                "Update the GOAT browser backend and retry.",
            ),
            false,
        ));
    }
    let mut meta = json!({});
    let mut map = None;
    let staged = Mutex::new(Vec::new());
    if output.include_image {
        let (held, budget) = if output.destination.is_some() {
            let used = images
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|i| i.bytes.len())
                .sum();
            (&staged, ctx.image_bytes.saturating_sub(used))
        } else {
            (images, ctx.image_bytes)
        };
        let shot = store_screenshot_image(
            value,
            held,
            budget,
            crate::util::new_id("obs"),
            generation,
            options,
        )
        .map_err(|e| (e, false))?;
        meta = shot.meta;
        if output.full_page {
            meta.as_object_mut().unwrap().remove("regionId");
            meta["fullPage"] = json!(true);
            meta["clickable"] = json!(false);
        } else {
            map = Some(shot.map);
        }
    }
    if let Some(dest) = output.destination {
        let Some(bytes) = value["base64"]
            .as_str()
            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
        else {
            return Err((unusable("Missing PNG data."), false));
        };
        let Some((width, height)) = png_dimensions(&bytes).filter(|&(w, h)| {
            w > 0
                && h > 0
                && w <= 16384
                && h <= 16384
                && u64::from(w) * u64::from(h) <= 64 * 1024 * 1024
        }) else {
            return Err((unusable("Invalid PNG dimensions."), false));
        };
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .ok()
            .filter(|_| value["pixelWidth"] == width && value["pixelHeight"] == height);
        let Some(image) = image else {
            return Err((
                unusable("The screenshot is not a valid PNG of the reported size."),
                false,
            ));
        };
        // The browser always sends the masked pixels as a PNG for a file: a .jpg holds the same ones.
        let bytes = if dest.jpeg {
            let mut encoded = Vec::new();
            let quality = options.quality.unwrap_or(SAVED_JPEG_QUALITY);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality)
                .encode_image(&image.to_rgb8())
                .map_err(|_| {
                    (
                        unusable("The screenshot could not be saved as a JPEG."),
                        false,
                    )
                })?;
            encoded
        } else {
            bytes
        };
        meta["path"] = json!(dest.path());
        meta["bytes"] = json!(bytes.len());
        if output.include_image {
            meta["savedWidth"] = json!(width);
            meta["savedHeight"] = json!(height);
        } else {
            meta["width"] = json!(width);
            meta["height"] = json!(height);
        }
        if Instant::now() >= ctx.deadline {
            return Err((
                refused(
                    "expired",
                    "The screenshot deadline passed.",
                    "Retry with a longer deadline.",
                ),
                false,
            ));
        }
        match tokio::task::spawn_blocking(move || dest.write(&bytes)).await {
            Ok(Ok(())) => images
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(staged.into_inner().unwrap_or_else(|e| e.into_inner())),
            Ok(Err(())) => return Err((denied(), false)),
            Err(_) => {
                return Err((
                    possibly_landed(
                        "unknown_outcome",
                        "Screenshot save interrupted.",
                        "Check the destination before retrying.",
                    ),
                    true,
                ));
            }
        }
    }
    Ok((meta, map))
}

pub(super) fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes.get(..8)? != PNG_SIGNATURE || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

pub(crate) fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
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

/// One screenshot held for the cell: what the cell sees of it, and how its pixels map to the page.
pub(super) struct StoredShot {
    pub meta: Value,
    pub map: ShotMap,
}

pub(super) fn parse_shot(args: &Value) -> Result<ShotOptions, Value> {
    ShotOptions::parse(args).map_err(|e| invalid_arg(e.message, e.next_step))
}

fn unusable(message: &str) -> Value {
    refused("invalid_image", message, "Take the screenshot again.")
}

/// Sizes and encodes a captured picture ([crate::screen::image_ingest]) and holds it for the cell.
pub(super) fn store_screenshot_image(
    value: &Value,
    images: &Mutex<Vec<AppImage>>,
    image_bytes: usize,
    observation_id: String,
    generation: u64,
    options: &ShotOptions,
) -> Result<StoredShot, Value> {
    let Some(encoded) = value.get("base64").and_then(Value::as_str) else {
        return Err(unusable(
            "The desktop returned a screenshot without image data.",
        ));
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Err(unusable(
            "The desktop returned a screenshot that could not be decoded.",
        ));
    };
    let (mime_type, dims) = if bytes.starts_with(&PNG_SIGNATURE) {
        ("image/png", png_dimensions(&bytes))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        ("image/jpeg", jpeg_dimensions(&bytes))
    } else {
        return Err(unusable(
            "The desktop returned a screenshot that is not a valid PNG or JPEG.",
        ));
    };
    let Some(size) = captured_size(value, dims) else {
        return Err(unusable(
            "The desktop returned a screenshot without a size.",
        ));
    };
    let frame = CaptureFrame::read(value, options.region.as_ref(), size);
    let shown = ingest_or_keep(
        bytes,
        mime_type,
        (size.0.round() as u32, size.1.round() as u32),
        &options.ingest(frame.per_css.0),
    )
    .map_err(|_| unusable("The desktop returned a screenshot that could not be resized."))?;
    let map = ShotMap {
        region_id: crate::util::new_id("reg"),
        generation,
        frame,
        source: (
            f64::from(shown.source_width),
            f64::from(shown.source_height),
        ),
        image: (f64::from(shown.width), f64::from(shown.height)),
    };
    let per_pixel = map.css_per_pixel();
    let round = |n: f64| (n * 10_000.0).round() / 10_000.0;
    let mut meta = json!({
        "mimeType": shown.mime_type,
        "observationId": observation_id,
        "regionId": map.region_id.clone(),
        "width": shown.width,
        "height": shown.height,
        "pixelWidth": shown.width,
        "pixelHeight": shown.height,
        "imageWidth": shown.width,
        "imageHeight": shown.height,
        "sourceWidth": shown.source_width,
        "sourceHeight": shown.source_height,
        "scale": round(1.0 / per_pixel.0),
        "pointsPerPixel": {"x": round(per_pixel.0), "y": round(per_pixel.1)},
        "hash": shown.hash,
    });
    if options.region.is_some() {
        meta["crop"] = json!({
            "x": round(frame.origin.0),
            "y": round(frame.origin.1),
            "width": round(map.image.0 * per_pixel.0),
            "height": round(map.image.1 * per_pixel.1),
        });
    }
    // The browser counts the pixels of its capture. The picture may be smaller by now.
    if let Some(dpr) = value["dpr"].as_f64().filter(|v| v.is_finite() && *v > 0.0) {
        meta["dpr"] = json!(round(dpr * map.image.0 / map.source.0));
    }
    for key in ["cssWidth", "cssHeight", "pageScaleFactor"] {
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
    let mut held = images.lock().unwrap_or_else(|e| e.into_inner());
    // The same picture twice in a cell is held, and attached, once.
    if let Some(at) = held.iter().position(|image| image.bytes == shown.bytes) {
        // It is the latest capture again: a cell that names no picture attaches the last one.
        let same = held.remove(at);
        meta["imageRef"] = json!(same.image_ref);
        held.push(same);
        meta["sameAsBefore"] = json!(true);
        return Ok(StoredShot { meta, map });
    }
    let total: usize = held.iter().map(|i| i.bytes.len()).sum();
    if total.saturating_add(shown.bytes.len()) > image_bytes {
        return Err(refused(
            "image_too_large",
            "The screenshot exceeded the cell's image limit.",
            "Pass scale: 0.5 or a crop, raise the cell's imageBytes limit, or take fewer screenshots.",
        ));
    }
    let image_ref = crate::util::new_id("img");
    held.push(AppImage {
        image_ref: image_ref.clone(),
        mime_type: shown.mime_type,
        bytes: shown.bytes,
    });
    meta["imageRef"] = json!(image_ref);
    Ok(StoredShot { meta, map })
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
