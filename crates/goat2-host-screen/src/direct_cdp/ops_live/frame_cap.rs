//! Additive DPR-aware HD `frameCap` parser and budget enforcement for direct-CDP `live_frame`.
//!
//! Backward-compatible: when `frameCap` is omitted, `maxWidth` keeps the legacy `16..=960` bound
//! and `256 KiB` byte budget. When `frameCap` is present, DPR-aware HD negotiation unlocks up to
//! `1920 px` strictly bounded by per-frame byte budget and FPS budget.

use serde_json::{Map, Value};

pub(super) const LIVE_FRAME_MIN_WIDTH: u64 = 16;
pub(super) const LIVE_FRAME_LEGACY_MAX_WIDTH: u64 = 960;
pub(super) const LIVE_FRAME_HD_MID_WIDTH: u64 = 1_440;
pub(super) const LIVE_FRAME_HD_MAX_WIDTH: u64 = 1_920;
pub(super) const LIVE_FRAME_DEFAULT_QUALITY: u64 = 70;
pub(super) const LIVE_FRAME_MIN_BYTES: usize = 1_024;
/// The largest live frame (liveControl.ts LIVE_FRAME_MAX_BYTES).
pub(crate) const LIVE_FRAME_MAX_BYTES: usize = 256 * 1024;
const LIVE_FRAME_HD_MID_MIN_BYTES: usize = 128 * 1024;
const LIVE_FRAME_HD_FULL_MIN_BYTES: usize = 192 * 1024;
const LIVE_FRAME_MIN_DPR: f64 = 1.0;
const LIVE_FRAME_MAX_DPR: f64 = 3.0;
const LIVE_FRAME_MIN_FPS: u64 = 1;
/// Most pictures a second a viewer may name (PreviewFrameCap).
const LIVE_FRAME_MAX_FPS: u64 = 60;

/// Validated, budget-bounded parameters for one direct-CDP `live_frame` capture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LiveFrameParams {
    pub(super) max_width: u64,
    pub(super) quality: u8,
    pub(super) dpr: f64,
    pub(super) max_bytes: usize,
}

fn bounded_u64(
    obj: &Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
    default: u64,
) -> Option<u64> {
    match obj.get(key) {
        None => Some(default),
        Some(value) => value.as_u64().filter(|n| (min..=max).contains(n)),
    }
}

fn optional_u64(obj: &Map<String, Value>, key: &str, min: u64, max: u64) -> Option<Option<u64>> {
    match obj.get(key) {
        None => Some(None),
        Some(value) => value.as_u64().filter(|n| (min..=max).contains(n)).map(Some),
    }
}

fn optional_dpr(obj: &Map<String, Value>) -> Option<f64> {
    match obj.get("dpr") {
        None => Some(LIVE_FRAME_MIN_DPR),
        Some(value) => value
            .as_f64()
            .filter(|d| d.is_finite() && (LIVE_FRAME_MIN_DPR..=LIVE_FRAME_MAX_DPR).contains(d)),
    }
}

fn byte_budget_max_width(max_bytes: usize) -> u64 {
    if max_bytes < LIVE_FRAME_HD_MID_MIN_BYTES {
        LIVE_FRAME_LEGACY_MAX_WIDTH
    } else if max_bytes < LIVE_FRAME_HD_FULL_MIN_BYTES {
        LIVE_FRAME_HD_MID_WIDTH
    } else {
        LIVE_FRAME_HD_MAX_WIDTH
    }
}

fn fps_budget_max_width(max_fps: Option<u64>) -> u64 {
    match max_fps {
        Some(fps) if fps > 8 => LIVE_FRAME_LEGACY_MAX_WIDTH,
        Some(fps) if fps > 6 => LIVE_FRAME_HD_MID_WIDTH,
        _ => LIVE_FRAME_HD_MAX_WIDTH,
    }
}

fn scale_width_by_dpr(width: u64, dpr: f64) -> u64 {
    let scaled = (width as f64 * dpr).round();
    if !scaled.is_finite() || scaled <= 0.0 {
        LIVE_FRAME_MIN_WIDTH
    } else if scaled >= LIVE_FRAME_HD_MAX_WIDTH as f64 {
        LIVE_FRAME_HD_MAX_WIDTH
    } else {
        scaled as u64
    }
}

/// Parses and validates `live_frame` request parameters, returning `None` on any invalid or
/// out-of-bounds field so callers fail closed with `refused("params_not_allowed")`.
pub(super) fn parse_live_frame_params(request: &Map<String, Value>) -> Option<LiveFrameParams> {
    let owner_ok = matches!(request.get("allowHumanOwner"), None | Some(Value::Bool(_)));
    if !owner_ok {
        return None;
    }
    let quality = u8::try_from(bounded_u64(
        request,
        "quality",
        1,
        100,
        LIVE_FRAME_DEFAULT_QUALITY,
    )?)
    .ok()?;

    let Some(raw_cap) = request.get("frameCap") else {
        let max_width = bounded_u64(
            request,
            "maxWidth",
            LIVE_FRAME_MIN_WIDTH,
            LIVE_FRAME_LEGACY_MAX_WIDTH,
            LIVE_FRAME_LEGACY_MAX_WIDTH,
        )?;
        return Some(LiveFrameParams {
            max_width,
            quality,
            dpr: LIVE_FRAME_MIN_DPR,
            max_bytes: LIVE_FRAME_MAX_BYTES,
        });
    };

    let cap = raw_cap.as_object()?;
    let dpr = optional_dpr(cap)?;
    let cap_css_width = optional_u64(
        cap,
        "cssWidth",
        LIVE_FRAME_MIN_WIDTH,
        LIVE_FRAME_HD_MAX_WIDTH,
    )?;
    let cap_max_width = optional_u64(
        cap,
        "maxWidth",
        LIVE_FRAME_MIN_WIDTH,
        LIVE_FRAME_HD_MAX_WIDTH,
    )?;
    let cap_max_bytes = optional_u64(
        cap,
        "maxBytes",
        LIVE_FRAME_MIN_BYTES as u64,
        LIVE_FRAME_MAX_BYTES as u64,
    )?;
    let cap_max_fps = optional_u64(cap, "maxFps", LIVE_FRAME_MIN_FPS, LIVE_FRAME_MAX_FPS)?;
    let req_max_width = optional_u64(
        request,
        "maxWidth",
        LIVE_FRAME_MIN_WIDTH,
        LIVE_FRAME_HD_MAX_WIDTH,
    )?;

    let max_bytes = usize::try_from(cap_max_bytes.unwrap_or(LIVE_FRAME_MAX_BYTES as u64))
        .ok()?
        .clamp(LIVE_FRAME_MIN_BYTES, LIVE_FRAME_MAX_BYTES);
    let explicit_ceiling = req_max_width
        .unwrap_or(LIVE_FRAME_HD_MAX_WIDTH)
        .min(cap_max_width.unwrap_or(LIVE_FRAME_HD_MAX_WIDTH));
    let desired_width = if let Some(css) = cap_css_width {
        scale_width_by_dpr(css, dpr).min(explicit_ceiling)
    } else if cap_max_width.is_some() || req_max_width.is_some() {
        explicit_ceiling
    } else {
        scale_width_by_dpr(LIVE_FRAME_LEGACY_MAX_WIDTH, dpr)
    };
    let budget_ceiling = byte_budget_max_width(max_bytes).min(fps_budget_max_width(cap_max_fps));
    let max_width = desired_width
        .min(budget_ceiling)
        .clamp(LIVE_FRAME_MIN_WIDTH, LIVE_FRAME_HD_MAX_WIDTH);

    Some(LiveFrameParams {
        max_width,
        quality,
        dpr,
        max_bytes,
    })
}
