// The Fleet screen's type: one font stack and the text style its rows, menus, banners and cards share.
import type { CSSProperties } from "react";

export const FLEET_FONT = '"SF Pro", system-ui, sans-serif';

/** Fleet text of a size and line height (px), in a color, at an optional variable-font weight. */
export const fleetText = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FLEET_FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});
