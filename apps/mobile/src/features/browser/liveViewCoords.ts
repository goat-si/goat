/** Maps a viewport touch offset into host CSS/display coordinates clamped to viewport bounds. */
export function mapLiveViewTouchToPoint(
  locationX: number,
  locationY: number,
  layoutWidth: number,
  layoutHeight: number,
  viewportWidth: number,
  viewportHeight: number,
): { readonly x: number; readonly y: number } | null {
  if (
    !Number.isFinite(locationX) ||
    !Number.isFinite(locationY) ||
    layoutWidth <= 0 ||
    layoutHeight <= 0 ||
    viewportWidth <= 0 ||
    viewportHeight <= 0
  ) {
    return null;
  }
  const fx = Math.max(0, Math.min(1, locationX / layoutWidth));
  const fy = Math.max(0, Math.min(1, locationY / layoutHeight));
  return {
    x: Math.round(fx * viewportWidth),
    y: Math.round(fy * viewportHeight),
  };
}
