//! From a pixel of the picture an agent was given to a pixel of the window's capture.
//!
//! The driver captures a window at its own size. What reaches the agent may be a part of that
//! capture, and smaller. Pointer arguments name pixels of the delivered picture, so they are
//! turned into capture pixels once, before any other step reads them: target points, guards,
//! window safety checks and the drawn cursor all count in capture pixels.

use serde_json::{Map, Value};

use super::bound::BoundWindow;
use super::observations::js_number;
use super::target_points::ScreenshotBasis;
use crate::cua::js::js_number_string;
use crate::cua::screen_error::{ScreenRunError, fail};
use crate::screen::image_ingest::{ImageCodec, PixelRect};

/// The delivered picture of a capture: its size, and the part of the capture it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Delivered {
    pub width: f64,
    pub height: f64,
    /// In capture pixels.
    pub crop_x: f64,
    pub crop_y: f64,
    pub crop_width: f64,
    pub crop_height: f64,
}

/// How a capture becomes the picture the agent gets. The same capture bytes with the same plan give
/// the same picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotPlan {
    /// The part of the capture shown, in capture pixels; None for all of it.
    pub crop: Option<PixelRect>,
    pub width: u32,
    pub height: u32,
    pub codec: Option<ImageCodec>,
    pub quality: Option<u8>,
}

const NOT_CLICKABLE: &str = "The pixels of the latest picture cannot be clicked; take a screenshot (crop gives a close-up you can click) and use its [x, y] pixels. Nothing was sent.";

const NO_PICTURE: &str = "No screenshot of this window is current here, so [x, y] pixels have no place; take a new screenshot and use its [x, y] pixels, or an element number from observe(). Nothing was sent.";

fn refused(code: &'static str, next_step: impl Into<String>) -> Box<ScreenRunError> {
    Box::new(fail(code, next_step))
}

fn shot_of<'a>(
    bound: &'a BoundWindow,
    region_id: Option<&str>,
) -> Result<&'a ScreenshotBasis, Box<ScreenRunError>> {
    match region_id {
        Some(id) => bound.screenshots.get(id),
        None if bound.latest_not_clickable => {
            return Err(refused("stale_reference", NOT_CLICKABLE));
        }
        None => bound.latest_screenshot.as_ref(),
    }
    .ok_or_else(|| refused("stale_reference", NO_PICTURE))
}

/// A delivered pixel as a capture pixel. A point of no known picture is refused: its number may
/// come from an earlier picture of any size.
pub fn capture_point(
    bound: &BoundWindow,
    region_id: Option<&str>,
    (x, y): (f64, f64),
) -> Result<(f64, f64), Box<ScreenRunError>> {
    let shot = shot_of(bound, region_id)?;
    let Some(shown) = shot.delivered else {
        return Ok((x, y));
    };
    if !(0.0..shown.width).contains(&x) || !(0.0..shown.height).contains(&y) {
        return Err(refused(
            "invalid_argument",
            format!(
                "Screenshot pixel ({}, {}) is outside the {}x{} px screenshot. Nothing was sent.",
                js_number_string(x),
                js_number_string(y),
                js_number_string(shown.width),
                js_number_string(shown.height),
            ),
        ));
    }
    // Whole capture pixels, as the drivers that take pixels expect.
    let along = |at: f64, shown: f64, start: f64, length: f64, whole: f64| {
        (start + at * length / shown)
            .round()
            .clamp(0.0, (whole - 1.0).max(0.0))
    };
    Ok((
        along(
            x,
            shown.width,
            shown.crop_x,
            shown.crop_width,
            shot.pixel_width,
        ),
        along(
            y,
            shown.height,
            shown.crop_y,
            shown.crop_height,
            shot.pixel_height,
        ),
    ))
}

fn map_pairs(
    bound: &BoundWindow,
    args: &mut Map<String, Value>,
    pairs: &[(&str, &str)],
) -> Result<(), Box<ScreenRunError>> {
    if args.contains_key("coordinate_space") || args.contains_key("elementRef") {
        return Ok(());
    }
    let region_id = args
        .get("regionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    for (x_key, y_key) in pairs {
        let at = |key: &str| {
            args.get(key)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
        };
        if let (Some(x), Some(y)) = (at(x_key), at(y_key)) {
            let (x, y) = capture_point(bound, region_id.as_deref(), (x, y))?;
            args.insert((*x_key).to_owned(), js_number(x));
            args.insert((*y_key).to_owned(), js_number(y));
        }
    }
    Ok(())
}

/// Pointer arguments with every delivered pixel turned into a capture pixel.
pub fn capture_args(
    bound: &BoundWindow,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ScreenRunError>> {
    let mut out = args.clone();
    map_pairs(
        bound,
        &mut out,
        &[("x", "y"), ("from_x", "from_y"), ("to_x", "to_y")],
    )?;
    for end in ["fromEnd", "toEnd"] {
        if let Some(end) = out.get_mut(end).and_then(Value::as_object_mut) {
            map_pairs(bound, end, &[("x", "y")])?;
        }
    }
    Ok(out)
}

/// A rectangle read off the latest screenshot (a zoom in between changes nothing), in capture
/// pixels: whole pixels that cover it.
pub fn capture_rect(
    bound: &BoundWindow,
    (x1, y1, x2, y2): (f64, f64, f64, f64),
) -> Result<(f64, f64, f64, f64), Box<ScreenRunError>> {
    let Some((shot, shown)) = bound
        .latest_screenshot
        .as_ref()
        .and_then(|shot| Some((shot, shot.delivered?)))
    else {
        return Ok((x1, y1, x2, y2));
    };
    let along = |at: f64, shown: f64, start: f64, length: f64| start + at * length / shown;
    let rect = (
        along(x1.max(0.0), shown.width, shown.crop_x, shown.crop_width).floor(),
        along(y1.max(0.0), shown.height, shown.crop_y, shown.crop_height).floor(),
        along(
            x2.min(shown.width),
            shown.width,
            shown.crop_x,
            shown.crop_width,
        )
        .ceil()
        .min(shot.pixel_width),
        along(
            y2.min(shown.height),
            shown.height,
            shown.crop_y,
            shown.crop_height,
        )
        .ceil()
        .min(shot.pixel_height),
    );
    if rect.2 <= rect.0 || rect.3 <= rect.1 {
        return Err(refused(
            "invalid_argument",
            "That rectangle lies outside the latest screenshot. Nothing was sent.",
        ));
    }
    Ok(rect)
}

#[cfg(test)]
#[path = "shot_delivery_tests.rs"]
mod tests;
