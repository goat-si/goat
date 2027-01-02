import { contrastRatio, relativeLuminance } from "../lib/colorLuminance";
import type { GhosttyColor, GhosttyTheme } from "./ghostty/core";

/** WCAG 2.2 AA minimum contrast ratio for normal terminal text. */
export const TERMINAL_MIN_CONTRAST = 4.5;

const BLACK: GhosttyColor = { r: 0, g: 0, b: 0 };
const WHITE: GhosttyColor = { r: 255, g: 255, b: 255 };
/** Exact WCAG relative luminance midpoint where black and white have equal contrast (~4.58:1). */
const LIGHT_BACKGROUND_LUMINANCE = Math.sqrt(1.05 * 0.05) - 0.05;

function hexToGhosttyColor(hex: string): GhosttyColor {
  const value = Number.parseInt(hex.slice(1), 16);
  return { r: (value >> 16) & 255, g: (value >> 8) & 255, b: value & 255 };
}

/**
 * Recessed Precision ANSI 16-color palettes: Light keeps all 16 colors (including white [7] and
 * bright white [15]) >= 4.5:1; Dark keeps foregrounds [1..15] >= 4.5:1 and dark black [0].
 */
export const TERMINAL_ANSI_PALETTES: {
  readonly light: readonly GhosttyColor[];
  readonly dark: readonly GhosttyColor[];
} = {
  light: [
    "#15171b",
    "#b51d2b",
    "#0f6d43",
    "#7a4d00",
    "#0f5699",
    "#8e248f",
    "#0b667a",
    "#4a525e",
    "#555e6b",
    "#c41e2f",
    "#12703c",
    "#854f00",
    "#115ea6",
    "#9b269c",
    "#0d6a80",
    "#363e49",
  ].map(hexToGhosttyColor),
  dark: [
    "#1c1e24",
    "#f47070",
    "#3dd68c",
    "#e6c449",
    "#6cb0ff",
    "#d982e6",
    "#43c8e0",
    "#e3e7ee",
    "#939cab",
    "#ff878f",
    "#6ee7b7",
    "#fcd34d",
    "#83c1ff",
    "#e59ef0",
    "#6ad8ec",
    "#f1f2f5",
  ].map(hexToGhosttyColor),
};

function mixColor(from: GhosttyColor, to: GhosttyColor, t: number): GhosttyColor {
  return {
    r: Math.round(from.r + (to.r - from.r) * t),
    g: Math.round(from.g + (to.g - from.g) * t),
    b: Math.round(from.b + (to.b - from.b) * t),
  };
}

/**
 * Adjusts `color` toward black or white (whichever reaches higher contrast against `background`)
 * until WCAG 2.2 contrast reaches at least `minContrast`, preserving hue as closely as possible.
 */
export function ensureMinimumContrast(
  color: GhosttyColor,
  background: GhosttyColor,
  minContrast = TERMINAL_MIN_CONTRAST,
): GhosttyColor {
  if (contrastRatio(color, background) >= minContrast) return color;
  const target =
    contrastRatio(BLACK, background) >= contrastRatio(WHITE, background) ? BLACK : WHITE;
  if (contrastRatio(target, background) < minContrast) return target;

  let low = 0;
  let high = 1;
  for (let step = 0; step < 12; step += 1) {
    const mid = (low + high) / 2;
    if (contrastRatio(mixColor(color, target, mid), background) >= minContrast) {
      high = mid;
    } else {
      low = mid;
    }
  }
  const candidate = mixColor(color, target, high);
  if (contrastRatio(candidate, background) >= minContrast) return candidate;
  return target;
}

/**
 * Enforces >= 4.5:1 WCAG contrast on a terminal theme's foreground and ANSI palette against its
 * background. On light backgrounds, all 16 ANSI slots (including ANSI white [7] and bright white
 * [15]) are enforced. On dark backgrounds, foreground ANSI slots [1..15] are enforced while slot
 * [0] stays dark so TUI ANSI-black backgrounds remain legible.
 */
export function enforceTerminalThemeContrast(
  theme: GhosttyTheme,
  minContrast = TERMINAL_MIN_CONTRAST,
): GhosttyTheme {
  const { background } = theme;
  const isLight = relativeLuminance(background) > LIGHT_BACKGROUND_LUMINANCE;
  const foreground = ensureMinimumContrast(theme.foreground, background, minContrast);
  const palette = theme.palette?.map((entry, index) => {
    if (!isLight && index === 0) return entry;
    return ensureMinimumContrast(entry, background, minContrast);
  });
  return {
    ...theme,
    foreground,
    ...(palette !== undefined ? { palette } : {}),
  };
}
