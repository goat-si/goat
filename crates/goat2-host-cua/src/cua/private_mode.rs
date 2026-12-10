use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const PRIVATE_MODE_ENV: &str = "GOAT2_CUA_PRIVATE_MODE";
/// Forward-compatible allowlisted driver environment variables for DisplayMaskPolicy.
/// Host-side capture masking (`evaluate_capture_privacy`, `scrub_secure_elements_in_tree`,
/// `extract_secure_redact_rects`) enforces privacy regardless of whether the pinned driver
/// binary reads these env vars.
pub const DRIVER_ALLOWED_PIDS_ENV: &str = "CUA_DRIVER_ALLOWED_PIDS";
pub const DRIVER_EXCLUDED_BUNDLES_ENV: &str = "CUA_DRIVER_EXCLUDED_BUNDLES";
pub const DRIVER_SECRET_FILL_HOST_KEY_ENV: &str = "CUA_DRIVER_SECRET_FILL_HOST_KEY";
/// Re-exported from `manifest::EXCLUDED_BUNDLE_IDS` (SSOT across manifest, display mask policy,
/// and the macOS Swift helper).
pub const DEFAULT_EXCLUDED_MASK_BUNDLES: &[&str] = super::manifest::EXCLUDED_BUNDLE_IDS;

pub fn parse_private_mode_flag(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}
pub fn is_private_mode_enabled_from_env() -> bool {
    parse_private_mode_flag(std::env::var(PRIVATE_MODE_ENV).ok().as_deref())
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RedactRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl RedactRect {
    pub fn is_empty(&self) -> bool {
        !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
    }
    pub fn normalize(self) -> Self {
        let (x, width) = if self.width < 0.0 {
            (self.x + self.width, -self.width)
        } else {
            (self.x, self.width)
        };
        let (y, height) = if self.height < 0.0 {
            (self.y + self.height, -self.height)
        } else {
            (self.y, self.height)
        };
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn clamp_to(self, max_width: f64, max_height: f64) -> Option<Self> {
        if self.is_empty()
            || !max_width.is_finite()
            || !max_height.is_finite()
            || max_width <= 0.0
            || max_height <= 0.0
        {
            return None;
        }
        let x = self.x.max(0.0);
        let y = self.y.max(0.0);
        let right = (self.x + self.width).min(max_width);
        let bottom = (self.y + self.height).min(max_height);
        let rect = Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        };
        (!rect.is_empty()).then_some(rect)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayMaskPolicy {
    pub allowed_pids: Vec<u32>,
    pub excluded_bundle_ids: Vec<String>,
    pub redact_rects: Vec<RedactRect>,
    pub private_mode_enabled: bool,
}
fn normalize_bundle(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    (!value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
    .then_some(value)
}
impl DisplayMaskPolicy {
    pub fn default_security(private_mode_enabled: bool) -> Self {
        Self {
            allowed_pids: vec![],
            excluded_bundle_ids: super::manifest::excluded_bundle_ids()
                .iter()
                .map(|s| (*s).into())
                .collect(),
            redact_rects: vec![],
            private_mode_enabled,
        }
    }
    pub fn with_allowed_pids(mut self, pids: impl IntoIterator<Item = u32>) -> Self {
        self.allowed_pids = pids.into_iter().filter(|p| *p > 0).collect();
        self
    }
    pub fn with_excluded_bundles(mut self, bundles: impl IntoIterator<Item = String>) -> Self {
        self.excluded_bundle_ids.extend(bundles);
        self
    }
    pub fn with_redact_rects(mut self, rects: Vec<RedactRect>) -> Self {
        self.redact_rects = rects;
        self
    }
    pub fn should_mask_window(&self, pid: u64, bundle_id: Option<&str>) -> bool {
        let excluded_by_manifest = bundle_id.is_some_and(super::manifest::is_excluded_application);
        let bundle = bundle_id.and_then(normalize_bundle);
        excluded_by_manifest
            || bundle.as_ref().is_some_and(|b| {
                super::manifest::excluded_bundle_ids().contains(&b.as_str())
                    || self
                        .excluded_bundle_ids
                        .iter()
                        .filter_map(|v| normalize_bundle(v))
                        .any(|v| v == *b)
            })
            || (!self.allowed_pids.is_empty()
                && !self.allowed_pids.iter().any(|p| u64::from(*p) == pid))
    }
    pub fn to_driver_env(&self) -> Vec<(String, String)> {
        let pids = self
            .allowed_pids
            .iter()
            .copied()
            .filter(|p| *p > 0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let bundles = self
            .excluded_bundle_ids
            .iter()
            .filter_map(|v| normalize_bundle(v))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(",");
        let mut entries = Vec::new();
        if !pids.is_empty() {
            entries.push((DRIVER_ALLOWED_PIDS_ENV.into(), pids));
        }
        entries.push((DRIVER_EXCLUDED_BUNDLES_ENV.into(), bundles));
        entries
    }
    pub fn to_watch_params(&self, watch_id: &str) -> Value {
        json!({"watchId": watch_id, "privateMode": self.private_mode_enabled, "allowedPids": self.allowed_pids, "excludedBundleIds": self.excluded_bundle_ids, "redactRects": self.redact_rects})
    }
}
pub fn is_private_browsing_title(title: &str, _bundle_id: Option<&str>) -> bool {
    let title = title.trim().to_lowercase();
    [
        "private browsing",
        "incognito",
        "inprivate",
        "private",
        "[private browsing]",
    ]
    .contains(&title.as_str())
        || [
            " — private browsing",
            " - private browsing",
            " (incognito)",
            " - incognito",
            " - inprivate",
            " [inprivate]",
            " — private",
            " [private browsing]",
        ]
        .iter()
        .any(|s| title.ends_with(s))
}
#[derive(Debug, PartialEq, Eq)]
pub enum CapturePrivacyVerdict {
    Allowed,
    Refused {
        code: &'static str,
        reason: &'static str,
    },
}
pub fn evaluate_capture_privacy(
    policy: &DisplayMaskPolicy,
    pid: u64,
    bundle_id: Option<&str>,
    window_title: Option<&str>,
    secure_input_active: bool,
) -> CapturePrivacyVerdict {
    if policy.should_mask_window(pid, bundle_id) {
        return CapturePrivacyVerdict::Refused {
            code: "appNotApproved",
            reason: "window is excluded by display mask policy",
        };
    }
    if secure_input_active {
        return CapturePrivacyVerdict::Refused {
            code: "privateMode",
            reason: "secure input active",
        };
    }
    if policy.private_mode_enabled
        && window_title.is_some_and(|title| is_private_browsing_title(title, bundle_id))
    {
        return CapturePrivacyVerdict::Refused {
            code: "privateMode",
            reason: "private browsing window",
        };
    }
    CapturePrivacyVerdict::Allowed
}
/// Default safety margin (in physical image pixels) added on each side of every redacted rect.
pub const DEFAULT_REDACT_MARGIN_PX: u32 = 4;

const MAX_REDACT_IMAGE_DIM: u32 = 16_384;
const MAX_REDACT_IMAGE_PIXELS: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RedactCoordSpace {
    /// Rectangles are already in physical image pixel coordinates (`0..width`, `0..height`).
    ImagePixels,
    /// Rectangles are in window-local logical points (`0..window_width`, `0..window_height`),
    /// scaled to image pixels by `(img_w / window_width, img_h / window_height)`.
    WindowPoints {
        window_width: f64,
        window_height: f64,
    },
    /// Rectangles are in screen-absolute logical points; window origin `(window_x, window_y)` is
    /// subtracted first, then scaled by `(img_w / window_width, img_h / window_height)`.
    ScreenPoints {
        window_x: f64,
        window_y: f64,
        window_width: f64,
        window_height: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageRedactionError {
    UnsupportedMimeType,
    InvalidImageDimensions,
    DimensionMismatch {
        expected: (u32, u32),
        actual: (u32, u32),
    },
    InvalidCoordinateSpace,
    InvalidRect,
    DecodeFailed(&'static str),
    EncodeFailed(&'static str),
}

impl ImageRedactionError {
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::UnsupportedMimeType => "unsupported_mime_type",
            Self::InvalidImageDimensions => "invalid_image_dimensions",
            Self::DimensionMismatch { .. } => "dimension_mismatch",
            Self::InvalidCoordinateSpace => "invalid_coordinate_space",
            Self::InvalidRect => "invalid_rect",
            Self::DecodeFailed(reason) => reason,
            Self::EncodeFailed(reason) => reason,
        }
    }
}

impl std::fmt::Display for ImageRedactionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedMimeType => write!(f, "unsupported image mime type"),
            Self::InvalidImageDimensions => write!(f, "invalid or zero image dimensions"),
            Self::DimensionMismatch { expected, actual } => write!(
                f,
                "image dimensions mismatch: expected {}x{}, got {}x{}",
                expected.0, expected.1, actual.0, actual.1
            ),
            Self::InvalidCoordinateSpace => write!(f, "invalid redaction coordinate space"),
            Self::InvalidRect => write!(f, "invalid or non-finite redaction rectangle"),
            Self::DecodeFailed(reason) => write!(f, "image decode failed ({reason})"),
            Self::EncodeFailed(reason) => write!(f, "image encode failed ({reason})"),
        }
    }
}

impl std::error::Error for ImageRedactionError {}

pub fn map_redact_rects_to_pixels(
    rects: &[RedactRect],
    coord_space: RedactCoordSpace,
    img_width: u32,
    img_height: u32,
    safety_margin_px: u32,
) -> Result<Vec<PixelRect>, ImageRedactionError> {
    if img_width == 0
        || img_height == 0
        || img_width > MAX_REDACT_IMAGE_DIM
        || img_height > MAX_REDACT_IMAGE_DIM
        || (img_width as usize).saturating_mul(img_height as usize) > MAX_REDACT_IMAGE_PIXELS
    {
        return Err(ImageRedactionError::InvalidImageDimensions);
    }
    let (origin_x, origin_y, scale_x, scale_y) = match coord_space {
        RedactCoordSpace::ImagePixels => (0.0, 0.0, 1.0, 1.0),
        RedactCoordSpace::WindowPoints {
            window_width,
            window_height,
        } => {
            if !window_width.is_finite()
                || !window_height.is_finite()
                || window_width <= 0.0
                || window_height <= 0.0
            {
                return Err(ImageRedactionError::InvalidCoordinateSpace);
            }
            (
                0.0,
                0.0,
                f64::from(img_width) / window_width,
                f64::from(img_height) / window_height,
            )
        }
        RedactCoordSpace::ScreenPoints {
            window_x,
            window_y,
            window_width,
            window_height,
        } => {
            if !window_x.is_finite()
                || !window_y.is_finite()
                || !window_width.is_finite()
                || !window_height.is_finite()
                || window_width <= 0.0
                || window_height <= 0.0
            {
                return Err(ImageRedactionError::InvalidCoordinateSpace);
            }
            (
                window_x,
                window_y,
                f64::from(img_width) / window_width,
                f64::from(img_height) / window_height,
            )
        }
    };
    let margin = f64::from(safety_margin_px);
    let max_w = f64::from(img_width);
    let max_h = f64::from(img_height);
    let mut mapped = Vec::with_capacity(rects.len());
    for rect in rects {
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
        {
            return Err(ImageRedactionError::InvalidRect);
        }
        let r = rect.normalize();
        if r.is_empty() {
            return Err(ImageRedactionError::InvalidRect);
        }
        let lx0 = r.x - origin_x;
        let ly0 = r.y - origin_y;
        let lx1 = lx0 + r.width;
        let ly1 = ly0 + r.height;
        let px0 = ((lx0 * scale_x).floor() - margin).clamp(0.0, max_w) as u32;
        let py0 = ((ly0 * scale_y).floor() - margin).clamp(0.0, max_h) as u32;
        let px1 = ((lx1 * scale_x).ceil() + margin).clamp(0.0, max_w) as u32;
        let py1 = ((ly1 * scale_y).ceil() + margin).clamp(0.0, max_h) as u32;
        if px1 > px0 && py1 > py0 {
            mapped.push(PixelRect {
                x0: px0,
                y0: py0,
                x1: px1,
                y1: py1,
            });
        }
    }
    Ok(mapped)
}

/// Decodes a PNG or Baseline JPEG screenshot, paints opaque black over every mapped `RedactRect`
/// (expanded by `safety_margin_px` and clamped to image bounds), and re-encodes in the same format.
/// Fails closed with a typed `ImageRedactionError` whenever `rects` is non-empty and decoding,
/// dimension validation, coordinate conversion, or re-encoding fails.
pub fn redact_image_bytes(
    bytes: &[u8],
    mime_type: &str,
    rects: &[RedactRect],
    coord_space: RedactCoordSpace,
    expected_dims: Option<(u32, u32)>,
    safety_margin_px: u32,
) -> Result<Vec<u8>, ImageRedactionError> {
    if rects.is_empty() {
        return Ok(bytes.to_vec());
    }
    match mime_type {
        "image/png" => {
            let (width, height, mut rgba) = decode_png_rgba(bytes)?;
            validate_decoded_dims(width, height, expected_dims)?;
            let pixel_rects =
                map_redact_rects_to_pixels(rects, coord_space, width, height, safety_margin_px)?;
            for pr in pixel_rects {
                for y in pr.y0..pr.y1 {
                    let row = (y as usize) * (width as usize) * 4;
                    for x in pr.x0..pr.x1 {
                        let idx = row + (x as usize) * 4;
                        rgba[idx] = 0;
                        rgba[idx + 1] = 0;
                        rgba[idx + 2] = 0;
                        rgba[idx + 3] = 255;
                    }
                }
            }
            encode_png_rgba(width, height, &rgba)
        }
        "image/jpeg" => {
            let (width, height, mut rgb) = decode_jpeg_rgb(bytes)?;
            validate_decoded_dims(width, height, expected_dims)?;
            let pixel_rects =
                map_redact_rects_to_pixels(rects, coord_space, width, height, safety_margin_px)?;
            for pr in pixel_rects {
                // Snap outward to 8x8 DCT block boundaries so every block overlapping a secret
                // region is 100% solid black with zero Gibbs/DCT ringing leakage from neighbors.
                let x0 = pr.x0 & !7;
                let y0 = pr.y0 & !7;
                let x1 = pr.x1.div_ceil(8).saturating_mul(8).min(width);
                let y1 = pr.y1.div_ceil(8).saturating_mul(8).min(height);
                for y in y0..y1 {
                    let row = (y as usize) * (width as usize) * 3;
                    for x in x0..x1 {
                        let idx = row + (x as usize) * 3;
                        rgb[idx] = 0;
                        rgb[idx + 1] = 0;
                        rgb[idx + 2] = 0;
                    }
                }
            }
            encode_jpeg_rgb(width, height, &rgb)
        }
        _ => Err(ImageRedactionError::UnsupportedMimeType),
    }
}

fn validate_decoded_dims(
    width: u32,
    height: u32,
    expected_dims: Option<(u32, u32)>,
) -> Result<(), ImageRedactionError> {
    if width == 0
        || height == 0
        || width > MAX_REDACT_IMAGE_DIM
        || height > MAX_REDACT_IMAGE_DIM
        || (width as usize).saturating_mul(height as usize) > MAX_REDACT_IMAGE_PIXELS
    {
        return Err(ImageRedactionError::InvalidImageDimensions);
    }
    if let Some(expected) = expected_dims
        && expected != (width, height)
    {
        return Err(ImageRedactionError::DimensionMismatch {
            expected,
            actual: (width, height),
        });
    }
    Ok(())
}

pub fn is_secure_role_or_subrole(role: &str, subrole: &str) -> bool {
    let matches_secure = |raw: &str| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "axsecuretextfield"
                | "securetextfield"
                | "secure_text_field"
                | "password"
                | "passwordtext"
                | "password text"
                | "password_text"
                | "role_password_text"
        )
    };
    matches_secure(role) || matches_secure(subrole)
}

fn secure(element: &Map<String, Value>) -> bool {
    let role = element.get("role").and_then(Value::as_str).unwrap_or("");
    let subrole = element.get("subrole").and_then(Value::as_str).unwrap_or("");
    if is_secure_role_or_subrole(role, subrole) {
        return true;
    }
    ["is_password", "isPassword", "secure"]
        .iter()
        .any(|key| element.get(*key).and_then(Value::as_bool) == Some(true))
}

pub fn has_focused_secure_element(state: &Map<String, Value>) -> bool {
    state
        .get("elements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .any(|elem| secure(elem) && elem.get("focused").and_then(Value::as_bool) == Some(true))
}

/// True when any secure element in `state["elements"]` lacks valid non-empty bounds (so partial
/// pixel masking cannot guarantee coverage and must fail closed).
pub fn has_unbounded_secure_element(state: &Map<String, Value>) -> bool {
    state
        .get("elements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .any(|elem| {
            if !secure(elem) {
                return false;
            }
            let valid = elem
                .get("frame")
                .or_else(|| elem.get("bounds"))
                .and_then(Value::as_object)
                .and_then(|b| {
                    let num = |key: &str| b.get(key).and_then(Value::as_f64);
                    let r = RedactRect {
                        x: num("x")?,
                        y: num("y")?,
                        width: num("width").or_else(|| num("w"))?,
                        height: num("height").or_else(|| num("h"))?,
                    };
                    (!r.is_empty()).then_some(r)
                })
                .is_some();
            !valid
        })
}

pub fn extract_existing_redact_rects(state: &Map<String, Value>) -> Vec<RedactRect> {
    state
        .get("redactRects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let b = v.as_object()?;
            let num = |key: &str| b.get(key).and_then(Value::as_f64);
            let r = RedactRect {
                x: num("x")?,
                y: num("y")?,
                width: num("width").or_else(|| num("w"))?,
                height: num("height").or_else(|| num("h"))?,
            };
            (!r.is_empty()).then_some(r)
        })
        .collect()
}

pub fn extract_secure_redact_rects(state: &Map<String, Value>) -> Vec<RedactRect> {
    state
        .get("elements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let element = v.as_object()?;
            if !secure(element) {
                return None;
            }
            let b = element
                .get("frame")
                .or_else(|| element.get("bounds"))?
                .as_object()?;
            let num = |key: &str| b.get(key).and_then(Value::as_f64);
            let r = RedactRect {
                x: num("x")?,
                y: num("y")?,
                width: num("width").or_else(|| num("w"))?,
                height: num("height").or_else(|| num("h"))?,
            };
            (!r.is_empty()).then_some(r)
        })
        .collect()
}
pub fn scrub_secure_elements_in_tree(state: &mut Map<String, Value>) -> usize {
    let Some(elements) = state.get_mut("elements").and_then(Value::as_array_mut) else {
        return 0;
    };
    let mut count = 0;
    for element in elements.iter_mut().filter_map(Value::as_object_mut) {
        if !secure(element) {
            continue;
        }
        let mut changed = false;
        for key in ["value", "value_state"] {
            if let Some(value) = element.get_mut(key)
                && !value.is_null()
                && value.as_str() != Some("")
                && value.as_str() != Some("[redacted]")
            {
                *value = Value::String("[redacted]".into());
                changed = true;
            }
        }
        count += usize::from(changed);
    }
    count
}

// ---------------------------------------------------------------------------
// Pure-Rust PNG (RFC 2083 + RFC 1950/1951) and Baseline JPEG (ITU-T T.81)
// pixel redaction codecs (zero external crate dependencies, fail-closed).
// ---------------------------------------------------------------------------

mod jpeg_decode;
mod jpeg_encode;
mod png;
pub(crate) use jpeg_decode::decode_jpeg_rgb;
#[cfg(test)]
use jpeg_encode::JpegBitWriter;
pub(crate) use jpeg_encode::encode_jpeg_rgb;
pub(crate) use png::{decode_png_rgba, encode_png_rgba};
#[cfg(test)]
mod tests;
