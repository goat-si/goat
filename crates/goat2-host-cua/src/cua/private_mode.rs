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

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

struct LsbReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
}

impl<'a> LsbReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buf: 0,
            bits: 0,
        }
    }
    fn read_bits(&mut self, n: u8) -> Result<u32, ImageRedactionError> {
        while self.bits < n {
            let b = *self
                .data
                .get(self.pos)
                .ok_or(ImageRedactionError::DecodeFailed("deflate_eof"))?;
            self.pos += 1;
            self.buf |= u32::from(b) << self.bits;
            self.bits += 8;
        }
        let mask = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
        let val = self.buf & mask;
        self.buf >>= n;
        self.bits -= n;
        Ok(val)
    }
    fn align_byte(&mut self) {
        let drop = self.bits & 7;
        self.buf >>= drop;
        self.bits -= drop;
    }
    fn read_u16_le_aligned(&mut self) -> Result<u16, ImageRedactionError> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }
    fn read_bytes_aligned(&mut self, n: usize) -> Result<Vec<u8>, ImageRedactionError> {
        self.align_byte();
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_bits(8)? as u8);
        }
        Ok(out)
    }
    fn read_u32_be_trailer(&mut self) -> Result<u32, ImageRedactionError> {
        self.align_byte();
        let b0 = self.read_bits(8)?;
        let b1 = self.read_bits(8)?;
        let b2 = self.read_bits(8)?;
        let b3 = self.read_bits(8)?;
        Ok((b0 << 24) | (b1 << 16) | (b2 << 8) | b3)
    }
}

struct InflateHuffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    max_bits: u8,
}

impl InflateHuffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ImageRedactionError> {
        let mut counts = [0u16; 16];
        let mut max_bits = 0u8;
        for &len in lengths {
            if len > 15 {
                return Err(ImageRedactionError::DecodeFailed("deflate_huff_len"));
            }
            if len > 0 {
                counts[len as usize] += 1;
                max_bits = max_bits.max(len);
            }
        }
        if max_bits == 0 {
            return Ok(Self {
                counts,
                symbols: Vec::new(),
                max_bits: 0,
            });
        }
        let mut left = 1i32;
        for &count in &counts[1..=max_bits as usize] {
            left = (left << 1) - i32::from(count);
            if left < 0 {
                return Err(ImageRedactionError::DecodeFailed("deflate_huff_over"));
            }
        }
        let mut offsets = [0usize; 16];
        let mut total = 0usize;
        for bits in 1..=15 {
            offsets[bits] = total;
            total += counts[bits] as usize;
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize];
                symbols[idx] = sym as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Self {
            counts,
            symbols,
            max_bits,
        })
    }

    fn decode(&self, reader: &mut LsbReader<'_>) -> Result<u16, ImageRedactionError> {
        if self.max_bits == 0 {
            return Err(ImageRedactionError::DecodeFailed("deflate_huff_empty"));
        }
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=self.max_bits {
            code |= reader.read_bits(1)? as i32;
            let count = i32::from(self.counts[len as usize]);
            if code - count < first {
                return self
                    .symbols
                    .get(index + (code - first) as usize)
                    .copied()
                    .ok_or(ImageRedactionError::DecodeFailed("deflate_huff_sym"));
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(ImageRedactionError::DecodeFailed("deflate_huff_bad"))
    }
}

fn inflate_zlib(data: &[u8], expected_len: usize) -> Result<Vec<u8>, ImageRedactionError> {
    if data.len() < 6 {
        return Err(ImageRedactionError::DecodeFailed("zlib_short"));
    }
    let cmf = data[0];
    let flg = data[1];
    if (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(ImageRedactionError::DecodeFailed("zlib_header_check"));
    }
    if (cmf & 0x0F) != 8 || (flg & 0x20) != 0 {
        return Err(ImageRedactionError::DecodeFailed("zlib_unsupported"));
    }
    let mut reader = LsbReader::new(&data[2..]);
    let mut out = Vec::with_capacity(expected_len.min(1024 * 1024));
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                let len = reader.read_u16_le_aligned()?;
                let nlen = reader.read_u16_le_aligned()?;
                if len != !nlen {
                    return Err(ImageRedactionError::DecodeFailed("deflate_stored_nlen"));
                }
                if out.len().saturating_add(len as usize) > expected_len {
                    return Err(ImageRedactionError::DecodeFailed("deflate_overflow"));
                }
                let raw = reader.read_bytes_aligned(len as usize)?;
                out.extend_from_slice(&raw);
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    let mut lit_lens = [0u8; 288];
                    lit_lens[0..144].fill(8);
                    lit_lens[144..256].fill(9);
                    lit_lens[256..280].fill(7);
                    lit_lens[280..288].fill(8);
                    let dist_lens = [5u8; 32];
                    (
                        InflateHuffman::from_lengths(&lit_lens)?,
                        InflateHuffman::from_lengths(&dist_lens)?,
                    )
                } else {
                    let hlit = reader.read_bits(5)? as usize + 257;
                    let hdist = reader.read_bits(5)? as usize + 1;
                    let hclen = reader.read_bits(4)? as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return Err(ImageRedactionError::DecodeFailed("deflate_dyn_counts"));
                    }
                    let mut cl_lens = [0u8; 19];
                    for &slot in &CL_ORDER[..hclen] {
                        cl_lens[slot] = reader.read_bits(3)? as u8;
                    }
                    let cl_tree = InflateHuffman::from_lengths(&cl_lens)?;
                    let total = hlit + hdist;
                    let mut lens = Vec::with_capacity(total);
                    while lens.len() < total {
                        let sym = cl_tree.decode(&mut reader)?;
                        match sym {
                            0..=15 => lens.push(sym as u8),
                            16 => {
                                let prev = *lens.last().ok_or(
                                    ImageRedactionError::DecodeFailed("deflate_repeat_empty"),
                                )?;
                                let rep = reader.read_bits(2)? as usize + 3;
                                if lens.len() + rep > total {
                                    return Err(ImageRedactionError::DecodeFailed(
                                        "deflate_repeat_over",
                                    ));
                                }
                                lens.extend(std::iter::repeat_n(prev, rep));
                            }
                            17 => {
                                let rep = reader.read_bits(3)? as usize + 3;
                                if lens.len() + rep > total {
                                    return Err(ImageRedactionError::DecodeFailed(
                                        "deflate_zero_over",
                                    ));
                                }
                                lens.extend(std::iter::repeat_n(0, rep));
                            }
                            18 => {
                                let rep = reader.read_bits(7)? as usize + 11;
                                if lens.len() + rep > total {
                                    return Err(ImageRedactionError::DecodeFailed(
                                        "deflate_zero_over",
                                    ));
                                }
                                lens.extend(std::iter::repeat_n(0, rep));
                            }
                            _ => {
                                return Err(ImageRedactionError::DecodeFailed("deflate_cl_sym"));
                            }
                        }
                    }
                    (
                        InflateHuffman::from_lengths(&lens[..hlit])?,
                        InflateHuffman::from_lengths(&lens[hlit..])?,
                    )
                };
                loop {
                    let sym = lit_tree.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len() >= expected_len {
                            return Err(ImageRedactionError::DecodeFailed("deflate_overflow"));
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else if (257..=285).contains(&sym) {
                        let li = (sym - 257) as usize;
                        let length =
                            usize::from(LEN_BASE[li]) + reader.read_bits(LEN_EXTRA[li])? as usize;
                        let dsym = dist_tree.decode(&mut reader)? as usize;
                        if dsym >= DIST_BASE.len() {
                            return Err(ImageRedactionError::DecodeFailed("deflate_dist_sym"));
                        }
                        let dist = usize::from(DIST_BASE[dsym])
                            + reader.read_bits(DIST_EXTRA[dsym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err(ImageRedactionError::DecodeFailed("deflate_dist_range"));
                        }
                        if out.len().saturating_add(length) > expected_len {
                            return Err(ImageRedactionError::DecodeFailed("deflate_overflow"));
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    } else {
                        return Err(ImageRedactionError::DecodeFailed("deflate_lit_sym"));
                    }
                }
            }
            _ => return Err(ImageRedactionError::DecodeFailed("deflate_bad_btype")),
        }
        if bfinal == 1 {
            break;
        }
    }
    let expected_adler = reader.read_u32_be_trailer()?;
    if adler32(&out) != expected_adler {
        return Err(ImageRedactionError::DecodeFailed("zlib_adler_mismatch"));
    }
    Ok(out)
}

struct LsbWriter {
    out: Vec<u8>,
    buf: u32,
    bits: u8,
}

impl LsbWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            buf: 0,
            bits: 0,
        }
    }
    fn write_bits(&mut self, value: u32, n: u8) {
        self.buf |= value << self.bits;
        self.bits += n;
        while self.bits >= 8 {
            self.out.push((self.buf & 0xFF) as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
    }
    fn write_huff_msb(&mut self, code: u32, len: u8) {
        let mut rev = 0u32;
        for i in 0..len {
            if (code >> (len - 1 - i)) & 1 != 0 {
                rev |= 1 << i;
            }
        }
        self.write_bits(rev, len);
    }
    fn write_fixed_lit(&mut self, sym: u16) {
        match sym {
            0..=143 => self.write_huff_msb(0x30 + u32::from(sym), 8),
            144..=255 => self.write_huff_msb(0x190 + u32::from(sym - 144), 9),
            256..=279 => self.write_huff_msb(u32::from(sym - 256), 7),
            280..=287 => self.write_huff_msb(0xC0 + u32::from(sym - 280), 8),
            _ => {}
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push((self.buf & 0xFF) as u8);
        }
        self.out
    }
}

fn deflate_zlib_fixed_rle(raw: &[u8]) -> Vec<u8> {
    const LEN_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    let mut w = LsbWriter::new(raw.len() / 2 + 16);
    w.out.push(0x78);
    w.out.push(0x01);
    // BFINAL = 1, BTYPE = 01 (fixed Huffman)
    w.write_bits(1, 1);
    w.write_bits(1, 2);
    let mut i = 0usize;
    while i < raw.len() {
        if i > 0 {
            let prev = raw[i - 1];
            let mut run = 0usize;
            while run < 258 && i + run < raw.len() && raw[i + run] == prev {
                run += 1;
            }
            if run >= 3 {
                let mut li = 0usize;
                while li + 1 < LEN_BASE.len() && LEN_BASE[li + 1] <= run {
                    li += 1;
                }
                w.write_fixed_lit(257 + li as u16);
                let extra = LEN_EXTRA[li];
                if extra > 0 {
                    w.write_bits((run - LEN_BASE[li]) as u32, extra);
                }
                // Distance 1 => code 0 (5 bits of 0)
                w.write_huff_msb(0, 5);
                i += run;
                continue;
            }
        }
        w.write_fixed_lit(u16::from(raw[i]));
        i += 1;
    }
    w.write_fixed_lit(256);
    let mut out = w.finish();
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

pub(crate) fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageRedactionError> {
    if bytes.len() < 33 || !bytes.starts_with(&PNG_SIG) {
        return Err(ImageRedactionError::DecodeFailed("png_signature"));
    }
    let mut pos = 8usize;
    let mut ihdr: Option<(u32, u32, u8, u8)> = None;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut idat = Vec::new();
    let mut saw_iend = false;

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            return Err(ImageRedactionError::DecodeFailed("png_chunk_overflow"));
        };
        let Some(crc_end) = data_end.checked_add(4) else {
            return Err(ImageRedactionError::DecodeFailed("png_chunk_overflow"));
        };
        if crc_end > bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("png_truncated"));
        }
        let expected_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        if crc32(&bytes[pos + 4..data_end]) != expected_crc {
            return Err(ImageRedactionError::DecodeFailed("png_bad_crc"));
        }
        let data = &bytes[data_start..data_end];
        match chunk_type {
            b"IHDR" => {
                if ihdr.is_some() || data.len() != 13 {
                    return Err(ImageRedactionError::DecodeFailed("png_bad_ihdr"));
                }
                let w = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let h = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                let bit_depth = data[8];
                let color_type = data[9];
                let compression = data[10];
                let filter = data[11];
                let interlace = data[12];
                if compression != 0 || filter != 0 {
                    return Err(ImageRedactionError::DecodeFailed("png_unsupported_method"));
                }
                if interlace != 0 {
                    return Err(ImageRedactionError::DecodeFailed(
                        "png_interlaced_unsupported",
                    ));
                }
                validate_decoded_dims(w, h, None)?;
                ihdr = Some((w, h, bit_depth, color_type));
            }
            b"PLTE" => {
                if !data.len().is_multiple_of(3) || data.is_empty() || data.len() > 256 * 3 {
                    return Err(ImageRedactionError::DecodeFailed("png_bad_plte"));
                }
                palette = Some(data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect());
            }
            b"tRNS" => {
                trns = Some(data.to_vec());
            }
            b"IDAT" => {
                if ihdr.is_none() {
                    return Err(ImageRedactionError::DecodeFailed("png_idat_before_ihdr"));
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => {
                saw_iend = true;
                break;
            }
            _ => {}
        }
        pos = crc_end;
    }

    let Some((width, height, bit_depth, color_type)) = ihdr else {
        return Err(ImageRedactionError::DecodeFailed("png_missing_ihdr"));
    };
    if !saw_iend || idat.is_empty() {
        return Err(ImageRedactionError::DecodeFailed("png_incomplete"));
    }
    let channels: usize = match (color_type, bit_depth) {
        (0, 1 | 2 | 4 | 8 | 16) => 1,
        (2, 8 | 16) => 3,
        (3, 1 | 2 | 4 | 8) => 1,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return Err(ImageRedactionError::DecodeFailed("png_unsupported_color")),
    };
    let bits_per_pixel = channels * usize::from(bit_depth);
    let stride = (width as usize * bits_per_pixel).div_ceil(8);
    let filter_bpp = bits_per_pixel.div_ceil(8).max(1);
    let expected_raw = (stride + 1)
        .checked_mul(height as usize)
        .ok_or(ImageRedactionError::InvalidImageDimensions)?;
    let raw = inflate_zlib(&idat, expected_raw)?;
    if raw.len() != expected_raw {
        return Err(ImageRedactionError::DecodeFailed("png_raw_size_mismatch"));
    }

    let mut prev_row = vec![0u8; stride];
    let mut cur_row = vec![0u8; stride];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height as usize {
        let row_start = y * (stride + 1);
        let filter_type = raw[row_start];
        let src = &raw[row_start + 1..row_start + 1 + stride];
        match filter_type {
            0 => cur_row.copy_from_slice(src),
            1 => {
                for i in 0..stride {
                    let left = if i >= filter_bpp {
                        cur_row[i - filter_bpp]
                    } else {
                        0
                    };
                    cur_row[i] = src[i].wrapping_add(left);
                }
            }
            2 => {
                for i in 0..stride {
                    cur_row[i] = src[i].wrapping_add(prev_row[i]);
                }
            }
            3 => {
                for i in 0..stride {
                    let left = if i >= filter_bpp {
                        cur_row[i - filter_bpp]
                    } else {
                        0
                    };
                    let up = prev_row[i];
                    let avg = ((u16::from(left) + u16::from(up)) >> 1) as u8;
                    cur_row[i] = src[i].wrapping_add(avg);
                }
            }
            4 => {
                for i in 0..stride {
                    let left = if i >= filter_bpp {
                        cur_row[i - filter_bpp]
                    } else {
                        0
                    };
                    let up = prev_row[i];
                    let up_left = if i >= filter_bpp {
                        prev_row[i - filter_bpp]
                    } else {
                        0
                    };
                    cur_row[i] = src[i].wrapping_add(paeth(left, up, up_left));
                }
            }
            _ => return Err(ImageRedactionError::DecodeFailed("png_bad_filter")),
        }

        match (color_type, bit_depth) {
            (6, 8) => rgba.extend_from_slice(&cur_row),
            (6, 16) => {
                for px in cur_row.chunks_exact(8) {
                    rgba.extend_from_slice(&[px[0], px[2], px[4], px[6]]);
                }
            }
            (2, 8) => {
                for px in cur_row.chunks_exact(3) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            (2, 16) => {
                for px in cur_row.chunks_exact(6) {
                    rgba.extend_from_slice(&[px[0], px[2], px[4], 255]);
                }
            }
            (4, 8) => {
                for px in cur_row.chunks_exact(2) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            (4, 16) => {
                for px in cur_row.chunks_exact(4) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[2]]);
                }
            }
            (0, 8) => {
                for &g in &cur_row {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            (0, 16) => {
                for px in cur_row.chunks_exact(2) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], 255]);
                }
            }
            (0, 1 | 2 | 4) => {
                let mask = (1u8 << bit_depth) - 1;
                let scale = 255u8 / mask;
                let ppb = 8 / usize::from(bit_depth);
                for x in 0..width as usize {
                    let byte = cur_row[x / ppb];
                    let shift = 8 - usize::from(bit_depth) * (1 + (x % ppb));
                    let g = ((byte >> shift) & mask) * scale;
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            (3, 1 | 2 | 4 | 8) => {
                let pal = palette
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("png_missing_plte"))?;
                let mask = if bit_depth == 8 {
                    0xFF
                } else {
                    (1u8 << bit_depth) - 1
                };
                let ppb = 8 / usize::from(bit_depth);
                for x in 0..width as usize {
                    let idx = if bit_depth == 8 {
                        cur_row[x] as usize
                    } else {
                        let byte = cur_row[x / ppb];
                        let shift = 8 - usize::from(bit_depth) * (1 + (x % ppb));
                        ((byte >> shift) & mask) as usize
                    };
                    let [r, g, b] = *pal
                        .get(idx)
                        .ok_or(ImageRedactionError::DecodeFailed("png_plte_oob"))?;
                    let a = trns
                        .as_ref()
                        .and_then(|t| t.get(idx).copied())
                        .unwrap_or(255);
                    rgba.extend_from_slice(&[r, g, b, a]);
                }
            }
            _ => return Err(ImageRedactionError::DecodeFailed("png_unsupported_color")),
        }
        std::mem::swap(&mut prev_row, &mut cur_row);
    }
    Ok((width, height, rgba))
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

pub(crate) fn encode_png_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, ImageRedactionError> {
    validate_decoded_dims(width, height, None)?;
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return Err(ImageRedactionError::EncodeFailed("png_buffer_len"));
    }
    let opaque = rgba.chunks_exact(4).all(|px| px[3] == 255);
    let (color_type, bpp): (u8, usize) = if opaque { (2, 3) } else { (6, 4) };
    let stride = (width as usize) * bpp;
    let mut filtered = Vec::with_capacity((stride + 1) * (height as usize));
    let mut row_buf = vec![0u8; stride];
    for y in 0..height as usize {
        let src_row = &rgba[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        if opaque {
            for (dst, px) in row_buf.chunks_exact_mut(3).zip(src_row.chunks_exact(4)) {
                dst[0] = px[0];
                dst[1] = px[1];
                dst[2] = px[2];
            }
        } else {
            row_buf.copy_from_slice(src_row);
        }
        // Filter type 1 (Sub): turns solid colors & blacked-out rects into long zero runs.
        filtered.push(1);
        for i in 0..stride {
            let left = if i >= bpp { row_buf[i - bpp] } else { 0 };
            filtered.push(row_buf[i].wrapping_sub(left));
        }
    }
    let compressed = deflate_zlib_fixed_rle(&filtered);
    let mut out = Vec::with_capacity(compressed.len() + 64);
    out.extend_from_slice(&PNG_SIG);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = color_type;
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &compressed);
    push_png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

const JPEG_ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone)]
struct JpegHuffDec {
    counts: [u16; 17],
    symbols: Vec<u8>,
}

impl JpegHuffDec {
    fn decode(&self, reader: &mut JpegBitReader<'_>) -> Result<u8, ImageRedactionError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for bits in 1..=16 {
            code = (code << 1) | reader.read_bit()? as i32;
            let count = i32::from(self.counts[bits]);
            if code - count < first {
                return self
                    .symbols
                    .get(index + (code - first) as usize)
                    .copied()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_huff_sym"));
            }
            index += count as usize;
            first = (first + count) << 1;
        }
        Err(ImageRedactionError::DecodeFailed("jpeg_huff_bad"))
    }
}

struct JpegBitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
}

impl<'a> JpegBitReader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self {
            data,
            pos,
            buf: 0,
            bits: 0,
        }
    }
    fn next_entropy_byte(&mut self) -> Result<u8, ImageRedactionError> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or(ImageRedactionError::DecodeFailed("jpeg_entropy_eof"))?;
        self.pos += 1;
        if b == 0xFF {
            let next = *self
                .data
                .get(self.pos)
                .ok_or(ImageRedactionError::DecodeFailed("jpeg_stuff_eof"))?;
            if next == 0x00 {
                self.pos += 1;
                return Ok(0xFF);
            }
            return Err(ImageRedactionError::DecodeFailed("jpeg_unexpected_marker"));
        }
        Ok(b)
    }
    fn read_bit(&mut self) -> Result<u32, ImageRedactionError> {
        if self.bits == 0 {
            let b = self.next_entropy_byte()?;
            self.buf = u32::from(b);
            self.bits = 8;
        }
        self.bits -= 1;
        Ok((self.buf >> self.bits) & 1)
    }
    fn read_bits(&mut self, n: u8) -> Result<u32, ImageRedactionError> {
        let mut val = 0u32;
        for _ in 0..n {
            val = (val << 1) | self.read_bit()?;
        }
        Ok(val)
    }
    fn consume_restart_marker(&mut self) -> Result<(), ImageRedactionError> {
        self.bits = 0;
        self.buf = 0;
        while self.data.get(self.pos) == Some(&0xFF) && self.data.get(self.pos + 1) == Some(&0xFF) {
            self.pos += 1;
        }
        if self.data.get(self.pos) == Some(&0xFF)
            && self
                .data
                .get(self.pos + 1)
                .is_some_and(|m| (0xD0..=0xD7).contains(m))
        {
            self.pos += 2;
            Ok(())
        } else {
            Err(ImageRedactionError::DecodeFailed("jpeg_missing_rst"))
        }
    }
}

fn jpeg_extend(v: u32, n: u8) -> i32 {
    if n == 0 {
        return 0;
    }
    let threshold = 1u32 << (n - 1);
    if v < threshold {
        (v as i32) - ((1i32 << n) - 1)
    } else {
        v as i32
    }
}

fn idct_8x8(block: &[i32; 64]) -> [u8; 64] {
    let mut cos_tbl = [[0.0f64; 8]; 8];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = (((2 * x + 1) as f64) * (u as f64) * std::f64::consts::PI / 16.0).cos();
        }
    }
    let alpha = |k: usize| {
        if k == 0 {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            1.0
        }
    };
    let mut tmp = [0.0f64; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0.0;
            for u in 0..8 {
                sum += alpha(u) * f64::from(block[y * 8 + u]) * cos_tbl[u][x];
            }
            tmp[y * 8 + x] = sum * 0.5;
        }
    }
    let mut out = [0u8; 64];
    for x in 0..8 {
        for y in 0..8 {
            let mut sum = 0.0;
            for v in 0..8 {
                sum += alpha(v) * tmp[v * 8 + x] * cos_tbl[v][y];
            }
            let val = (sum * 0.5 + 128.0).round().clamp(0.0, 255.0);
            out[y * 8 + x] = val as u8;
        }
    }
    out
}

fn fdct_8x8(block: &[f64; 64]) -> [f64; 64] {
    let mut cos_tbl = [[0.0f64; 8]; 8];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = (((2 * x + 1) as f64) * (u as f64) * std::f64::consts::PI / 16.0).cos();
        }
    }
    let alpha = |k: usize| {
        if k == 0 {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            1.0
        }
    };
    let mut tmp = [0.0f64; 64];
    for y in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0;
            for x in 0..8 {
                sum += block[y * 8 + x] * cos_tbl[u][x];
            }
            tmp[y * 8 + u] = sum * alpha(u) * 0.5;
        }
    }
    let mut out = [0.0f64; 64];
    for u in 0..8 {
        for v in 0..8 {
            let mut sum = 0.0;
            for y in 0..8 {
                sum += tmp[y * 8 + u] * cos_tbl[v][y];
            }
            out[v * 8 + u] = sum * alpha(v) * 0.5;
        }
    }
    out
}

pub(crate) fn decode_jpeg_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageRedactionError> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err(ImageRedactionError::DecodeFailed("jpeg_soi"));
    }
    #[derive(Clone, Copy)]
    struct Comp {
        id: u8,
        h: usize,
        v: usize,
        tq: usize,
        td: usize,
        ta: usize,
    }
    let mut quant: [Option<[u16; 64]>; 4] = [None; 4];
    let mut dc_huff: [Option<JpegHuffDec>; 4] = [None, None, None, None];
    let mut ac_huff: [Option<JpegHuffDec>; 4] = [None, None, None, None];
    let mut width = 0u32;
    let mut height = 0u32;
    let mut comps: Vec<Comp> = Vec::new();
    let mut restart_interval = 0u16;
    let mut pos = 2usize;
    let mut scan_start = None;

    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos] != 0xFF {
            pos += 1;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("jpeg_marker_eof"));
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 {
            return Err(ImageRedactionError::DecodeFailed("jpeg_eoi_before_sos"));
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("jpeg_seg_len_eof"));
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("jpeg_seg_len_bad"));
        }
        let seg = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            0xDB => {
                let mut i = 0;
                while i < seg.len() {
                    let info = seg[i];
                    i += 1;
                    let pq = info >> 4;
                    let tq = (info & 0x0F) as usize;
                    if tq >= 4 || pq > 1 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_bad_dqt"));
                    }
                    let mut tbl = [0u16; 64];
                    if pq == 0 {
                        if i + 64 > seg.len() {
                            return Err(ImageRedactionError::DecodeFailed("jpeg_dqt_eof"));
                        }
                        for k in 0..64 {
                            tbl[JPEG_ZIGZAG[k]] = u16::from(seg[i + k]);
                        }
                        i += 64;
                    } else {
                        if i + 128 > seg.len() {
                            return Err(ImageRedactionError::DecodeFailed("jpeg_dqt_eof"));
                        }
                        for k in 0..64 {
                            tbl[JPEG_ZIGZAG[k]] =
                                u16::from_be_bytes([seg[i + 2 * k], seg[i + 2 * k + 1]]);
                        }
                        i += 128;
                    }
                    quant[tq] = Some(tbl);
                }
            }
            0xC0 | 0xC1 => {
                if seg.len() < 6 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_bad_sof"));
                }
                let precision = seg[0];
                if precision != 8 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_precision"));
                }
                height = u32::from(u16::from_be_bytes([seg[1], seg[2]]));
                width = u32::from(u16::from_be_bytes([seg[3], seg[4]]));
                validate_decoded_dims(width, height, None)?;
                let nf = usize::from(seg[5]);
                if (nf != 1 && nf != 3) || seg.len() != 6 + nf * 3 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_components"));
                }
                comps.clear();
                for c in 0..nf {
                    let id = seg[6 + c * 3];
                    let hv = seg[6 + c * 3 + 1];
                    let h = usize::from(hv >> 4);
                    let v = usize::from(hv & 0x0F);
                    let tq = usize::from(seg[6 + c * 3 + 2]);
                    if !(1..=4).contains(&h) || !(1..=4).contains(&v) || tq >= 4 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_sampling"));
                    }
                    comps.push(Comp {
                        id,
                        h,
                        v,
                        tq,
                        td: 0,
                        ta: 0,
                    });
                }
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(ImageRedactionError::DecodeFailed("jpeg_unsupported_mode"));
            }
            0xC4 => {
                let mut i = 0;
                while i < seg.len() {
                    if i + 17 > seg.len() {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_dht_eof"));
                    }
                    let info = seg[i];
                    let tc = info >> 4;
                    let th = usize::from(info & 0x0F);
                    if tc > 1 || th >= 4 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_bad_dht"));
                    }
                    let mut counts = [0u16; 17];
                    let mut total = 0usize;
                    for bits in 1..=16 {
                        counts[bits] = u16::from(seg[i + bits]);
                        total += counts[bits] as usize;
                    }
                    i += 17;
                    if i + total > seg.len() {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_dht_syms_eof"));
                    }
                    let table = JpegHuffDec {
                        counts,
                        symbols: seg[i..i + total].to_vec(),
                    };
                    i += total;
                    if tc == 0 {
                        dc_huff[th] = Some(table);
                    } else {
                        ac_huff[th] = Some(table);
                    }
                }
            }
            0xDD => {
                if seg.len() != 2 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_bad_dri"));
                }
                restart_interval = u16::from_be_bytes([seg[0], seg[1]]);
            }
            0xDA => {
                if comps.is_empty() || seg.is_empty() {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_bad_sos"));
                }
                let ns = usize::from(seg[0]);
                if ns != comps.len() || seg.len() != 1 + ns * 2 + 3 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_sos_components"));
                }
                for s in 0..ns {
                    let cid = seg[1 + s * 2];
                    let td_ta = seg[1 + s * 2 + 1];
                    let td = usize::from(td_ta >> 4);
                    let ta = usize::from(td_ta & 0x0F);
                    if td >= 4 || ta >= 4 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_sos_tables"));
                    }
                    let comp = comps
                        .iter_mut()
                        .find(|c| c.id == cid)
                        .ok_or(ImageRedactionError::DecodeFailed("jpeg_sos_cid"))?;
                    comp.td = td;
                    comp.ta = ta;
                }
                if seg[1 + ns * 2] != 0 || seg[1 + ns * 2 + 1] != 63 || seg[1 + ns * 2 + 2] != 0 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_non_baseline_scan"));
                }
                scan_start = Some(pos);
                break;
            }
            _ => {}
        }
    }

    let Some(scan_pos) = scan_start else {
        return Err(ImageRedactionError::DecodeFailed("jpeg_missing_sos"));
    };
    let max_h = comps.iter().map(|c| c.h).max().unwrap_or(1);
    let max_v = comps.iter().map(|c| c.v).max().unwrap_or(1);
    let mcu_w = max_h * 8;
    let mcu_h = max_v * 8;
    let mcus_x = (width as usize).div_ceil(mcu_w);
    let mcus_y = (height as usize).div_ceil(mcu_h);

    let mut reader = JpegBitReader::new(bytes, scan_pos);
    let mut dc_pred = vec![0i32; comps.len()];
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    let mut mcu_count = 0usize;
    let total_mcus = mcus_x * mcus_y;

    for my in 0..mcus_y {
        for mx in 0..mcus_x {
            let mut comp_planes: Vec<Vec<u8>> = Vec::with_capacity(comps.len());
            for (ci, comp) in comps.iter().enumerate() {
                let q = quant[comp.tq]
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_missing_dqt"))?;
                let dc_t = dc_huff[comp.td]
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_missing_dc_huff"))?;
                let ac_t = ac_huff[comp.ta]
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_missing_ac_huff"))?;
                let cw = comp.h * 8;
                let ch = comp.v * 8;
                let mut plane = vec![0u8; cw * ch];
                for by in 0..comp.v {
                    for bx in 0..comp.h {
                        let mut coeffs = [0i32; 64];
                        let s = dc_t.decode(&mut reader)?;
                        if s > 11 {
                            return Err(ImageRedactionError::DecodeFailed("jpeg_dc_cat"));
                        }
                        let diff = jpeg_extend(reader.read_bits(s)?, s);
                        dc_pred[ci] = dc_pred[ci]
                            .checked_add(diff)
                            .ok_or(ImageRedactionError::DecodeFailed("jpeg_dc_overflow"))?;
                        coeffs[0] = dc_pred[ci]
                            .checked_mul(i32::from(q[0]))
                            .ok_or(ImageRedactionError::DecodeFailed("jpeg_dc_overflow"))?;
                        let mut k = 1usize;
                        while k < 64 {
                            let rs = ac_t.decode(&mut reader)?;
                            if rs == 0x00 {
                                break;
                            }
                            if rs == 0xF0 {
                                if k + 16 > 64 {
                                    return Err(ImageRedactionError::DecodeFailed("jpeg_zrl_oob"));
                                }
                                k += 16;
                                continue;
                            }
                            let run = usize::from(rs >> 4);
                            let size = rs & 0x0F;
                            if size > 10 {
                                return Err(ImageRedactionError::DecodeFailed("jpeg_ac_cat"));
                            }
                            k += run;
                            if k >= 64 {
                                return Err(ImageRedactionError::DecodeFailed("jpeg_ac_oob"));
                            }
                            let val = jpeg_extend(reader.read_bits(size)?, size);
                            let nat = JPEG_ZIGZAG[k];
                            coeffs[nat] = val
                                .checked_mul(i32::from(q[nat]))
                                .ok_or(ImageRedactionError::DecodeFailed("jpeg_ac_overflow"))?;
                            k += 1;
                        }
                        let pixels = idct_8x8(&coeffs);
                        for py in 0..8 {
                            let dst_y = by * 8 + py;
                            let dst_row = dst_y * cw + bx * 8;
                            plane[dst_row..dst_row + 8]
                                .copy_from_slice(&pixels[py * 8..(py + 1) * 8]);
                        }
                    }
                }
                comp_planes.push(plane);
            }
            for py in 0..mcu_h {
                let y = my * mcu_h + py;
                if y >= height as usize {
                    break;
                }
                for px in 0..mcu_w {
                    let x = mx * mcu_w + px;
                    if x >= width as usize {
                        break;
                    }
                    let sample = |ci: usize| -> f64 {
                        let c = &comps[ci];
                        let sx = (px * c.h) / max_h;
                        let sy = (py * c.v) / max_v;
                        f64::from(comp_planes[ci][sy * (c.h * 8) + sx])
                    };
                    let idx = (y * (width as usize) + x) * 3;
                    if comps.len() == 1 {
                        let g = sample(0).round().clamp(0.0, 255.0) as u8;
                        rgb[idx] = g;
                        rgb[idx + 1] = g;
                        rgb[idx + 2] = g;
                    } else {
                        let yv = sample(0);
                        let cb = sample(1) - 128.0;
                        let cr = sample(2) - 128.0;
                        rgb[idx] = (yv + 1.402 * cr).round().clamp(0.0, 255.0) as u8;
                        rgb[idx + 1] = (yv - 0.344_136 * cb - 0.714_136 * cr)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        rgb[idx + 2] = (yv + 1.772 * cb).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            mcu_count += 1;
            if restart_interval > 0
                && mcu_count < total_mcus
                && mcu_count.is_multiple_of(usize::from(restart_interval))
            {
                reader.consume_restart_marker()?;
                dc_pred.fill(0);
            }
        }
    }
    Ok((width, height, rgb))
}

const STD_LUM_QUANT_BASE: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const STD_CHR_QUANT_BASE: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
const STD_DC_LUM_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const STD_DC_LUM_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const STD_DC_CHR_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const STD_DC_CHR_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const STD_AC_LUM_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D];
const STD_AC_LUM_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
    0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
    0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];
const STD_AC_CHR_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const STD_AC_CHR_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
    0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
    0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
    0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
    0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];

fn build_jpeg_huff_enc(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); 256] {
    let mut table = [(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut idx = 0usize;
    for (len_idx, &count) in bits.iter().enumerate() {
        let len = (len_idx + 1) as u8;
        for _ in 0..count {
            let sym = vals[idx] as usize;
            table[sym] = (code, len);
            code += 1;
            idx += 1;
        }
        code <<= 1;
    }
    table
}

struct JpegBitWriter {
    out: Vec<u8>,
    buf: u32,
    bits: u8,
}

impl JpegBitWriter {
    fn new(out: Vec<u8>) -> Self {
        Self {
            out,
            buf: 0,
            bits: 0,
        }
    }
    fn write_bits(&mut self, value: u32, n: u8) {
        if n == 0 {
            return;
        }
        let mask = (1u32 << n) - 1;
        self.buf = (self.buf << n) | (value & mask);
        self.bits += n;
        while self.bits >= 8 {
            self.bits -= 8;
            let byte = ((self.buf >> self.bits) & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write_bits((1u32 << pad) - 1, pad);
        }
        self.out
    }
}

fn jpeg_category_and_bits(v: i32) -> (u8, u32) {
    if v == 0 {
        return (0, 0);
    }
    let abs = v.unsigned_abs();
    let cat = (32 - abs.leading_zeros()) as u8;
    let bits = if v > 0 {
        abs
    } else {
        ((1u32 << cat) - 1) - abs
    };
    (cat, bits)
}

fn scale_quant_table(base: &[u16; 64], quality: u16) -> [u8; 64] {
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    let mut out = [0u8; 64];
    for i in 0..64 {
        let q = (u32::from(base[i]) * u32::from(scale) + 50) / 100;
        out[i] = q.clamp(1, 255) as u8;
    }
    out
}

pub(crate) fn encode_jpeg_rgb(
    width: u32,
    height: u32,
    rgb: &[u8],
) -> Result<Vec<u8>, ImageRedactionError> {
    validate_decoded_dims(width, height, None)?;
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(ImageRedactionError::InvalidImageDimensions);
    }
    if rgb.len() != (width as usize) * (height as usize) * 3 {
        return Err(ImageRedactionError::EncodeFailed("jpeg_buffer_len"));
    }
    let q_lum = scale_quant_table(&STD_LUM_QUANT_BASE, 85);
    let q_chr = scale_quant_table(&STD_CHR_QUANT_BASE, 85);
    let dc_lum = build_jpeg_huff_enc(&STD_DC_LUM_BITS, &STD_DC_LUM_VALS);
    let ac_lum = build_jpeg_huff_enc(&STD_AC_LUM_BITS, &STD_AC_LUM_VALS);
    let dc_chr = build_jpeg_huff_enc(&STD_DC_CHR_BITS, &STD_DC_CHR_VALS);
    let ac_chr = build_jpeg_huff_enc(&STD_AC_CHR_BITS, &STD_AC_CHR_VALS);

    let mut out = Vec::with_capacity((width as usize * height as usize) / 2 + 1024);
    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);
    // APP0 (JFIF 1.01)
    out.extend_from_slice(&[
        0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00,
    ]);
    // DQT (0 = lum, 1 = chr)
    for (id, tbl) in [(0u8, &q_lum), (1u8, &q_chr)] {
        out.extend_from_slice(&[0xFF, 0xDB, 0x00, 67, id]);
        for &nat in &JPEG_ZIGZAG {
            out.push(tbl[nat]);
        }
    }
    // SOF0 (8-bit, 3 components, 4:4:4 sampling 1x1)
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 17, 8]);
    out.extend_from_slice(&(height as u16).to_be_bytes());
    out.extend_from_slice(&(width as u16).to_be_bytes());
    out.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    // DHT
    for (info, bits, vals) in [
        (0x00u8, &STD_DC_LUM_BITS, STD_DC_LUM_VALS.as_slice()),
        (0x10u8, &STD_AC_LUM_BITS, STD_AC_LUM_VALS.as_slice()),
        (0x01u8, &STD_DC_CHR_BITS, STD_DC_CHR_VALS.as_slice()),
        (0x11u8, &STD_AC_CHR_BITS, STD_AC_CHR_VALS.as_slice()),
    ] {
        let len = (2 + 1 + 16 + vals.len()) as u16;
        out.extend_from_slice(&[0xFF, 0xC4]);
        out.extend_from_slice(&len.to_be_bytes());
        out.push(info);
        out.extend_from_slice(bits);
        out.extend_from_slice(vals);
    }
    // SOS
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let mut bw = JpegBitWriter::new(out);
    let mut prev_dc = [0i32; 3];
    let blocks_x = (width as usize).div_ceil(8);
    let blocks_y = (height as usize).div_ceil(8);
    let w_usize = width as usize;
    let h_usize = height as usize;

    let encode_block = |bw: &mut JpegBitWriter,
                        block: &[f64; 64],
                        q: &[u8; 64],
                        dc_tbl: &[(u16, u8); 256],
                        ac_tbl: &[(u16, u8); 256],
                        prev: &mut i32| {
        let dct = fdct_8x8(block);
        let mut zz = [0i32; 64];
        for (k, &nat) in JPEG_ZIGZAG.iter().enumerate() {
            zz[k] = (dct[nat] / f64::from(q[nat])).round() as i32;
        }
        let diff = zz[0] - *prev;
        *prev = zz[0];
        let (dc_cat, dc_bits) = jpeg_category_and_bits(diff);
        let (dc_code, dc_len) = dc_tbl[dc_cat as usize];
        bw.write_bits(u32::from(dc_code), dc_len);
        bw.write_bits(dc_bits, dc_cat);

        let mut last_nz = 63usize;
        while last_nz > 0 && zz[last_nz] == 0 {
            last_nz -= 1;
        }
        if last_nz == 0 {
            let (eob_code, eob_len) = ac_tbl[0x00];
            bw.write_bits(u32::from(eob_code), eob_len);
            return;
        }
        let mut run = 0u8;
        for &val in &zz[1..=last_nz] {
            if val == 0 {
                run += 1;
                if run == 16 {
                    let (zrl_code, zrl_len) = ac_tbl[0xF0];
                    bw.write_bits(u32::from(zrl_code), zrl_len);
                    run = 0;
                }
            } else {
                let (cat, bits) = jpeg_category_and_bits(val);
                let sym = ((run << 4) | cat) as usize;
                let (ac_code, ac_len) = ac_tbl[sym];
                bw.write_bits(u32::from(ac_code), ac_len);
                bw.write_bits(bits, cat);
                run = 0;
            }
        }
        if last_nz < 63 {
            let (eob_code, eob_len) = ac_tbl[0x00];
            bw.write_bits(u32::from(eob_code), eob_len);
        }
    };

    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let mut y_blk = [0.0f64; 64];
            let mut cb_blk = [0.0f64; 64];
            let mut cr_blk = [0.0f64; 64];
            for py in 0..8 {
                let sy = (by * 8 + py).min(h_usize - 1);
                for px in 0..8 {
                    let sx = (bx * 8 + px).min(w_usize - 1);
                    let idx = (sy * w_usize + sx) * 3;
                    let r = f64::from(rgb[idx]);
                    let g = f64::from(rgb[idx + 1]);
                    let b = f64::from(rgb[idx + 2]);
                    let bi = py * 8 + px;
                    y_blk[bi] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    cb_blk[bi] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                    cr_blk[bi] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                }
            }
            encode_block(&mut bw, &y_blk, &q_lum, &dc_lum, &ac_lum, &mut prev_dc[0]);
            encode_block(&mut bw, &cb_blk, &q_chr, &dc_chr, &ac_chr, &mut prev_dc[1]);
            encode_block(&mut bw, &cr_blk, &q_chr, &dc_chr, &ac_chr, &mut prev_dc[2]);
        }
    }
    let mut out = bw.finish();
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flags_and_titles() {
        for s in [
            None,
            Some(""),
            Some("1"),
            Some("TRUE"),
            Some(" on "),
            Some("yes"),
            Some("other"),
        ] {
            assert!(parse_private_mode_flag(s), "expected true for {s:?}");
        }
        for s in ["0", " FALSE ", "off", "No", "  no  "] {
            assert!(
                !parse_private_mode_flag(Some(s)),
                "expected false for {s:?}"
            );
        }
        for t in [
            "Site — Private Browsing",
            "site (Incognito)",
            "Site - InPrivate",
            "[Private Browsing]",
        ] {
            assert!(is_private_browsing_title(t, None));
        }
        for t in ["Private Notes.txt", "Incognito Design Doc"] {
            assert!(!is_private_browsing_title(t, None));
        }
    }
    #[test]
    fn rectangles_and_policy() {
        let r = RedactRect {
            x: -2.0,
            y: 1.0,
            width: 5.0,
            height: 4.0,
        };
        assert_eq!(
            r.clamp_to(10.0, 3.0),
            Some(RedactRect {
                x: 0.0,
                y: 1.0,
                width: 3.0,
                height: 2.0
            })
        );
        let p = DisplayMaskPolicy::default_security(true)
            .with_allowed_pids([4, 2, 4, 0])
            .with_excluded_bundles([" X.Vault ".into(), "bad,entry".into()]);
        assert!(p.should_mask_window(4, Some("COM.APPLE.PASSWORDS")));
        assert!(p.should_mask_window(3, None));
        assert!(!p.should_mask_window(4, None));
        assert_eq!(p.to_driver_env()[0].1, "2,4");
        assert!(!p.to_driver_env()[1].1.contains("bad,entry"));
        assert!(matches!(
            evaluate_capture_privacy(&p, 4, None, Some("X - Incognito"), false),
            CapturePrivacyVerdict::Refused { .. }
        ));
        let disabled = DisplayMaskPolicy::default_security(false).with_allowed_pids([4]);
        assert!(matches!(
            evaluate_capture_privacy(&disabled, 4, None, Some("Normal"), true),
            CapturePrivacyVerdict::Refused {
                code: "privateMode",
                ..
            }
        ));
        assert_eq!(
            evaluate_capture_privacy(&disabled, 4, None, Some("X - Incognito"), false),
            CapturePrivacyVerdict::Allowed
        );
        assert_eq!(p.to_watch_params("w")["watchId"], "w");
    }
    #[test]
    fn secure_tree() {
        let mut state = json!({"elements":[{"role":"AXSecureTextField","value":"secret","value_state":"secret","frame":{"x":2,"y":3,"w":10,"h":4}}, {"role":"AXTextField","value":"visible"}]}).as_object().unwrap().clone();
        assert_eq!(extract_secure_redact_rects(&state).len(), 1);
        assert_eq!(scrub_secure_elements_in_tree(&mut state), 1);
        assert_eq!(state["elements"][0]["value"], "[redacted]");
        assert_eq!(state["elements"][1]["value"], "visible");
    }

    #[test]
    fn excluded_bundles_synced_with_manifest_and_cross_platform_sensitive_apps() {
        assert_eq!(
            DEFAULT_EXCLUDED_MASK_BUNDLES,
            super::super::manifest::excluded_bundle_ids()
        );
        let policy = DisplayMaskPolicy::default_security(false).with_allowed_pids([42]);
        for id in super::super::manifest::excluded_bundle_ids() {
            assert!(
                policy.should_mask_window(42, Some(id)),
                "DisplayMaskPolicy must mask manifest excluded bundle {id}"
            );
        }
        for sensitive in [
            "com.apple.tccd",
            "com.apple.coreauthd",
            "com.apple.systempreferences",
            "com.lastpass.lastpass",
            "si.goat.desktop.computer-use",
            r"C:\Windows\regedit.exe",
            r"C:\Windows\SystemApps\SecHealthUI.exe",
            "Windows Security",
            "/usr/libexec/gcr-prompter",
            "/usr/bin/gnome-keyring-daemon",
            "polkit",
        ] {
            assert!(
                policy.should_mask_window(42, Some(sensitive)),
                "DisplayMaskPolicy must mask sensitive app {sensitive}"
            );
        }
        assert!(!policy.should_mask_window(42, Some("com.apple.Notes")));
    }

    #[test]
    fn redact_png_blacks_out_exact_retina_2x_region_and_preserves_surroundings() {
        // 100x80 logical window at screen origin (50, 30), captured at 2x Retina (200x160 px).
        let (w, h) = (200u32, 160u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[240, 200, 160, 255]);
        }
        let raw_png = encode_png_rgba(w, h, &rgba).expect("encode test png");
        let rect = RedactRect {
            x: 70.0,
            y: 50.0,
            width: 20.0,
            height: 10.0,
        };
        let redacted = redact_image_bytes(
            &raw_png,
            "image/png",
            &[rect],
            RedactCoordSpace::ScreenPoints {
                window_x: 50.0,
                window_y: 30.0,
                window_width: 100.0,
                window_height: 80.0,
            },
            Some((w, h)),
            4,
        )
        .expect("redaction must succeed");
        assert_eq!(super::super::driver::image_size(&redacted), Some((w, h)));
        let (dw, dh, decoded) = decode_png_rgba(&redacted).expect("decode redacted png");
        assert_eq!((dw, dh), (w, h));
        // Window-local (20,20,20,10) * 2x = [40..80) x [40..60), with 4px margin = [36..84) x [36..64).
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = &decoded[idx..idx + 4];
                if (36..84).contains(&x) && (36..64).contains(&y) {
                    assert_eq!(
                        px,
                        &[0, 0, 0, 255],
                        "pixel ({x},{y}) inside redacted Retina 2x box must be opaque black"
                    );
                } else {
                    assert_eq!(
                        px,
                        &[240, 200, 160, 255],
                        "pixel ({x},{y}) outside redacted box must be preserved"
                    );
                }
            }
        }
    }

    #[test]
    fn redact_jpeg_blacks_out_exact_downscaled_region_and_preserves_surroundings() {
        // 100x80 logical window captured downscaled to 1.5x (150x120 px).
        let (w, h) = (150u32, 120u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for px in rgb.chunks_exact_mut(3) {
            px.copy_from_slice(&[220, 40, 40]);
        }
        let raw_jpeg = encode_jpeg_rgb(w, h, &rgb).expect("encode test jpeg");
        assert_eq!(super::super::driver::image_size(&raw_jpeg), Some((w, h)));
        let rect = RedactRect {
            x: 20.0,
            y: 20.0,
            width: 30.0,
            height: 20.0,
        };
        let redacted = redact_image_bytes(
            &raw_jpeg,
            "image/jpeg",
            &[rect],
            RedactCoordSpace::WindowPoints {
                window_width: 100.0,
                window_height: 80.0,
            },
            Some((w, h)),
            4,
        )
        .expect("jpeg redaction must succeed");
        assert_eq!(super::super::driver::image_size(&redacted), Some((w, h)));
        let (dw, dh, decoded) = decode_jpeg_rgb(&redacted).expect("decode redacted jpeg");
        assert_eq!((dw, dh), (w, h));
        // Window-local (20,20,30,20) * 1.5x = [30..75) x [30..60).
        // Because JPEG blackout snaps outward to 8x8 DCT blocks, every pixel in the secret box
        // round-trips as literal (0,0,0) with zero ringing leakage.
        for y in 30..60 {
            for x in 30..75 {
                let idx = ((y * w + x) * 3) as usize;
                let (r, g, b) = (decoded[idx], decoded[idx + 1], decoded[idx + 2]);
                assert_eq!(
                    (r, g, b),
                    (0, 0, 0),
                    "JPEG pixel ({x},{y}) inside secret box must be pure black"
                );
            }
        }
        // Surrounding bright red pixels far from the redacted box remain bright red.
        for (x, y) in [(8u32, 8u32), (135, 105), (8, 105), (135, 8)] {
            let idx = ((y * w + x) * 3) as usize;
            let (r, g, b) = (decoded[idx], decoded[idx + 1], decoded[idx + 2]);
            assert!(
                r >= 180 && g <= 80 && b <= 80,
                "JPEG surrounding pixel ({x},{y}) was corrupted ({r},{g},{b})"
            );
        }
    }

    #[test]
    fn redact_fails_closed_on_corrupt_bytes_invalid_dims_or_bad_rects() {
        let valid_rect = RedactRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 10.0,
        };
        let valid_png = encode_png_rgba(40, 40, &vec![255u8; 40 * 40 * 4]).expect("png");
        assert!(matches!(
            redact_image_bytes(
                b"not a png",
                "image/png",
                &[valid_rect],
                RedactCoordSpace::ImagePixels,
                None,
                4,
            ),
            Err(ImageRedactionError::DecodeFailed(_))
        ));
        assert!(matches!(
            redact_image_bytes(
                b"\xff\xd8\xff\xe0corrupt",
                "image/jpeg",
                &[valid_rect],
                RedactCoordSpace::ImagePixels,
                None,
                4,
            ),
            Err(ImageRedactionError::DecodeFailed(_))
        ));
        assert_eq!(
            redact_image_bytes(
                &valid_png,
                "image/webp",
                &[valid_rect],
                RedactCoordSpace::ImagePixels,
                None,
                4,
            ),
            Err(ImageRedactionError::UnsupportedMimeType)
        );
        assert_eq!(
            redact_image_bytes(
                &valid_png,
                "image/png",
                &[valid_rect],
                RedactCoordSpace::WindowPoints {
                    window_width: 0.0,
                    window_height: 40.0,
                },
                None,
                4,
            ),
            Err(ImageRedactionError::InvalidCoordinateSpace)
        );
        assert_eq!(
            redact_image_bytes(
                &valid_png,
                "image/png",
                &[valid_rect],
                RedactCoordSpace::ImagePixels,
                Some((80, 80)),
                4,
            ),
            Err(ImageRedactionError::DimensionMismatch {
                expected: (80, 80),
                actual: (40, 40),
            })
        );
        assert_eq!(
            redact_image_bytes(
                &valid_png,
                "image/png",
                &[RedactRect {
                    x: f64::NAN,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                }],
                RedactCoordSpace::ImagePixels,
                None,
                4,
            ),
            Err(ImageRedactionError::InvalidRect)
        );
    }

    #[test]
    fn secure_elements_cover_cross_platform_password_fields_and_focus() {
        let mut state = json!({
            "elements": [
                {"role": "AXTextField", "subrole": "AXSecureTextField", "value": "p1", "frame": {"x": 1, "y": 2, "w": 10, "h": 5}},
                {"role": "Edit", "is_password": true, "focused": true, "value": "p2", "frame": {"x": 3, "y": 4, "w": 12, "h": 6}},
                {"role": "ROLE_PASSWORD_TEXT", "value": "p3", "frame": {"x": 5, "y": 6, "w": 14, "h": 7}},
                {"role": "AXTextField", "focused": true, "value": "public", "frame": {"x": 7, "y": 8, "w": 16, "h": 8}}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(extract_secure_redact_rects(&state).len(), 3);
        assert!(has_focused_secure_element(&state));
        assert_eq!(scrub_secure_elements_in_tree(&mut state), 3);
        assert_eq!(state["elements"][0]["value"], "[redacted]");
        assert_eq!(state["elements"][1]["value"], "[redacted]");
        assert_eq!(state["elements"][2]["value"], "[redacted]");
        assert_eq!(state["elements"][3]["value"], "public");
    }

    #[test]
    fn map_redact_rects_clamps_edges_and_normalizes_negative_dimensions() {
        let mapped = map_redact_rects_to_pixels(
            &[
                RedactRect {
                    x: -5.0,
                    y: -3.0,
                    width: 15.0,
                    height: 10.0,
                },
                RedactRect {
                    x: 95.0,
                    y: 75.0,
                    width: -15.0,
                    height: -10.0,
                },
            ],
            RedactCoordSpace::WindowPoints {
                window_width: 100.0,
                window_height: 80.0,
            },
            200,
            160,
            4,
        )
        .expect("clamped rects");
        assert_eq!(
            mapped,
            vec![
                PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: 24,
                    y1: 18,
                },
                PixelRect {
                    x0: 156,
                    y0: 126,
                    x1: 194,
                    y1: 154,
                },
            ]
        );
    }

    #[test]
    fn decode_jpeg_fails_closed_on_16bit_dqt_dc_overflow_without_panicking() {
        // Craft a valid-header Baseline grayscale JPEG (160x8 = 20 MCUs) with 16-bit DQT
        // (pq=1, q[0]=65535) and repeated DC diff = +2047 per MCU so `dc_pred * q[0]` exceeds
        // `i32::MAX` by MCU #17. Must fail closed with DecodeFailed("jpeg_dc_overflow"), never panic.
        let mut jpeg = Vec::new();
        // SOI
        jpeg.extend_from_slice(&[0xFF, 0xD8]);
        // DQT: Pq=1 (16-bit), Tq=0, 64 x 0xFFFF (length = 2 + 1 + 128 = 131 = 0x0083)
        jpeg.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x83, 0x10]);
        for _ in 0..64 {
            jpeg.extend_from_slice(&[0xFF, 0xFF]);
        }
        // SOF0: 8-bit, height=8, width=160 (20 MCUs), 1 component (id=1, 1x1, tq=0)
        jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 8, 0, 8, 0, 160, 1, 1, 0x11, 0]);
        // DHT DC0: 1 symbol of length 1 => bit '0' decodes to category 11
        jpeg.extend_from_slice(&[
            0xFF, 0xC4, 0x00, 0x14, 0x00, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 11,
        ]);
        // DHT AC0: 1 symbol of length 1 => bit '0' decodes to EOB (0x00)
        jpeg.extend_from_slice(&[
            0xFF, 0xC4, 0x00, 0x14, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x00,
        ]);
        // SOS: 1 component (id=1, td=0, ta=0), Ss=0, Se=63, Ah/Al=0
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0]);
        // Entropy stream: 20 MCUs, each = DC sym 11 (bit 0) + 11 ones (diff=+2047) + AC EOB (bit 0)
        let mut bw = JpegBitWriter::new(jpeg);
        for _ in 0..20 {
            bw.write_bits(0, 1);
            bw.write_bits(0x7FF, 11);
            bw.write_bits(0, 1);
        }
        let mut bytes = bw.finish();
        bytes.extend_from_slice(&[0xFF, 0xD9]);

        let rect = RedactRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 8.0,
        };
        assert_eq!(
            redact_image_bytes(
                &bytes,
                "image/jpeg",
                &[rect],
                RedactCoordSpace::ImagePixels,
                Some((160, 8)),
                0,
            ),
            Err(ImageRedactionError::DecodeFailed("jpeg_dc_overflow"))
        );
    }
}
