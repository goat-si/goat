// How the active theme draws inline marks (`:mark[...]`): the theme's `marks` as attributes and variables on <html>, which
// marks.css reads. Loaded with the Markdown renderer, never with the entry.
import "./marks.css";
import "../i18n/groups/marks.ts";
import { MARK_RANKS, MARK_TONES } from "@goat2/shared/inlineMarks";
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import { getAppearancePaletteState, subscribeAppearancePalette } from "../appearanceHostSync.ts";
import { isSafeAppearance } from "../appearanceSafeMode.ts";
import { isSafeCssColor, type ImportedThemePalette } from "../appearanceThemeImport.ts";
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
  /** Only the colors the theme sets. The rest come from the active palette. */
  readonly ranks: Readonly<Record<string, string>>;
  readonly tones: Readonly<Record<string, string>>;
}

export const DEFAULT_MARK_STYLE: MarkStyle = { shape: "highlighter", intensity: "medium", ranks: {}, tones: {} };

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

/** A theme's `marks` of any shape as a complete style: unknown values read as `base`. */
export function readMarkStyle(raw: unknown, base: MarkStyle = DEFAULT_MARK_STYLE): MarkStyle {
  if (typeof raw !== "object" || raw === null) return base;
  const marks = raw as ThemeExtraValue;
  return {
    shape: pick(marks["shape"], MARK_SHAPES) ?? base.shape,
    intensity: pick(marks["intensity"], MARK_INTENSITIES) ?? base.intensity,
    ranks: { ...base.ranks, ...colors(marks["ranks"], MARK_RANKS) },
    tones: { ...base.tones, ...colors(marks["tones"], MARK_TONES) },
  };
}

export function markStyleOf(theme: ImportedThemePalette | null, appearance: ThemeAppearance): MarkStyle {
  if (!theme) return DEFAULT_MARK_STYLE;
  return readMarkStyle(theme.variantMarks?.[appearance], readMarkStyle(theme.marks));
}

/** The imported or agent theme on screen. A built-in palette has no extras. */
export function activeCustomTheme(): ImportedThemePalette | null {
  const { activePaletteId: id, customThemes, environmentTheme } = getAppearancePaletteState();
  if (isSafeAppearance() || BUILT_IN_THEMES.some((theme) => theme.id === id)) return null;
  return customThemes.find((theme) => theme.id === id) ?? (environmentTheme?.id === id ? environmentTheme : null);
}

export function applyMarkStyle(style: MarkStyle, root: HTMLElement = document.documentElement): void {
  root.setAttribute("data-mark-shape", style.shape);
  root.setAttribute("data-mark-intensity", style.intensity);
  const set = (name: string, value: string | undefined) =>
    value ? root.style.setProperty(name, value) : root.style.removeProperty(name);
  for (const rank of MARK_RANKS) set(`--mark-rank-${rank}`, style.ranks[rank]);
  for (const tone of MARK_TONES) set(`--mark-tone-${tone}`, style.tones[tone]);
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
  const paint = () => applyMarkStyle(markStyleOf(activeCustomTheme(), getRenderedAppearance()));
  const label = () => applyMarkLabels(document.documentElement);
  paint();
  label();
  subscribeAppearancePalette(paint);
  subscribeRenderedAppearance(paint);
  subscribeWebLocale(label);
}
