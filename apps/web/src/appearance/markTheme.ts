// How the active theme draws inline marks (`:mark[...]`): the theme's `marks` as attributes and variables on <html>, which
// marks.css reads. Loaded with the Markdown renderer, never with the entry.
import "./marks.css";
import "../i18n/groups/marks.ts";
import { MARK_RANKS, MARK_TONES, type MarkTone } from "@goat2/shared/inlineMarks";
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import { getAppearancePaletteState, subscribeAppearancePalette } from "../appearanceHostSync.ts";
import { isSafeAppearance } from "../appearanceSafeMode.ts";
import {
  computeCompositedContrast,
  isSafeCssColor,
  parseColorToRgba,
  type ImportedThemePalette,
} from "../appearanceThemeImport.ts";
import { getRenderedAppearance, subscribeRenderedAppearance } from "../hooks/useTheme.ts";
import { subscribeWebLocale, t } from "../i18n/index.ts";
import { BUILT_IN_THEMES } from "../lib/themePaletteColors.ts";
import type { ThemeExtraValue } from "./themeExtras.ts";

export const MARK_SHAPES = ["highlighter", "plate", "band", "underline", "pill", "none"] as const;
export const MARK_INTENSITIES = ["off", "low", "medium", "high"] as const;
export type MarkShape = (typeof MARK_SHAPES)[number];
export type MarkIntensity = (typeof MARK_INTENSITIES)[number];

export interface MarkStyle {
  readonly shape: MarkShape;
  readonly intensity: MarkIntensity;
  /** Only the colors the theme sets. The rest are the stock tones of the mode on screen. */
  readonly ranks: Readonly<Record<string, string>>;
  readonly tones: Readonly<Record<string, string>>;
}

/** What a theme that has `marks` gets for the parts it leaves out. A theme without `marks` shows plain text. */
export const BASE_MARK_STYLE: MarkStyle = { shape: "highlighter", intensity: "low", ranks: {}, tones: {} };

/** The same stock tones as the phone apps (goat2-host-kit inline marks). */
export const STOCK_MARK_TONES: Readonly<Record<ThemeAppearance, Readonly<Record<MarkTone, string>>>> = {
  light: { neutral: "#b45309", good: "#15803d", warn: "#c2410c", danger: "#b91c1c" },
  dark: { neutral: "#fbbf24", good: "#4ade80", warn: "#fb923c", danger: "#f87171" },
};

function pick<T extends string>(value: unknown, allowed: readonly T[]): T | null {
  return allowed.find((known) => known === value) ?? null;
}

function colors(value: unknown, keys: readonly (string | number)[]): Record<string, string> {
  if (typeof value !== "object" || value === null) return {};
  const map = value as Readonly<Record<string, unknown>>;
  return Object.fromEntries(
    keys.flatMap((key) => {
      const color = map[key];
      return typeof color === "string" && isSafeCssColor(color) ? [[String(key), color.trim()]] : [];
    }),
  );
}

/** A theme's `marks` of any shape over `base`. Null when neither says anything. */
export function readMarkStyle(raw: unknown, base: MarkStyle | null = null): MarkStyle | null {
  if (typeof raw !== "object" || raw === null) return base;
  const marks = raw as ThemeExtraValue;
  const from = base ?? BASE_MARK_STYLE;
  return {
    shape: pick(marks["shape"], MARK_SHAPES) ?? from.shape,
    intensity: pick(marks["intensity"], MARK_INTENSITIES) ?? from.intensity,
    ranks: { ...from.ranks, ...colors(marks["ranks"], MARK_RANKS) },
    tones: { ...from.tones, ...colors(marks["tones"], MARK_TONES) },
  };
}

export function markStyleOf(theme: ImportedThemePalette | null, appearance: ThemeAppearance): MarkStyle | null {
  return theme ? readMarkStyle(theme.variantMarks?.[appearance], readMarkStyle(theme.marks)) : null;
}

/** Black or white text on an opaque fill, whichever reads better. A translucent fill keeps the text color around it. */
function inkOn(fill: string): string | null {
  const color = parseColorToRgba(fill);
  if (!color || color.a < 1) return null;
  const contrast = (ink: string) => computeCompositedContrast(color, parseColorToRgba(ink)!);
  return contrast("#111111") >= contrast("#ffffff") ? "#111111" : "#ffffff";
}

/** The imported or agent theme on screen. A built-in palette has no extras. */
export function activeCustomTheme(): ImportedThemePalette | null {
  const { activePaletteId: id, customThemes, environmentTheme } = getAppearancePaletteState();
  if (isSafeAppearance() || BUILT_IN_THEMES.some((theme) => theme.id === id)) return null;
  return customThemes.find((theme) => theme.id === id) ?? (environmentTheme?.id === id ? environmentTheme : null);
}

export function applyMarkStyle(
  style: MarkStyle | null,
  appearance: ThemeAppearance,
  root: HTMLElement = document.documentElement,
): void {
  const shown = style && style.intensity !== "off" && style.shape !== "none" ? style : null;
  const attribute = (name: string, value: string | undefined) =>
    value ? root.setAttribute(name, value) : root.removeAttribute(name);
  attribute("data-mark-shape", shown?.shape);
  attribute("data-mark-intensity", shown?.intensity);
  const stock = STOCK_MARK_TONES[appearance];
  const set = (name: string, color: string | undefined) => {
    const ink = color ? inkOn(color) : null;
    if (color) root.style.setProperty(`--mark-color-${name}`, color);
    else root.style.removeProperty(`--mark-color-${name}`);
    if (ink) root.style.setProperty(`--mark-ink-${name}`, ink);
    else root.style.removeProperty(`--mark-ink-${name}`);
  };
  for (const rank of MARK_RANKS) set(String(rank), shown ? (shown.ranks[rank] ?? shown.tones.neutral ?? stock.neutral) : undefined);
  for (const tone of MARK_TONES) if (tone !== "neutral") set(tone, shown ? (shown.tones[tone] ?? stock[tone]) : undefined);
}

/** What a screen reader says before a mark, as CSS strings: generated text is never copied or found by Find. */
function applyMarkLabels(root: HTMLElement): void {
  const labels = {
    "1": t("marks.rank1"),
    "2": t("marks.rank2"),
    "3": t("marks.rank3"),
    good: t("marks.good"),
    warn: t("marks.warn"),
    danger: t("marks.danger"),
  };
  for (const [name, label] of Object.entries(labels)) root.style.setProperty(`--mark-label-${name}`, JSON.stringify(label));
}

let started = false;

/** Paints the active theme's marks and keeps them current. Idempotent. */
export function startMarkTheme(): void {
  if (started || typeof document === "undefined") return;
  started = true;
  const paint = () => {
    const appearance = getRenderedAppearance();
    applyMarkStyle(markStyleOf(activeCustomTheme(), appearance), appearance);
  };
  const label = () => applyMarkLabels(document.documentElement);
  paint();
  label();
  subscribeAppearancePalette(paint);
  subscribeRenderedAppearance(paint);
  subscribeWebLocale(label);
}
