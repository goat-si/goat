import type { GhosttyColor } from "./core";

export function blend(foreground: GhosttyColor, background: GhosttyColor): GhosttyColor {
  const channel = (front: number, back: number) => Math.floor((front * 155 + back * 100) / 255);
  return {
    r: channel(foreground.r, background.r),
    g: channel(foreground.g, background.g),
    b: channel(foreground.b, background.b),
  };
}

/** The selection tint without a theme, and the one assumed for a CSS color this module cannot read. */
export const DEFAULT_SELECTION_BACKGROUND = "rgba(72, 122, 191, 0.35)";
const WHITE: GhosttyColor = { r: 255, g: 255, b: 255 };
const BLACK: GhosttyColor = { r: 0, g: 0, b: 0 };
/** WCAG 2.2 AA for normal text. */
const MIN_TEXT_CONTRAST = 4.5;

export interface TranslucentColor extends GhosttyColor {
  readonly a: number;
}

const HEX = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const RGB = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:\s*[,/]\s*([\d.]+)(%?))?\s*\)$/i;

/** Reads the CSS colors terminal themes use: hex with or without alpha, rgb() and rgba(). */
export function parseCssColor(css: string): TranslucentColor | null {
  const value = css.trim();
  const hex = HEX.exec(value)?.[1];
  if (hex !== undefined) {
    const wide = hex.length > 4 ? hex : [...hex].map((digit) => digit + digit).join("");
    const byte = (index: number) => Number.parseInt(wide.slice(index * 2, index * 2 + 2), 16);
    return { r: byte(0), g: byte(1), b: byte(2), a: wide.length === 8 ? byte(3) / 255 : 1 };
  }
  const rgb = RGB.exec(value);
  if (rgb === null) return null;
  const channel = (index: number) => Math.min(255, Number(rgb[index]));
  const alpha = rgb[4] === undefined ? 1 : Number(rgb[4]) / (rgb[5] === "%" ? 100 : 1);
  return { r: channel(1), g: channel(2), b: channel(3), a: Math.min(1, alpha) };
}

export function compositeOver(top: TranslucentColor, bottom: GhosttyColor): GhosttyColor {
  const channel = (over: number, under: number) => Math.round(over * top.a + under * (1 - top.a));
  return { r: channel(top.r, bottom.r), g: channel(top.g, bottom.g), b: channel(top.b, bottom.b) };
}

/** WCAG 2.2 relative luminance of an sRGB color. */
export function relativeLuminance(color: GhosttyColor): number {
  const linear = (value: number) => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
}

export function contrastRatio(a: GhosttyColor, b: GhosttyColor): number {
  const [low, high] = [relativeLuminance(a), relativeLuminance(b)].sort((x, y) => x - y) as [number, number];
  return (high + 0.05) / (low + 0.05);
}

/**
 * The text color of a selected cell: its own while that stays readable on the selection, else the theme's text or
 * background color, else white or black. One of the last two always reaches 4.5:1.
 */
export function resolveSelectionForeground(
  foreground: GhosttyColor,
  cellBackground: GhosttyColor,
  selection: TranslucentColor,
  themeForeground: GhosttyColor,
  themeBackground: GhosttyColor,
  minRatio = MIN_TEXT_CONTRAST,
): GhosttyColor {
  const behind = compositeOver(selection, cellBackground);
  const readable = [foreground, themeForeground, themeBackground, WHITE, BLACK].find(
    (color) => contrastRatio(color, behind) >= minRatio,
  );
  if (readable !== undefined) return readable;
  return contrastRatio(WHITE, behind) >= contrastRatio(BLACK, behind) ? WHITE : BLACK;
}

/** [resolveSelectionForeground] for the cells of one frame, which repeat few color pairs. */
export function createSelectionForeground(
  selectionBackground: string | undefined,
  theme: { readonly foreground: GhosttyColor; readonly background: GhosttyColor },
): (foreground: GhosttyColor, cellBackground: GhosttyColor) => GhosttyColor {
  const selection =
    parseCssColor(selectionBackground ?? DEFAULT_SELECTION_BACKGROUND) ??
    (parseCssColor(DEFAULT_SELECTION_BACKGROUND) as TranslucentColor);
  const known = new Map<number, GhosttyColor>();
  const rgb = (color: GhosttyColor) => (color.r << 16) | (color.g << 8) | color.b;
  return (foreground, cellBackground) => {
    const key = rgb(foreground) * 0x1000000 + rgb(cellBackground);
    let color = known.get(key);
    if (color === undefined) {
      color = resolveSelectionForeground(
        foreground,
        cellBackground,
        selection,
        theme.foreground,
        theme.background,
      );
      known.set(key, color);
    }
    return color;
  };
}
