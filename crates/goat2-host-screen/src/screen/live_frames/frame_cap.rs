//! DPR-aware HD `frameCap` negotiation and viewer pacing bounds for browser live frames.
//!
//! Callers that omit `frameCap` ([BrowserViewerAsk::clamped]) keep the backward-compatible 960 px
//! ceiling (`limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH`). Callers that negotiate an additive
//! [BrowserFrameCap] ([BrowserViewerAsk::clamped_with_frame_cap]) unlock DPR-scaled HD frames up
//! to [HD_BROWSER_MAX_WIDTH] (1920 px), strictly bounded by per-frame byte budget, FPS cap, and
//! sustained bandwidth budget.

use goat2_contracts::{PreviewFrameCap, PreviewFrameDpr, ThreadId, limits};

/// Default browser live frame width (px) when caller omits `maxWidth`.
pub const DEFAULT_BROWSER_MAX_WIDTH: u32 = 720;
/// Minimum allowed browser live frame width (px).
pub const MIN_BROWSER_MAX_WIDTH: u32 = 16;
/// Legacy browser live frame width ceiling (px) when caller omits `frameCap`.
pub const LEGACY_BROWSER_MAX_WIDTH: u32 = limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH;
/// DPR-aware HD browser live frame width ceiling (px) when caller negotiates `frameCap`.
pub const HD_BROWSER_MAX_WIDTH: u32 = 1_920;
/// Intermediate HD tier width ceiling (px) for 1.5x DPR or mid byte/FPS budgets.
pub const HD_BROWSER_MID_WIDTH: u32 = 1_440;
/// Maximum allowed browser live frame height (px).
pub const MAX_BROWSER_FRAME_HEIGHT: u32 = 4_096;
/// Default browser live frame interval (ms) — 4 fps keeps paired phones cool.
pub const DEFAULT_BROWSER_INTERVAL_MS: u32 = 250;
/// Minimum browser live frame interval (ms) — caps capture at 10 fps.
pub const MIN_BROWSER_INTERVAL_MS: u32 = 100;
/// Maximum browser live frame interval (ms).
pub const MAX_BROWSER_INTERVAL_MS: u32 = 5_000;
/// Minimum browser live frame interval (ms) for 1440px HD tier (8 fps).
pub const HD_MID_MIN_INTERVAL_MS: u32 = 125;
/// Minimum browser live frame interval (ms) for 1920px Full HD tier (6 fps).
pub const HD_FULL_MIN_INTERVAL_MS: u32 = 167;
/// Minimum allowed per-frame JPEG byte cap (1 KiB).
pub const MIN_BROWSER_FRAME_BYTES: usize = 1_024;
/// Byte budget threshold required to unlock 1440px HD frames (128 KiB).
pub const HD_MID_MIN_BYTES: usize = 128 * 1_024;
/// Byte budget threshold required to unlock 1920px Full HD frames (192 KiB).
pub const HD_FULL_MIN_BYTES: usize = 192 * 1_024;
/// Maximum sustained stream bandwidth budget (2 MiB/s) when negotiating HD `frameCap`.
pub const MAX_BROWSER_STREAM_BYTES_PER_SEC: usize = 2_048 * 1_024;
/// Maximum allowed browser live FPS cap (matches [MIN_BROWSER_INTERVAL_MS]).
pub const MAX_BROWSER_FPS: u32 = 10;
/// Most pictures a second of a viewer that asks for more than [MAX_BROWSER_FPS]: it follows the page's own cast
/// where there is one, and polls as any other viewer elsewhere.
pub const MAX_CAST_FPS: u32 = 60;
/// Most a cast sends one viewer, counted on real pictures: 52 a second at the usual 117 KB, 24 at the largest size.
pub const MAX_CAST_BYTES_PER_SEC: usize = 6_144 * 1_024;
/// Minimum supported DPR factor.
pub const MIN_BROWSER_DPR: f32 = 1.0;
/// Maximum supported DPR factor.
pub const MAX_BROWSER_DPR: f32 = 3.0;

/// Additive DPR-aware HD `frameCap` negotiation parameters supplied by a viewer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrowserFrameCap {
    /// Optional logical CSS width (px) multiplied by clamped `dpr`.
    pub css_width: Option<u32>,
    /// Viewer display device pixel ratio (non-finite or < 1.0 clamps to 1.0; capped at 3.0).
    pub dpr: f32,
    /// Optional per-frame byte budget (clamped to `1024..=PREVIEW_FRAME_MAX_BYTES`).
    pub max_bytes: Option<usize>,
    /// Optional maximum frame rate. Above 10 the viewer follows a cast, unless `max_bytes` is below the limit.
    pub max_fps: Option<u32>,
}

/// Clamped width, pacing, and byte-budget request for a browser live-view viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserViewerAsk {
    pub max_width: u32,
    pub frame_interval_ms: u32,
    pub max_bytes: usize,
    /// Set for a viewer that sent a `frameCap`: the page may be captured at this many device pixels per
    /// CSS pixel.
    pub dpr: Option<PreviewFrameDpr>,
    /// Set for a viewer that follows a cast: the least time between two pictures. `frame_interval_ms` is for polling.
    pub cast_interval_ms: Option<u32>,
}

impl BrowserViewerAsk {
    /// The ask of a viewer as its subscription or media ticket names it.
    pub fn negotiated(
        max_width: Option<u32>,
        frame_interval_ms: Option<u32>,
        frame_cap: Option<PreviewFrameCap>,
    ) -> Self {
        let ceiling = |cap: PreviewFrameCap| max_width.into_iter().chain(cap.max_width).min();
        Self::clamped_with_frame_cap(
            frame_cap.map_or(max_width, ceiling),
            frame_interval_ms,
            frame_cap.map(|cap| BrowserFrameCap {
                css_width: cap.css_width,
                dpr: cap.dpr.map_or(MIN_BROWSER_DPR, |dpr| dpr.get() as f32),
                max_bytes: cap.max_bytes.and_then(|bytes| usize::try_from(bytes).ok()),
                max_fps: cap.max_fps,
            }),
        )
    }

    /// Backward-compatible viewer clamping when caller omits `frameCap` (960 px ceiling).
    pub fn clamped(max_width: Option<u32>, frame_interval_ms: Option<u32>) -> Self {
        Self {
            max_width: max_width
                .unwrap_or(DEFAULT_BROWSER_MAX_WIDTH)
                .clamp(MIN_BROWSER_MAX_WIDTH, LEGACY_BROWSER_MAX_WIDTH),
            frame_interval_ms: frame_interval_ms
                .unwrap_or(DEFAULT_BROWSER_INTERVAL_MS)
                .clamp(MIN_BROWSER_INTERVAL_MS, MAX_BROWSER_INTERVAL_MS),
            max_bytes: limits::PREVIEW_FRAME_MAX_BYTES,
            dpr: None,
            cast_interval_ms: None,
        }
    }

    /// DPR-aware HD `frameCap` negotiation strictly bounded by per-frame byte budget,
    /// FPS cap, and sustained stream bandwidth ceiling.
    ///
    /// Delegates to [Self::clamped] when `frame_cap` is `None`.
    pub fn clamped_with_frame_cap(
        max_width: Option<u32>,
        frame_interval_ms: Option<u32>,
        frame_cap: Option<BrowserFrameCap>,
    ) -> Self {
        let Some(cap) = frame_cap else {
            return Self::clamped(max_width, frame_interval_ms);
        };
        let dpr = sanitize_dpr(cap.dpr);
        let max_bytes = cap
            .max_bytes
            .unwrap_or(limits::PREVIEW_FRAME_MAX_BYTES)
            .clamp(MIN_BROWSER_FRAME_BYTES, limits::PREVIEW_FRAME_MAX_BYTES);
        let cast_interval_ms = cap
            .max_fps
            .filter(|fps| *fps > MAX_BROWSER_FPS && max_bytes == limits::PREVIEW_FRAME_MAX_BYTES)
            .map(|fps| 1_000 / fps.min(MAX_CAST_FPS));
        let max_fps = cap.max_fps.map(|fps| fps.clamp(1, MAX_BROWSER_FPS));
        let max_fps = max_fps.filter(|_| cast_interval_ms.is_none());

        let desired_width = match (cap.css_width, max_width) {
            (Some(css), Some(explicit_max)) => scale_width_by_dpr(css, dpr).min(explicit_max),
            (Some(css), None) => scale_width_by_dpr(css, dpr),
            (None, Some(explicit_max)) => explicit_max,
            (None, None) => scale_width_by_dpr(DEFAULT_BROWSER_MAX_WIDTH, dpr),
        };
        let budget_width_cap = byte_budget_max_width(max_bytes).min(fps_budget_max_width(max_fps));
        let negotiated_width = desired_width
            .min(budget_width_cap)
            .clamp(MIN_BROWSER_MAX_WIDTH, HD_BROWSER_MAX_WIDTH);

        let mut interval_ms = frame_interval_ms
            .unwrap_or(DEFAULT_BROWSER_INTERVAL_MS)
            .clamp(MIN_BROWSER_INTERVAL_MS, MAX_BROWSER_INTERVAL_MS);
        if let Some(fps) = max_fps {
            interval_ms = interval_ms.max(1_000_u32.div_ceil(fps));
        }
        interval_ms = interval_ms.max(width_min_interval_ms(negotiated_width));
        let bw_min_interval = u32::try_from(
            (max_bytes as u64)
                .saturating_mul(1_000)
                .div_ceil(MAX_BROWSER_STREAM_BYTES_PER_SEC as u64),
        )
        .unwrap_or(MAX_BROWSER_INTERVAL_MS);
        interval_ms = interval_ms
            .max(bw_min_interval)
            .clamp(MIN_BROWSER_INTERVAL_MS, MAX_BROWSER_INTERVAL_MS);

        Self {
            max_width: negotiated_width,
            frame_interval_ms: interval_ms,
            max_bytes,
            dpr: PreviewFrameDpr::new(f64::from(dpr)),
            cast_interval_ms,
        }
    }
}

/// Subscription target for [super::BrowserLiveFramesHub::subscribe].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPreviewWatch {
    pub thread_id: ThreadId,
    pub tab_id: Option<String>,
    pub ask: BrowserViewerAsk,
    /// True only for authenticated local-owner sidebar UI sockets on this host; always false for
    /// paired phones, remote peers, and agents.
    pub local_owner: bool,
}

/// Sanitizes a raw display DPR into `MIN_BROWSER_DPR..=MAX_BROWSER_DPR`.
pub fn sanitize_dpr(dpr: f32) -> f32 {
    if !dpr.is_finite() || dpr < MIN_BROWSER_DPR {
        MIN_BROWSER_DPR
    } else {
        dpr.min(MAX_BROWSER_DPR)
    }
}

/// Width cap allowed by a per-frame JPEG byte budget.
pub const fn byte_budget_max_width(max_bytes: usize) -> u32 {
    if max_bytes < HD_MID_MIN_BYTES {
        LEGACY_BROWSER_MAX_WIDTH
    } else if max_bytes < HD_FULL_MIN_BYTES {
        HD_BROWSER_MID_WIDTH
    } else {
        HD_BROWSER_MAX_WIDTH
    }
}

/// Width cap allowed by an explicit maximum FPS cap.
pub const fn fps_budget_max_width(max_fps: Option<u32>) -> u32 {
    match max_fps {
        Some(fps) if fps > 8 => LEGACY_BROWSER_MAX_WIDTH,
        Some(fps) if fps > 6 => HD_BROWSER_MID_WIDTH,
        _ => HD_BROWSER_MAX_WIDTH,
    }
}

/// Minimum frame interval (ms) required to keep encode & transport budgets bounded for `width`.
pub const fn width_min_interval_ms(width: u32) -> u32 {
    if width > HD_BROWSER_MID_WIDTH {
        HD_FULL_MIN_INTERVAL_MS
    } else if width > LEGACY_BROWSER_MAX_WIDTH {
        HD_MID_MIN_INTERVAL_MS
    } else {
        MIN_BROWSER_INTERVAL_MS
    }
}

fn scale_width_by_dpr(width: u32, dpr: f32) -> u32 {
    let scaled = (f64::from(width) * f64::from(dpr)).round();
    if !scaled.is_finite() || scaled <= 0.0 {
        MIN_BROWSER_MAX_WIDTH
    } else if scaled >= f64::from(HD_BROWSER_MAX_WIDTH) {
        HD_BROWSER_MAX_WIDTH
    } else {
        scaled as u32
    }
}
