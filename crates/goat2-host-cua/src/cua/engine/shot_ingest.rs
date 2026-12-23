//! Sizing and encoding a window capture for the agent, after redaction.
//!
//! The capture keeps its own pixel size in [ScreenshotBasis]; the delivered size and part are kept
//! beside it, so a pixel of the picture maps back (desktop/shot_delivery.rs).

use super::*;
use crate::cua::desktop::observations::js_number;
use crate::cua::desktop::shot_delivery::Delivered;
use crate::screen::app_port::AppImage;
use crate::screen::image_ingest::{ImageCodec, PixelRect, ingest_or_keep};
use crate::screen::shot_options::ShotOptions;

/// The screenshot options of a call, checked before the driver is asked.
pub(super) fn window_shot_options(
    capture: bool,
    args: &Map<String, Value>,
) -> Result<ShotOptions, Box<AppError>> {
    if !capture {
        return Ok(ShotOptions::default());
    }
    ShotOptions::parse(&Value::Object(args.clone()))
        .map_err(|e| Box::new(not_sent("invalid_argument", e.message, e.next_step)))
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64().filter(|n| n.is_finite())
}

/// The crop, given in window points, as pixels of the capture that cover it.
fn crop_pixels(
    options: &ShotOptions,
    per_point: (f64, f64),
    size: (u32, u32),
) -> Option<PixelRect> {
    let crop = options.region.as_ref()?;
    let span = |start: u32, length: u32, per_point: f64, whole: u32| {
        let from = (f64::from(start) * per_point).floor().min(f64::from(whole)) as u32;
        let end = ((f64::from(start) + f64::from(length)) * per_point)
            .ceil()
            .min(f64::from(whole)) as u32;
        (from, end.saturating_sub(from))
    };
    let (x, width) = span(crop.x, crop.width, per_point.0, size.0);
    let (y, height) = span(crop.y, crop.height, per_point.1, size.1);
    Some(PixelRect {
        x,
        y,
        width,
        height,
    })
}

/// [deliver_screenshot] for a call. A capture that is not delivered is forgotten.
pub(super) fn deliver(
    mut bound: Option<&mut BoundWindow>,
    value: &mut Value,
    image: Option<AppImage>,
    options: &ShotOptions,
    ctx: &AppCallCtx,
) -> Result<Option<AppImage>, Box<AppError>> {
    let Some(image) = image else {
        return Ok(None);
    };
    let remote = goat2_contracts::is_remote_app_thread(&ctx.thread);
    let shown = deliver_screenshot(bound.as_deref_mut(), value, image, options, remote);
    if shown.is_err()
        && let Some(bound) = bound
    {
        // The agent has no picture of this capture, so nothing may count in it. An ephemeral
        // capture was never recorded, and an earlier picture stays.
        if let Some(region_id) = value.get("regionId").and_then(Value::as_str) {
            bound.screenshots.remove(region_id);
            bound
                .latest_screenshot
                .take_if(|shot| shot.region_id == region_id);
        }
    }
    shown.map(Some)
}

/// Cuts, shrinks and encodes a redacted capture, and records in `bound` and `value` how its
/// pixels lie in the window. A picture that cannot be read is delivered as it is, unless the call
/// asked for a part or a size of it.
fn deliver_screenshot(
    bound: Option<&mut BoundWindow>,
    value: &mut Value,
    image: AppImage,
    options: &ShotOptions,
    remote: bool,
) -> Result<AppImage, Box<AppError>> {
    let (Some(width), Some(height)) = (number(value, "pixelWidth"), number(value, "pixelHeight"))
    else {
        return Ok(image);
    };
    let region = value.get("region").cloned().unwrap_or(Value::Null);
    let side = |key: &str, pixels: f64| number(&region, key).filter(|n| *n > 0.0).unwrap_or(pixels);
    let (points_w, points_h) = (side("width", width), side("height", height));
    let per_point = (width / points_w, height / points_h);
    let size = (width.round() as u32, height.round() as u32);
    let mut wanted = options.ingest(per_point.0);
    wanted.crop = crop_pixels(options, per_point, size);
    if wanted.crop.is_some_and(|c| c.width == 0 || c.height == 0) {
        return Err(Box::new(not_sent(
            "invalid_argument",
            "That crop lies outside the window.",
            "Pass crop: { x, y, width, height } in window points, inside the window.",
        )));
    }
    if remote {
        wanted.codec = Some(ImageCodec::Jpeg);
        wanted.max_edge = Some(REMOTE_SCREENSHOT_MAX_EDGE);
    }
    let AppImage {
        image_ref,
        mime_type,
        bytes,
    } = image;
    let shown = ingest_or_keep(bytes, mime_type, size, &wanted).map_err(|_| {
        Box::new(not_sent(
            "invalid_image",
            "The screenshot could not be cut or resized.",
            "Take the screenshot again without crop and scale.",
        ))
    })?;
    let cut = wanted.crop.unwrap_or(PixelRect {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    });
    let delivered = Delivered {
        width: f64::from(shown.width),
        height: f64::from(shown.height),
        crop_x: f64::from(cut.x),
        crop_y: f64::from(cut.y),
        crop_width: f64::from(cut.width),
        crop_height: f64::from(cut.height),
    };
    let one_to_one = wanted.crop.is_none() && (shown.width, shown.height) == size;
    if let Some(bound) = bound
        && let Some(region_id) = value.get("regionId").and_then(Value::as_str)
    {
        let kept = (!one_to_one).then_some(delivered);
        if let Some(shot) = bound.screenshots.get_mut(region_id) {
            shot.delivered = kept;
        }
        if let Some(shot) = bound
            .latest_screenshot
            .as_mut()
            .filter(|s| s.region_id == region_id)
        {
            shot.delivered = kept;
        }
    }
    let part = (
        delivered.crop_width / per_point.0,
        delivered.crop_height / per_point.1,
    );
    let origin = (
        delivered.crop_x / per_point.0,
        delivered.crop_y / per_point.1,
    );
    if let Some(map) = value.as_object_mut() {
        for (key, n) in [
            ("pixelWidth", delivered.width),
            ("pixelHeight", delivered.height),
            ("imageWidth", delivered.width),
            ("imageHeight", delivered.height),
            ("sourceWidth", width),
            ("sourceHeight", height),
            ("scale", delivered.width / part.0),
        ] {
            map.insert(key.into(), js_number(n));
        }
        map.insert(
            "pointsPerPixel".into(),
            json!({"x": js_number(part.0 / delivered.width), "y": js_number(part.1 / delivered.height)}),
        );
        if wanted.crop.is_some() {
            // The part of the window shown, in window points.
            map.insert(
                "crop".into(),
                json!({"x": js_number(origin.0), "y": js_number(origin.1), "width": js_number(part.0), "height": js_number(part.1)}),
            );
        }
        map.insert("mimeType".into(), json!(shown.mime_type));
        map.insert("hash".into(), json!(shown.hash));
    }
    Ok(AppImage {
        image_ref,
        mime_type: shown.mime_type,
        bytes: shown.bytes,
    })
}

#[cfg(test)]
#[path = "shot_ingest_tests.rs"]
mod tests;
