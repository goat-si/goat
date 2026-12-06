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
