//! What a screenshot asks for: the part of the page or window, the size and the encoding.

use crate::screen::image_ingest::{ImageCodec, ImageDetail, IngestOptions, SCALE_RANGE};
use goat2_contracts::screen_relay::{ScreenTabImageFormat, ScreenTabScreenshotRegion};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default)]
pub struct ShotOptions {
    pub region: Option<ScreenTabScreenshotRegion>,
    pub format: Option<ScreenTabImageFormat>,
    pub quality: Option<u8>,
    pub scale: Option<f64>,
    pub detail: ImageDetail,
    pub dedupe: bool,
}

/// Why screenshot options were refused, before anything was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShotOptionError {
    pub message: &'static str,
    pub next_step: &'static str,
}

fn invalid_arg(message: &'static str, next_step: &'static str) -> ShotOptionError {
    ShotOptionError { message, next_step }
}

/// A logical rectangle widened to whole logical pixels.
fn region_of(value: &Value) -> Result<ScreenTabScreenshotRegion, ShotOptionError> {
    let Some(rect) = value.as_object() else {
        return Err(invalid_arg(
            "crop must be an object with x, y, width, and height; nothing was sent.",
            "Pass crop: { x, y, width, height } with positive width and height.",
        ));
    };
    let side = |key: &str| {
        rect.get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && (0.0..=f64::from(i32::MAX)).contains(n))
    };
    let (Some(x), Some(y), Some(width), Some(height)) =
        (side("x"), side("y"), side("width"), side("height"))
    else {
        return Err(invalid_arg(
            "crop requires non-negative x, y and positive width, height; nothing was sent.",
            "Pass crop: { x, y, width, height } in viewport pixels (window points for an app), with x >= 0, y >= 0, width > 0, and height > 0.",
        ));
    };
    if width <= 0.0 || height <= 0.0 {
        return Err(invalid_arg(
            "crop width and height must be positive; nothing was sent.",
            "Pass crop: { x, y, width, height } with width > 0 and height > 0.",
        ));
    }
    let span = |start: f64, length: f64| {
        let from = start.floor();
        (from as u32, ((start + length).ceil() - from) as u32)
    };
    let ((x, width), (y, height)) = (span(x, width), span(y, height));
    Ok(ScreenTabScreenshotRegion {
        x,
        y,
        width,
        height,
    })
}

impl ShotOptions {
    pub fn parse(args: &Value) -> Result<Self, ShotOptionError> {
        let region = match (args.get("crop"), args.get("region")) {
            (Some(crop), Some(region)) if crop != region => {
                return Err(invalid_arg(
                    "Pass either crop or region, not both; nothing was sent.",
                    "region is another name for crop.",
                ));
            }
            (Some(rect), _) | (None, Some(rect)) => Some(region_of(rect)?),
            (None, None) => None,
        };
        let format = match args.get("format") {
            None => None,
            Some(v) => match v.as_str() {
                Some("png") => Some(ScreenTabImageFormat::Png),
                Some("jpeg") => Some(ScreenTabImageFormat::Jpeg),
                _ => {
                    return Err(invalid_arg(
                        "format must be \"png\" or \"jpeg\"; nothing was sent.",
                        "Omit format or pass \"png\" or \"jpeg\".",
                    ));
                }
            },
        };
        let quality = match args.get("quality") {
            None => None,
            Some(v) => match v.as_u64().filter(|n| (1..=100).contains(n)) {
                Some(q) => Some(q as u8),
                None => {
                    return Err(invalid_arg(
                        "quality must be an integer from 1 to 100; nothing was sent.",
                        "Pass quality between 1 and 100.",
                    ));
                }
            },
        };
        let scale = match args.get("scale") {
            None => None,
            Some(v) => match v.as_f64().filter(|n| SCALE_RANGE.contains(n)) {
                Some(scale) => Some(scale),
                None => {
                    return Err(invalid_arg(
                        "scale must be a number from 0.1 to 2; nothing was sent.",
                        "Pass scale: 0.5 for an overview at half size.",
                    ));
                }
            },
        };
        let detail = match args.get("detail").map(Value::as_str) {
            None | Some(Some("auto")) => ImageDetail::Auto,
            Some(Some("high")) => ImageDetail::High,
            Some(_) => {
                return Err(invalid_arg(
                    "detail must be \"auto\" or \"high\"; nothing was sent.",
                    "Omit detail for a long edge of 1280 pixels, or pass \"high\" for up to 2048.",
                ));
            }
        };
        let dedupe = match args.get("dedupe") {
            None => false,
            Some(Value::Bool(dedupe)) => *dedupe,
            Some(_) => {
                return Err(invalid_arg(
                    "dedupe must be a boolean; nothing was sent.",
                    "Pass dedupe: true to leave out a picture you already have.",
                ));
            }
        };
        Ok(Self {
            region,
            format,
            quality,
            scale,
            detail,
            dedupe,
        })
    }

    /// How to size and encode a capture with this many pixels per logical pixel.
    pub fn ingest(&self, pixels_per_point: f64) -> IngestOptions {
        IngestOptions {
            detail: self.detail,
            scale: self.scale,
            pixels_per_point,
            crop: None,
            codec: self.format.map(|format| match format {
                ScreenTabImageFormat::Png => ImageCodec::Png,
                ScreenTabImageFormat::Jpeg => ImageCodec::Jpeg,
            }),
            quality: self.quality,
            max_edge: None,
            always_encode: false,
        }
    }
}
