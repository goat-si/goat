export interface ContainedImageRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/**
 * Computes the rendered image rectangle inside a `(layoutWidth, layoutHeight)` container
 * when drawn with `resizeMode="contain"` for media of size `(mediaWidth, mediaHeight)`.
 */
export function containImageRect(
  layoutWidth: number,
  layoutHeight: number,
  mediaWidth?: number,
  mediaHeight?: number,
): ContainedImageRect | null {
  if (
    !Number.isFinite(layoutWidth) ||
    !Number.isFinite(layoutHeight) ||
    layoutWidth <= 0 ||
    layoutHeight <= 0
  ) {
    return null;
  }
  if (
    mediaWidth === undefined ||
    mediaHeight === undefined ||
    !Number.isFinite(mediaWidth) ||
    !Number.isFinite(mediaHeight) ||
    mediaWidth <= 0 ||
    mediaHeight <= 0
  ) {
    return { x: 0, y: 0, width: layoutWidth, height: layoutHeight };
  }
  const containerAspect = layoutWidth / layoutHeight;
  const mediaAspect = mediaWidth / mediaHeight;
  if (mediaAspect > containerAspect) {
    const renderedHeight = layoutWidth / mediaAspect;
    return {
      x: 0,
      y: (layoutHeight - renderedHeight) / 2,
      width: layoutWidth,
      height: renderedHeight,
    };
  }
  const renderedWidth = layoutHeight * mediaAspect;
  return {
    x: (layoutWidth - renderedWidth) / 2,
    y: 0,
    width: renderedWidth,
    height: layoutHeight,
  };
}

/**
 * Maps a container touch offset into host CSS/display coordinates clamped to viewport bounds,
 * accounting for `resizeMode="contain"` letterboxing/pillarboxing when media aspect differs
 * from the measured container rect.
 */
export function mapLiveViewTouchToPoint(
  locationX: number,
  locationY: number,
  layoutWidth: number,
  layoutHeight: number,
  viewportWidth: number,
  viewportHeight: number,
  frameWidth?: number,
  frameHeight?: number,
): { readonly x: number; readonly y: number } | null {
  if (
    !Number.isFinite(locationX) ||
    !Number.isFinite(locationY) ||
    viewportWidth <= 0 ||
    viewportHeight <= 0
  ) {
    return null;
  }
  const mediaWidth = frameWidth !== undefined && frameWidth > 0 ? frameWidth : viewportWidth;
  const mediaHeight = frameHeight !== undefined && frameHeight > 0 ? frameHeight : viewportHeight;
  const rect = containImageRect(layoutWidth, layoutHeight, mediaWidth, mediaHeight);
  if (rect === null || rect.width <= 0 || rect.height <= 0) {
    return null;
  }
  const fx = Math.max(0, Math.min(1, (locationX - rect.x) / rect.width));
  const fy = Math.max(0, Math.min(1, (locationY - rect.y) / rect.height));
  return {
    x: Math.round(fx * viewportWidth),
    y: Math.round(fy * viewportHeight),
  };
}

/**
 * Computes overlay coordinates for a normalized `[0, 1]` agent cursor inside a container
 * whose frame is rendered with `resizeMode="contain"`, preventing cursor drift when
 * letterboxing/pillarboxing occurs (e.g. under `maxHeight: "100%"`).
 */
export function liveViewCursorPosition(
  fx: number,
  fy: number,
  layoutWidth: number,
  layoutHeight: number,
  frameWidth?: number,
  frameHeight?: number,
): { readonly left: number | `${number}%`; readonly top: number | `${number}%` } {
  const clampedFx = Math.max(0, Math.min(1, fx));
  const clampedFy = Math.max(0, Math.min(1, fy));
  const rect = containImageRect(layoutWidth, layoutHeight, frameWidth, frameHeight);
  if (rect !== null) {
    return {
      left: Math.round((rect.x + clampedFx * rect.width) * 100) / 100,
      top: Math.round((rect.y + clampedFy * rect.height) * 100) / 100,
    };
  }
  return {
    left: `${clampedFx * 100}%`,
    top: `${clampedFy * 100}%`,
  };
}
