// Makes a palette reach every surface (devlog 2026-12-11 prompt themes, owner feedback "show the whole app change"):
// the shell's semantic token layer (--surface-*, --fg-*, --border-*, DESIGN.md) mapped from the palette roles, and one
// stylesheet that applies the palette on every [data-v1] boundary. Those boundaries redeclare the lifted tokens
// (--background, --card, ...) from the scoped v1 stylesheet, so values set on <html> alone stop at the first boundary.
// The stylesheet exists only while a palette is active; the default look and safe mode never create it.

import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import { parseColorToRgba } from "./lib/cssColorParse.ts";

const SCOPE_STYLE_ID = "goat2-palette-scope";

type Rgb = readonly [number, number, number];

function parseOpaqueSrgb(value: string | undefined): Rgb | null {
  if (!value) return null;
  const trimmed = value.trim();
  const hex6 = /^#([0-9a-f]{6})$/i.exec(trimmed);
  if (hex6?.[1] !== undefined) {
    const h = hex6[1];
    return [Number.parseInt(h.slice(0, 2), 16), Number.parseInt(h.slice(2, 4), 16), Number.parseInt(h.slice(4, 6), 16)];
  }
  const hex3 = /^#([0-9a-f]{3})$/i.exec(trimmed);
  if (hex3?.[1] !== undefined) {
    const h = hex3[1];
    const r = h.slice(0, 1);
    const g = h.slice(1, 2);
    const b = h.slice(2, 3);
    return [Number.parseInt(r + r, 16), Number.parseInt(g + g, 16), Number.parseInt(b + b, 16)];
  }
  const rgbMatch = /^rgb\(\s*(\d{1,3})[\s,]+(\d{1,3})[\s,]+(\d{1,3})\s*\)$/i.exec(trimmed);
  if (rgbMatch) {
    return [Number(rgbMatch[1]), Number(rgbMatch[2]), Number(rgbMatch[3])];
  }
  return null;
}

function linearizeSrgbChannel(byte: number): number {
  const c = Math.min(255, Math.max(0, byte)) / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

function srgbLuminance(rgb: Rgb): number {
  const [r, g, b] = rgb;
  return 0.2126 * linearizeSrgbChannel(r) + 0.7152 * linearizeSrgbChannel(g) + 0.0722 * linearizeSrgbChannel(b);
}

function srgbContrast(a: Rgb, b: Rgb): number {
  const lumA = srgbLuminance(a);
  const lumB = srgbLuminance(b);
  const hi = Math.max(lumA, lumB);
  const lo = Math.min(lumA, lumB);
  return (hi + 0.05) / (lo + 0.05);
}

/**
 * Ensures a foreground token paired with `background` meets WCAG AA (>= 4.5:1) when `background` is a parseable
 * opaque sRGB color. Non-opaque or low-contrast candidates fall back to the higher-contrast neutral ink (#15171b / #ffffff).
 */
export function pickReadableForeground(background: string | undefined, preferred: string | undefined): string | undefined {
  const bg = parseOpaqueSrgb(background);
  if (!bg) return preferred;
  const fg = parseOpaqueSrgb(preferred);
  if (fg && srgbContrast(bg, fg) >= 4.5) return preferred;
  const darkInk: Rgb = [21, 23, 27];
  const lightInk: Rgb = [255, 255, 255];
  return srgbContrast(bg, lightInk) >= srgbContrast(bg, darkInk) ? "#ffffff" : "#15171b";
}

/** An opaque theme colour in any notation a theme may use, as 0..255 channels. */
function opaqueRgb(value: string | undefined): Rgb | null {
  const parsed = value ? parseColorToRgba(value) : null;
  return parsed && parsed.a >= 1 ? [parsed.r * 255, parsed.g * 255, parsed.b * 255] : null;
}

/**
 * Keeps a signal or link colour readable on every surface it is drawn on (WCAG AA, or as readable as the theme's own
 * text where that is less). A colour that is too weak moves toward the text colour in steps and keeps its hue as long
 * as it can. The built-in palettes pass unchanged; this is for imported themes.
 */
export function readableSignal(
  preferred: string | undefined,
  text: string | undefined,
  surfaces: ReadonlyArray<string | undefined>,
): string | undefined {
  const signal = opaqueRgb(preferred);
  const ink = opaqueRgb(text);
  if (!signal || !ink) return preferred;
  const floors = surfaces
    .map(opaqueRgb)
    .filter((rgb): rgb is Rgb => rgb !== null)
    .map((rgb) => ({ rgb, min: Math.min(4.5, srgbContrast(ink, rgb)) }));
  const readable = (color: Rgb) => floors.every(({ rgb, min }) => srgbContrast(color, rgb) >= min);
  if (readable(signal)) return preferred;
  for (let step = 1; step < 20; step += 1) {
    const channel = (i: 0 | 1 | 2) => Math.round(signal[i] + (ink[i] - signal[i]) * (step / 20));
    const mixed: Rgb = [channel(0), channel(1), channel(2)];
    if (readable(mixed)) return "rgb(" + mixed.join(" ") + ")";
  }
  return text;
}

/** The first candidate that is visibly lighter than its floor, else the first that differs from it, else the first. */
function stepAbove(floor: string | undefined, candidates: ReadonlyArray<string | undefined>): string | undefined {
  const base = opaqueRgb(floor);
  if (!base) return candidates[0];
  const steps = candidates.map((value) => ({ value, rgb: opaqueRgb(value) }));
  const distinct = steps.filter(({ rgb }) => rgb !== null && srgbContrast(rgb, base) >= 1.05);
  const lighter = distinct.find(({ rgb }) => rgb !== null && srgbLuminance(rgb) > srgbLuminance(base));
  return (lighter ?? distinct[0] ?? steps[0])?.value;
}

/**
 * The fill of a danger button, the label on it (WCAG AA) and its hover. A theme may name any red, so the label is white,
 * the neutral ink or black, whichever reads first, and hover moves the fill away from the label.
 */
function dangerFill(danger: string | undefined, canvas: string | undefined): { fill: string; hover: string; label: string } | null {
  const parsed = danger ? parseColorToRgba(danger) : null;
  if (!parsed) return null;
  const floor = opaqueRgb(canvas) ?? [255, 255, 255];
  // A translucent red is flattened over the canvas: the label is chosen for what the person sees.
  const channel = (value: number, i: 0 | 1 | 2) => Math.round(value * 255 * parsed.a + floor[i] * (1 - parsed.a));
  const fill: Rgb = [channel(parsed.r, 0), channel(parsed.g, 1), channel(parsed.b, 2)];
  const labels: ReadonlyArray<readonly [string, Rgb]> = [["#ffffff", [255, 255, 255]], ["#15171b", [21, 23, 27]], ["#000000", [0, 0, 0]]];
  const label = labels.find(([, rgb]) => srgbContrast(rgb, fill) >= 4.5)?.[0] ?? "#000000";
  const away = label === "#ffffff" ? 0 : 255;
  const css = (rgb: Rgb) => "rgb(" + rgb.join(" ") + ")";
  const lift = (i: 0 | 1 | 2) => Math.round(fill[i] * 0.9 + away * 0.1);
  return { fill: css(fill), hover: css([lift(0), lift(1), lift(2)]), label };
}

/**
 * The chosen row on a raised surface: the grey of the other chosen rows in light, unless the theme's grey does not show on
 * its own cards, and a tint of the ink in dark (app.css --raised-row-selected).
 */
function raisedSelected(selected: string | undefined, text: string | undefined, dark: boolean, surfaces: ReadonlyArray<string | undefined>): string | undefined {
  const row = opaqueRgb(selected);
  const raised = surfaces.map(opaqueRgb);
  if (!dark && row && raised.every((surface) => surface !== null && srgbContrast(row, surface) >= 1.2)) return selected;
  const ink = opaqueRgb(text);
  return ink ? "rgb(" + ink.map(Math.round).join(" ") + " / 0.12)" : undefined;
}

/** The DESIGN.md surface, ink and border tokens for a palette's resolved colors. */
export function semanticShellTokens(
  colors: Readonly<Record<string, string>>,
  appearance: ThemeAppearance,
): ReadonlyArray<readonly [string, string | undefined]> {
  const canvas = colors["canvas"];
  const surface = colors["surface"] ?? canvas;
  const raised = colors["surfaceRaised"] ?? colors["muted"] ?? surface;
  const sidebar = colors["sidebar"] ?? canvas;
  const text = colors["text"];
  const muted = colors["mutedForeground"] ?? colors["textMuted"];
  const faint = colors["placeholder"] ?? colors["secondaryLabel"] ?? muted;
  const border = colors["border"];
  const rowHover = colors["sidebarRowHover"] ?? colors["accentSurface"];
  const rowActive = colors["sidebarRowActive"] ?? colors["sidebarRowSelected"] ?? raised;
  const selected = colors["sidebarRowSelected"] ?? colors["accentSurface"] ?? colors["secondary"] ?? raised;
  // Shell primary buttons paint --fg-primary (text) as background and --fg-on-primary as foreground.
  // Prefer messageActionForeground when messageAction matches text, else canvas, and enforce >= 4.5:1 opaque contrast.
  const preferredOnPrimary =
    colors["messageAction"] && text && colors["messageAction"].toLowerCase() === text.toLowerCase()
      ? (colors["messageActionForeground"] ?? canvas)
      : (canvas ?? colors["messageActionForeground"] ?? colors["accentForeground"]);
  const onPrimary = pickReadableForeground(text, preferredOnPrimary);
  const page = colors["chrome"] ?? sidebar;
  const overlay = colors["surfaceOverlay"] ?? surface;
  const dark = appearance === "dark";
  // Cards sit lighter than their page in both themes, and a segmented thumb lighter than its track (DESIGN.md 2.1, 2.3).
  const card = stepAbove(page, dark ? [surface, raised, overlay] : [raised, canvas, overlay]);
  const segmentTrack = dark ? rowHover : selected;
  const segmentThumb = stepAbove(segmentTrack, dark ? [overlay, raised, surface] : [raised, canvas, overlay]);
  const signalSurfaces = [canvas, page, sidebar, card, overlay, selected];
  const signal = (value: string | undefined) => readableSignal(value, text, signalSurfaces);
  const accent = signal(colors["accent"]);
  const signalDanger = colors["errorForeground"] ?? colors["error"];
  const danger = dangerFill(signalDanger, canvas);
  return [
    ["--surface-shell", page],
    ["--surface-sidebar", sidebar],
    ["--surface-well", canvas],
    ["--surface-code-well", colors["codeBackground"] ?? raised],
    ["--surface-bevel-outer", surface],
    ["--surface-bevel-inner", raised],
    ["--surface-user-bubble", colors["messageSurface"] ?? surface],
    ["--surface-row-hover", rowHover],
    ["--surface-row-active", rowActive],
    ["--surface-row-selected", selected],
    ["--raised-row-selected", raisedSelected(selected, text, dark, [card, raised, overlay])],
    ["--surface-popover", overlay],
    ["--surface-page", page],
    ["--surface-card", card],
    ["--segment-track", segmentTrack],
    ["--segment-thumb", segmentThumb],
    ["--border-subtle", border],
    ["--border-bevel-outer", border],
    ["--border-bevel-inner", border],
    ["--border-strong", colors["sidebarBorder"] ?? border],
    ["--fg-primary", text],
    ["--fg-on-primary", onPrimary],
    ["--fg-secondary", colors["secondaryForeground"] ?? text],
    ["--fg-muted", muted],
    ["--fg-faint", faint],
    ["--signal-needs", signal(colors["warningForeground"] ?? colors["warning"])],
    ["--signal-unread", accent],
    ["--fg-link", accent],
    ["--signal-danger", signalDanger],
    ["--danger-fill", danger?.fill],
    ["--danger-fill-hover", danger?.hover],
    ["--fg-on-danger", danger?.label],
    ["--signal-warning", colors["warningForeground"] ?? colors["warning"]],
    ["--goat-composer-fill", raised],
    ["--app-chrome-background", page],
  ];
}

/** Writes (or removes, for an empty list) the stylesheet that carries the palette into every [data-v1] boundary. */
export function syncPaletteScope(declarations: ReadonlyArray<readonly [string, string]>): void {
  if (typeof document === "undefined") return;
  const existing = document.getElementById(SCOPE_STYLE_ID);
  if (declarations.length === 0) {
    existing?.remove();
    return;
  }
  const body = declarations.map(([prop, value]) => `  ${prop}: ${value} !important;`).join("\n");
  const css = `[data-v1], [data-v1-body] {\n${body}\n}\n`;
  const style = existing ?? document.createElement("style");
  if (!existing) {
    style.id = SCOPE_STYLE_ID;
    document.head.append(style);
  }
  if (style.textContent !== css) style.textContent = css;
}
