/** Snaps a CSS-pixel coordinate or metric to the `1 / devicePixelRatio` device-pixel grid. */
export function snapToDevicePixel(value: number, devicePixelRatio = 1): number {
  const ratio = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  return Math.round(value * ratio) / ratio;
}

export function terminalContentOriginY(
  mountHeight: number,
  padding: number,
  rows: number,
  cellHeight: number,
  anchorBottom: boolean,
  devicePixelRatio = 1,
): number {
  const ratio = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  const snappedPadding = Math.floor(padding * ratio) / ratio;
  if (!anchorBottom) return snappedPadding;
  const slack = Math.max(0, mountHeight - padding * 2 - rows * cellHeight);
  // Floor on the 1/dpr grid so rounding never pushes the bottom row past the mount edge.
  return Math.floor((padding + slack) * ratio) / ratio;
}

export function shouldBlinkTerminalCursor(state: {
  readonly focused: boolean;
  readonly cursorBlinking: boolean;
  readonly cursorVisible: boolean;
  readonly reducedMotion: boolean;
}): boolean {
  return state.focused && state.cursorBlinking && state.cursorVisible && !state.reducedMotion;
}
