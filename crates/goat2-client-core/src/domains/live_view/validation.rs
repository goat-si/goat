//! Frame dimension validation, FPS estimation, and viewport coordinate clamping for `live_view`.

use std::collections::VecDeque;

use crate::domains::live_view::types::{
    LiveViewDomainError, LiveViewFrameTelemetryInput, LiveViewInputAction, LiveViewTargetKind,
};

/// Maximum viewport or frame dimension accepted (`16384`, matching `goat2-contracts::preview_frames`).
pub const MAX_LIVE_VIEW_DIMENSION: u32 = 16_384;
/// Maximum text input length in Unicode scalar values (matching `LIVE_VIEW_INPUT_TEXT_MAX_CHARS`).
pub const MAX_LIVE_VIEW_TEXT_CHARS: usize = 10_000;
/// Maximum absolute scroll delta clamped per wheel/scroll event.
pub const MAX_LIVE_VIEW_SCROLL_DELTA: f64 = 4_096.0;
/// Minimum allowed touch swipe duration in milliseconds.
pub const MIN_LIVE_VIEW_SWIPE_DURATION_MS: u32 = 10;
/// Maximum allowed touch swipe duration in milliseconds.
pub const MAX_LIVE_VIEW_SWIPE_DURATION_MS: u32 = 5_000;

pub(crate) fn validate_frame_dimensions(
    frame: &LiveViewFrameTelemetryInput,
) -> Result<(), LiveViewDomainError> {
    if frame.frame_width == 0
        || frame.frame_height == 0
        || frame.viewport_width == 0
        || frame.viewport_height == 0
    {
        return Err(LiveViewDomainError::InvalidFrameMetadata {
            reason: "frame and viewport dimensions must be non-zero".into(),
        });
    }
    if frame.frame_width > MAX_LIVE_VIEW_DIMENSION
        || frame.frame_height > MAX_LIVE_VIEW_DIMENSION
        || frame.viewport_width > MAX_LIVE_VIEW_DIMENSION
        || frame.viewport_height > MAX_LIVE_VIEW_DIMENSION
    {
        return Err(LiveViewDomainError::InvalidFrameMetadata {
            reason: format!("dimensions exceed {MAX_LIVE_VIEW_DIMENSION}"),
        });
    }
    Ok(())
}

pub(crate) fn compute_fps_x10(timestamps: &VecDeque<u64>) -> u32 {
    if timestamps.len() < 2 {
        return 0;
    }
    let Some(&first) = timestamps.front() else {
        return 0;
    };
    let Some(&last) = timestamps.back() else {
        return 0;
    };
    let elapsed_ms = last.saturating_sub(first);
    if elapsed_ms == 0 {
        return 0;
    }
    let intervals = (timestamps.len() - 1) as u128;
    let fps_x10 = intervals.saturating_mul(10_000) / u128::from(elapsed_ms);
    u32::try_from(fps_x10.min(u128::from(u32::MAX))).unwrap_or(u32::MAX)
}

fn clamp_point(
    x: f64,
    y: f64,
    viewport_w: u32,
    viewport_h: u32,
) -> Result<(f64, f64, bool), LiveViewDomainError> {
    if viewport_w == 0 || viewport_h == 0 {
        return Err(LiveViewDomainError::InvalidInputAction {
            reason: "viewport dimensions are not yet known".into(),
        });
    }
    if !x.is_finite() || !y.is_finite() {
        return Err(LiveViewDomainError::InvalidInputAction {
            reason: "coordinates must be finite numbers".into(),
        });
    }
    let max_x = f64::from(viewport_w);
    let max_y = f64::from(viewport_h);
    let cx = x.clamp(0.0, max_x);
    let cy = y.clamp(0.0, max_y);
    let clamped = (cx - x).abs() > f64::EPSILON || (cy - y).abs() > f64::EPSILON;
    Ok((cx, cy, clamped))
}

pub(crate) fn validate_and_clamp_action(
    target_kind: LiveViewTargetKind,
    viewport_w: u32,
    viewport_h: u32,
    action: LiveViewInputAction,
) -> Result<(LiveViewInputAction, bool), LiveViewDomainError> {
    match action {
        LiveViewInputAction::Tap { x, y } => {
            let (cx, cy, clamped) = clamp_point(x, y, viewport_w, viewport_h)?;
            Ok((LiveViewInputAction::Tap { x: cx, y: cy }, clamped))
        }
        LiveViewInputAction::PointerMove { x, y } => {
            let (cx, cy, clamped) = clamp_point(x, y, viewport_w, viewport_h)?;
            Ok((LiveViewInputAction::PointerMove { x: cx, y: cy }, clamped))
        }
        LiveViewInputAction::PointerDown { x, y, button } => {
            let (cx, cy, clamped) = clamp_point(x, y, viewport_w, viewport_h)?;
            Ok((
                LiveViewInputAction::PointerDown {
                    x: cx,
                    y: cy,
                    button,
                },
                clamped,
            ))
        }
        LiveViewInputAction::PointerUp { x, y, button } => {
            let (cx, cy, clamped) = clamp_point(x, y, viewport_w, viewport_h)?;
            Ok((
                LiveViewInputAction::PointerUp {
                    x: cx,
                    y: cy,
                    button,
                },
                clamped,
            ))
        }
        LiveViewInputAction::Scroll {
            x,
            y,
            delta_x,
            delta_y,
        } => {
            if !delta_x.is_finite() || !delta_y.is_finite() {
                return Err(LiveViewDomainError::InvalidInputAction {
                    reason: "scroll deltas must be finite numbers".into(),
                });
            }
            let (cx, cy, p_clamped) = clamp_point(x, y, viewport_w, viewport_h)?;
            let cdx = delta_x.clamp(-MAX_LIVE_VIEW_SCROLL_DELTA, MAX_LIVE_VIEW_SCROLL_DELTA);
            let cdy = delta_y.clamp(-MAX_LIVE_VIEW_SCROLL_DELTA, MAX_LIVE_VIEW_SCROLL_DELTA);
            let d_clamped =
                (cdx - delta_x).abs() > f64::EPSILON || (cdy - delta_y).abs() > f64::EPSILON;
            Ok((
                LiveViewInputAction::Scroll {
                    x: cx,
                    y: cy,
                    delta_x: cdx,
                    delta_y: cdy,
                },
                p_clamped || d_clamped,
            ))
        }
        LiveViewInputAction::Swipe {
            start_x,
            start_y,
            end_x,
            end_y,
            duration_ms,
        } => {
            let (sx, sy, s_clamped) = clamp_point(start_x, start_y, viewport_w, viewport_h)?;
            let (ex, ey, e_clamped) = clamp_point(end_x, end_y, viewport_w, viewport_h)?;
            let clamped_dur = duration_ms.clamp(
                MIN_LIVE_VIEW_SWIPE_DURATION_MS,
                MAX_LIVE_VIEW_SWIPE_DURATION_MS,
            );
            Ok((
                LiveViewInputAction::Swipe {
                    start_x: sx,
                    start_y: sy,
                    end_x: ex,
                    end_y: ey,
                    duration_ms: clamped_dur,
                },
                s_clamped || e_clamped || clamped_dur != duration_ms,
            ))
        }
        LiveViewInputAction::TextInput { text } => {
            let count = text.chars().count();
            if count == 0 || count > MAX_LIVE_VIEW_TEXT_CHARS {
                return Err(LiveViewDomainError::InvalidInputAction {
                    reason: format!("text input must be 1..={MAX_LIVE_VIEW_TEXT_CHARS} chars"),
                });
            }
            if text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            {
                return Err(LiveViewDomainError::InvalidInputAction {
                    reason: "text input contains forbidden control characters".into(),
                });
            }
            Ok((LiveViewInputAction::TextInput { text }, false))
        }
        LiveViewInputAction::KeyPress { key, down } => {
            let trimmed = key.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > 64
                || trimmed.chars().any(char::is_control)
            {
                return Err(LiveViewDomainError::InvalidInputAction {
                    reason: "key name must be 1..=64 printable characters".into(),
                });
            }
            Ok((
                LiveViewInputAction::KeyPress {
                    key: trimmed.to_owned(),
                    down,
                },
                false,
            ))
        }
        LiveViewInputAction::HistoryNavigate { back } => {
            if target_kind != LiveViewTargetKind::BrowserTab {
                return Err(LiveViewDomainError::InvalidInputAction {
                    reason: "history navigation is only valid on browser tabs".into(),
                });
            }
            Ok((LiveViewInputAction::HistoryNavigate { back }, false))
        }
    }
}
