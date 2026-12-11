// Helper for Appearance settings: built-in palette selection, editor/native theme JSON import,
// localStorage cache persistence, strict WCAG contrast & alpha checks, and live CSS custom property
// syncing across both lifted [data-v1] tokens and GOAT 2 --goat2-* shell chrome variables.
import { isSafeAppearance } from "./appearanceSafeMode.ts";
import { semanticShellTokens, syncPaletteScope } from "./appearancePaletteScope.ts";
import {
  BUILT_IN_THEMES,
  getThemeColorsForAppearance,
  type ThemeAppearance,
  type ThemeDefinition,
} from "@goat2/client/theme-palettes";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "./themePaletteColors.ts";
import { isVsCodeThemeFile, parseThemeImport, parseVsCodeThemeFile } from "./vscodeThemeImport.ts";
import { THEME_FILE_VERSION } from "./themePalette.ts";
import { THEME_CSS_MAX_LENGTH } from "@goat2/contracts";
import { __resetThemeCssForTests, syncThemeCss } from "./themeCss.ts";

export const ACTIVE_THEME_PALETTE_STORAGE_KEY = "goat2:theme-palette";
export const CUSTOM_THEMES_STORAGE_KEY = "goat2:custom-themes";
export const DEFAULT_THEME_PALETTE_ID = "default";
// GOAT 1 ThemeImportDialog.tsx:36 MAX_THEME_FILE_BYTES.
export const THEME_IMPORT_MAX_BYTES = 256 * 1024;

export const MIN_IMPORT_CONTRAST = 4.5;

export interface ImportedThemePalette {
  readonly id: string;
  readonly label: string;
  readonly appearance: ThemeAppearance;
  readonly colors: Readonly<Record<string, string>>;
  readonly variants?: Readonly<Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>>>;
  /** Theme CSS from a theme file or a host theme record, shown through GOAT 1's strict sanitizer (themeCss.ts). */
  readonly css?: string;
  readonly source: "editor-json" | "native-json" | "host-environment";
}

export type ThemeImportErrorCode =
  | "too_large"
  | "invalid_json"
  | "missing_colors"
  | "invalid_color"
  | "low_contrast"
  | "unreadable_theme"
  | "css_invalid"
  | "css_resource";

export type ThemeImportResult =
  | {
      readonly ok: true;
      readonly theme: ImportedThemePalette;
      /** A pasted VS Code theme without a name: it took GOAT 1's generic name and may need a number. */
      readonly unnamed?: boolean;
    }
  | { readonly ok: false; readonly errorCode: ThemeImportErrorCode; readonly detail: string };

export interface ThemeSwatchColors {
  readonly canvas: string;
  readonly sidebar: string;
  readonly accent: string;
  readonly text: string;
}

export const APPLIED_CSS_PROPERTIES: ReadonlyArray<string> = [
  // Lifted [data-v1] semantic tokens
  "--background",
  "--foreground",
  "--card",
  "--card-foreground",
  "--popover",
  "--popover-foreground",
  "--primary",
  "--primary-foreground",
  "--secondary",
  "--secondary-foreground",
  "--muted",
  "--muted-foreground",
  "--accent",
  "--accent-foreground",
  "--border",
  "--input",
  "--ring",
  "--sidebar",
  "--sidebar-foreground",
  "--sidebar-border",
  // GOAT 2 shell chrome variables (apps/web/src/app.css)
  "--goat2-bg",
  "--goat2-canvas",
  "--goat2-surface",
  "--goat2-surface-subtle",
  "--goat2-surface-muted",
  "--goat2-popover",
  "--goat2-composer",
  "--goat2-rail",
  "--goat2-sidebar",
  "--goat2-sidebar-muted",
  "--goat2-input-bg",
  "--goat2-row-selected",
  "--goat2-popover-selected",
  "--goat2-selected-strong",
  "--goat2-seg-track",
  "--goat2-seg-active",
  "--goat2-ink",
  "--goat2-ink-soft",
  "--goat2-ink-body",
  "--goat2-ink-secondary",
  "--goat2-muted",
  "--goat2-muted-soft",
  "--goat2-faint",
  "--goat2-border",
  "--goat2-border-soft",
  "--goat2-border-strong",
  "--goat2-input-border",
  "--goat2-line",
  "--goat2-card-border",
  "--goat2-accent-blue",
  "--goat2-focus-ring",
  "--goat2-primary-ink",
  "--goat2-message-bot",
  "--goat2-message-user",
  "--goat2-message-user-ink",
  "--goat2-analysis-bg",
  // DESIGN.md semantic shell tokens (appearancePaletteScope.ts)
  "--surface-shell",
  "--surface-sidebar",
  "--surface-well",
  "--surface-code-well",
  "--surface-bevel-outer",
  "--surface-bevel-inner",
  "--surface-user-bubble",
  "--surface-row-selected",
  "--surface-popover",
  "--border-subtle",
  "--border-bevel-outer",
  "--border-bevel-inner",
  "--border-strong",
  "--fg-primary",
  "--fg-on-primary",
  "--fg-secondary",
  "--fg-muted",
  "--fg-faint",
  "--goat-composer-fill",
  "--app-chrome-background",
  // Legacy palette mirror tokens
  "--goat2-palette-canvas",
  "--goat2-palette-surface",
  "--goat2-palette-text",
  "--goat2-palette-accent",
  "--goat2-palette-sidebar",
];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export interface RgbTuple {
  readonly r: number;
  readonly g: number;
  readonly b: number;
}

export interface RgbaTuple extends RgbTuple {
  readonly a: number;
}

const LIGHT_BACKDROP_RGB: RgbTuple = { r: 1, g: 1, b: 1 };
const DARK_BACKDROP_RGB: RgbTuple = { r: 24 / 255, g: 24 / 255, b: 24 / 255 };

const NUMBER_RE = /^[+-]?(?:\d+(?:\.\d+)?|\.\d+)$/;

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

function parseAlphaToken(token: string | undefined): number | null {
  if (token === undefined) return 1;
  const trimmed = token.trim();
  if (trimmed.endsWith("%")) {
    const raw = trimmed.slice(0, -1);
    if (!NUMBER_RE.test(raw)) return null;
    const n = Number.parseFloat(raw);
    return Number.isFinite(n) ? clamp01(n / 100) : null;
  }
  if (!NUMBER_RE.test(trimmed)) return null;
  const n = Number.parseFloat(trimmed);
  return Number.isFinite(n) ? clamp01(n) : null;
}

function parseHueDegrees(token: string): number | null {
  const lower = token.trim().toLowerCase();
  if (lower === "none") return 0;
  let factor = 1;
  let numStr = lower;
  if (lower.endsWith("deg")) {
    numStr = lower.slice(0, -3);
  } else if (lower.endsWith("grad")) {
    factor = 0.9;
    numStr = lower.slice(0, -4);
  } else if (lower.endsWith("rad")) {
    factor = 180 / Math.PI;
    numStr = lower.slice(0, -3);
  } else if (lower.endsWith("turn")) {
    factor = 360;
    numStr = lower.slice(0, -4);
  }
  if (!NUMBER_RE.test(numStr)) return null;
  const n = Number.parseFloat(numStr);
  if (!Number.isFinite(n)) return null;
  const deg = (n * factor) % 360;
  return deg < 0 ? deg + 360 : deg;
}

function parsePercentage01(token: string): number | null {
  const trimmed = token.trim();
  if (!trimmed.endsWith("%")) return null;
  const raw = trimmed.slice(0, -1);
  if (!NUMBER_RE.test(raw)) return null;
  const n = Number.parseFloat(raw);
  return Number.isFinite(n) ? clamp01(n / 100) : null;
}

function parseHexToRgba(hex: string): RgbaTuple | null {
  const body = hex.slice(1);
  if (!/^[0-9a-fA-F]+$/.test(body)) return null;
  if (body.length === 3 || body.length === 4) {
    const r = Number.parseInt(body.charAt(0) + body.charAt(0), 16);
    const g = Number.parseInt(body.charAt(1) + body.charAt(1), 16);
    const b = Number.parseInt(body.charAt(2) + body.charAt(2), 16);
    const a = body.length === 4 ? Number.parseInt(body.charAt(3) + body.charAt(3), 16) : 255;
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b) || Number.isNaN(a)) return null;
    return { r: r / 255, g: g / 255, b: b / 255, a: a / 255 };
  }
  if (body.length === 6 || body.length === 8) {
    const r = Number.parseInt(body.slice(0, 2), 16);
    const g = Number.parseInt(body.slice(2, 4), 16);
    const b = Number.parseInt(body.slice(4, 6), 16);
    const a = body.length === 8 ? Number.parseInt(body.slice(6, 8), 16) : 255;
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b) || Number.isNaN(a)) return null;
    return { r: r / 255, g: g / 255, b: b / 255, a: a / 255 };
  }
  return null;
}

function splitFunctionalArgs(body: string): { readonly channels: string[]; readonly alpha: string | undefined } | null {
  const trimmed = body.trim();
  if (!trimmed) return null;
  if (trimmed.includes(",")) {
    // Legacy comma-separated syntax cannot mix with `/` alpha.
    if (trimmed.includes("/")) return null;
    const parts = trimmed.split(",").map((part) => part.trim());
    if (parts.some((part) => part.length === 0)) return null;
    if (parts.length !== 3 && parts.length !== 4) return null;
    return {
      channels: parts.slice(0, 3),
      alpha: parts[3],
    };
  }
  // CSS Color 4 space-separated syntax with optional `/ alpha`.
  const slashParts = trimmed.split("/");
  if (slashParts.length > 2) return null;
  const channels = (slashParts[0] ?? "").trim().split(/\s+/).filter(Boolean);
  if (channels.length !== 3) return null;
  const alpha = slashParts.length === 2 ? (slashParts[1] ?? "").trim() : undefined;
  if (slashParts.length === 2 && (!alpha || /\s/.test(alpha))) return null;
  return { channels, alpha };
}

function hslToRgb(hDeg: number, s: number, l: number): RgbTuple {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((hDeg / 60) % 2) - 1));
  const m = l - c / 2;
  let r1 = 0;
  let g1 = 0;
  let b1 = 0;
  if (hDeg < 60) {
    r1 = c;
    g1 = x;
  } else if (hDeg < 120) {
    r1 = x;
    g1 = c;
  } else if (hDeg < 180) {
    g1 = c;
    b1 = x;
  } else if (hDeg < 240) {
    g1 = x;
    b1 = c;
  } else if (hDeg < 300) {
    r1 = x;
    b1 = c;
  } else {
    r1 = c;
    b1 = x;
  }
  return {
    r: clamp01(r1 + m),
    g: clamp01(g1 + m),
    b: clamp01(b1 + m),
  };
}

/** Parses hex, rgb()/rgba(), hsl()/hsla(), and oklch() colors including alpha channel. Returns null if malformed. */
export function parseColorToRgba(raw: string): RgbaTuple | null {
  const value = raw.trim();
  if (value.length === 0 || value.length > 64) return null;
  if (/[;{}<>\\"']/.test(value)) return null;
  if (value.startsWith("#")) {
    return parseHexToRgba(value);
  }
  const fnMatch = /^(rgba?|hsla?|oklch)\(([^()]+)\)$/i.exec(value);
  if (!fnMatch) return null;
  const fnName = (fnMatch[1] ?? "").toLowerCase();
  const body = fnMatch[2] ?? "";

  if (fnName === "rgb" || fnName === "rgba") {
    const args = splitFunctionalArgs(body);
    if (!args) return null;
    const parseCh = (token: string | undefined): number | null => {
      if (!token) return null;
      if (token.endsWith("%")) {
        const rawNum = token.slice(0, -1);
        if (!NUMBER_RE.test(rawNum)) return null;
        const n = Number.parseFloat(rawNum);
        return Number.isFinite(n) ? clamp01(n / 100) : null;
      }
      if (!NUMBER_RE.test(token)) return null;
      const n = Number.parseFloat(token);
      return Number.isFinite(n) ? clamp01(n / 255) : null;
    };
    const r = parseCh(args.channels[0]);
    const g = parseCh(args.channels[1]);
    const b = parseCh(args.channels[2]);
    const a = parseAlphaToken(args.alpha);
    if (r === null || g === null || b === null || a === null) return null;
    return { r, g, b, a };
  }

  if (fnName === "hsl" || fnName === "hsla") {
    const args = splitFunctionalArgs(body);
    if (!args) return null;
    const h = parseHueDegrees(args.channels[0] ?? "");
    const s = parsePercentage01(args.channels[1] ?? "");
    const l = parsePercentage01(args.channels[2] ?? "");
    const a = parseAlphaToken(args.alpha);
    if (h === null || s === null || l === null || a === null) return null;
    const rgb = hslToRgb(h, s, l);
    return { ...rgb, a };
  }

  if (fnName === "oklch") {
    if (body.includes(",")) return null;
    const args = splitFunctionalArgs(body);
    if (!args) return null;
    const lRaw = args.channels[0] ?? "";
    const cRaw = args.channels[1] ?? "";
    const hRaw = args.channels[2] ?? "";
    const lNum = lRaw.endsWith("%") ? lRaw.slice(0, -1) : lRaw;
    const cNum = cRaw.endsWith("%") ? cRaw.slice(0, -1) : cRaw;
    if (!NUMBER_RE.test(lNum) || !NUMBER_RE.test(cNum)) return null;
    const l = lRaw.endsWith("%") ? Number.parseFloat(lNum) / 100 : Number.parseFloat(lNum);
    const c = cRaw.endsWith("%") ? Number.parseFloat(cNum) * 0.004 : Number.parseFloat(cNum);
    const hDeg = parseHueDegrees(hRaw);
    const a = parseAlphaToken(args.alpha);
    if (!Number.isFinite(l) || !Number.isFinite(c) || c < 0 || hDeg === null || a === null) {
      return null;
    }
    const hRad = (hDeg * Math.PI) / 180;
    const labA = c * Math.cos(hRad);
    const labB = c * Math.sin(hRad);
    const l_ = l + 0.3963377774 * labA + 0.2158037573 * labB;
    const m_ = l - 0.1055613458 * labA - 0.0638541728 * labB;
    const s_ = l - 0.0894841775 * labA - 1.291485548 * labB;
    const l3 = l_ * l_ * l_;
    const m3 = m_ * m_ * m_;
    const s3 = s_ * s_ * s_;
    const toSrgb = (lin: number): number => {
      const clamped = clamp01(lin);
      return clamped <= 0.0031308 ? 12.92 * clamped : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
    };
    return {
      r: toSrgb(4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3),
      g: toSrgb(-1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3),
      b: toSrgb(-0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3),
      a,
    };
  }

  return null;
}

export function isSafeCssColor(raw: string): boolean {
  const value = raw.trim();
  if (value.length === 0 || value.length > 64) return false;
  if (/[;{}<>\\"']/.test(value)) return false;
  const lower = value.toLowerCase();
  if (lower.includes("url(") || lower.includes("expression(")) return false;
  return parseColorToRgba(value) !== null;
}

function compositeOver(foreground: RgbaTuple, background: RgbTuple): RgbTuple {
  const a = clamp01(foreground.a);
  if (a >= 1) return { r: foreground.r, g: foreground.g, b: foreground.b };
  const inv = 1 - a;
  return {
    r: foreground.r * a + background.r * inv,
    g: foreground.g * a + background.g * inv,
    b: foreground.b * a + background.b * inv,
  };
}

function relativeLuminance(rgb: RgbTuple): number {
  const lin = (c: number) => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
  return 0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b);
}

function contrastRatio(a: RgbTuple, b: RgbTuple): number {
  const l1 = relativeLuminance(a);
  const l2 = relativeLuminance(b);
  const hi = Math.max(l1, l2);
  const lo = Math.min(l1, l2);
  return (hi + 0.05) / (lo + 0.05);
}

/** Computes worst-case WCAG contrast ratio between canvas and text, compositing alpha accurately. */
export function computeCompositedContrast(canvas: RgbaTuple, text: RgbaTuple): number {
  if (canvas.a >= 1) {
    const effectiveText = compositeOver(text, canvas);
    return contrastRatio(canvas, effectiveText);
  }
  const overLightCanvas = compositeOver(canvas, LIGHT_BACKDROP_RGB);
  const overDarkCanvas = compositeOver(canvas, DARK_BACKDROP_RGB);
  const ratioLight = contrastRatio(overLightCanvas, compositeOver(text, overLightCanvas));
  const ratioDark = contrastRatio(overDarkCanvas, compositeOver(text, overDarkCanvas));
  return Math.min(ratioLight, ratioDark);
}

function slugifyThemeId(raw: string): string {
  const cleaned = raw
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return cleaned.length > 0 ? `custom-${cleaned}` : `custom-theme-${Date.now().toString(36)}`;
}

function inferAppearance(rawType: unknown, canvasColor: string | undefined): ThemeAppearance {
  if (rawType === "light" || rawType === "dark") return rawType;
  if (typeof rawType === "string") {
    const lower = rawType.toLowerCase();
    if (lower.includes("light")) return "light";
    if (lower.includes("dark")) return "dark";
  }
  if (canvasColor) {
    const rgba = parseColorToRgba(canvasColor);
    if (rgba) {
      const composited = compositeOver(rgba, DARK_BACKDROP_RGB);
      return relativeLuminance(composited) >= 0.35 ? "light" : "dark";
    }
  }
  return "dark";
}

function stripJsonComments(raw: string): string {
  let out = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw.charAt(i);
    const next = raw.charAt(i + 1);
    if (inString) {
      out += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < raw.length && raw.charAt(i) !== "\n") i++;
      out += "\n";
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < raw.length && !(raw.charAt(i) === "*" && raw.charAt(i + 1) === "/")) i++;
      i++;
      continue;
    }
    out += ch;
  }
  // Remove trailing commas before `}` or `]`.
  return out.replace(/,\s*([}\]])/g, "$1");
}

export type ThemeSource =
  | { readonly ok: true; readonly definition: ThemeDefinition; readonly unnamed: boolean }
  | ThemeImportResult;

/** Reads one theme file: VS Code and GOAT 1 files as a GOAT 1 definition, GOAT 2 role JSON as a palette. */
export function readThemeSource(raw: string, fallbackName?: string): ThemeSource {
  if (raw.length > THEME_IMPORT_MAX_BYTES) {
    return {
      ok: false,
      errorCode: "too_large",
      detail: `File exceeds ${THEME_IMPORT_MAX_BYTES} bytes.`,
    };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(stripJsonComments(raw));
  } catch (error) {
    return {
      ok: false,
      errorCode: "invalid_json",
      detail: error instanceof Error ? error.message : "Invalid JSON syntax.",
    };
  }
  if (!isRecord(parsed)) {
    return {
      ok: false,
      errorCode: "invalid_json",
      detail: "Theme JSON root must be an object.",
    };
  }

  // VS Code color themes and GOAT 1 theme files go through GOAT 1's converter (vscodeThemeImport.ts @916b5ccc1b2).
  if (isVsCodeThemeFile(parsed) || parsed["version"] === THEME_FILE_VERSION) {
    // Many VS Code theme files carry no name; GOAT 1 then calls every one "VS Code theme" (vscodeThemeImport.ts:171-179),
    // so a file is named after its file name instead (GOAT 1 does that only on a batch collision).
    const named = [parsed["displayName"], parsed["name"]].some(
      (candidate) => typeof candidate === "string" && candidate.trim().length > 0,
    );
    const stem = fallbackName?.replace(/\.[^.]+$/, "").trim() ?? "";
    try {
      if (isVsCodeThemeFile(parsed) && !named && stem) {
        return { ok: true, definition: parseVsCodeThemeFile({ ...parsed, name: stem }), unnamed: false };
      }
      return {
        ok: true,
        definition: parseThemeImport(raw),
        unnamed: isVsCodeThemeFile(parsed) && !named,
      };
    } catch (error) {
      return {
        ok: false,
        errorCode: "unreadable_theme",
        detail: error instanceof Error ? error.message : String(error),
      };
    }
  }

  const rawColors = parsed["colors"];
  if (!isRecord(rawColors)) {
    return {
      ok: false,
      errorCode: "missing_colors",
      detail: 'Theme JSON must include a "colors" object.',
    };
  }

  const colorEntries = Object.entries(rawColors).filter(
    (entry): entry is [string, string] => typeof entry[1] === "string" && entry[1].trim().length > 0,
  );
  if (colorEntries.length === 0) {
    return {
      ok: false,
      errorCode: "missing_colors",
      detail: 'No valid color values were found in "colors".',
    };
  }

  const mapped: Record<string, string> = {};
  for (const [role, value] of colorEntries) {
    const trimmed = value.trim();
    if (!isSafeCssColor(trimmed)) {
      return {
        ok: false,
        errorCode: "invalid_color",
        detail: `${role}: ${trimmed}`,
      };
    }
    mapped[role] = trimmed;
  }
  if (!mapped["canvas"] || !mapped["text"]) {
    return {
      ok: false,
      errorCode: "missing_colors",
      detail: 'Native theme JSON must include at least "canvas" and "text" colors.',
    };
  }

  const canvasRgba = parseColorToRgba(mapped["canvas"]);
  const textRgba = parseColorToRgba(mapped["text"]);
  if (!canvasRgba || !textRgba) {
    return {
      ok: false,
      errorCode: "invalid_color",
      detail: !canvasRgba ? `canvas: ${mapped["canvas"]}` : `text: ${mapped["text"]}`,
    };
  }
  const ratio = computeCompositedContrast(canvasRgba, textRgba);
  if (ratio < MIN_IMPORT_CONTRAST) {
    return {
      ok: false,
      errorCode: "low_contrast",
      detail: `Canvas/text contrast ratio is ${ratio.toFixed(2)}:1 (minimum ${MIN_IMPORT_CONTRAST.toFixed(1)}:1).`,
    };
  }

  const appearance = inferAppearance(parsed["appearance"] ?? parsed["type"], mapped["canvas"]);
  const rawCss = parsed["css"];
  if (rawCss !== undefined && (typeof rawCss !== "string" || rawCss.length > THEME_CSS_MAX_LENGTH)) {
    return { ok: false, errorCode: "css_invalid", detail: "Theme CSS is invalid or too large." };
  }
  const css = readThemeCss(rawCss);
  const baseDefaults = appearance === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;
  const fullColors: Record<string, string> = { ...baseDefaults, ...mapped };

  const labelCandidate =
    (typeof parsed["label"] === "string" && parsed["label"].trim()) ||
    (typeof parsed["name"] === "string" && parsed["name"].trim()) ||
    (fallbackName ? fallbackName.replace(/\.json$/i, "").trim() : "") ||
    "Imported Theme";
  const idCandidate =
    typeof parsed["id"] === "string" && parsed["id"].trim().length > 0
      ? slugifyThemeId(parsed["id"].trim())
      : slugifyThemeId(labelCandidate);

  return {
    ok: true,
    theme: {
      id: idCandidate,
      label: labelCandidate.slice(0, 80),
      appearance,
      colors: fullColors,
      ...(css ? { css } : {}),
      source: "native-json",
    },
  };
}

export function readStoredActivePaletteId(): string {
  if (typeof window === "undefined") return DEFAULT_THEME_PALETTE_ID;
  try {
    const raw = window.localStorage.getItem(ACTIVE_THEME_PALETTE_STORAGE_KEY);
    return raw && raw.trim().length > 0 ? raw.trim() : DEFAULT_THEME_PALETTE_ID;
  } catch {
    return DEFAULT_THEME_PALETTE_ID;
  }
}

export function writeStoredActivePaletteId(paletteId: string): boolean {
  if (typeof window === "undefined") return true;
  try {
    if (paletteId === DEFAULT_THEME_PALETTE_ID) {
      window.localStorage.removeItem(ACTIVE_THEME_PALETTE_STORAGE_KEY);
    } else {
      window.localStorage.setItem(ACTIVE_THEME_PALETTE_STORAGE_KEY, paletteId);
    }
    return true;
  } catch {
    return false;
  }
}

export function sanitizeThemeColorMap(
  rawColors: unknown,
): Readonly<Record<string, string>> | null {
  if (!isRecord(rawColors)) return null;
  const safeColors: Record<string, string> = {};
  for (const [key, value] of Object.entries(rawColors)) {
    if (typeof value !== "string" || !isSafeCssColor(value)) {
      return null;
    }
    safeColors[key] = value.trim();
  }
  return safeColors;
}

// A paired Light/Dark theme keeps both halves in the local cache, so it is whole on the next start before the host
// answers (or when it never does).
function readStoredThemeVariants(
  raw: unknown,
): Readonly<Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>>> | null {
  if (!isRecord(raw)) return null;
  const variants: Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>> = {};
  for (const mode of ["light", "dark"] as const) {
    const colors = sanitizeThemeColorMap(raw[mode]);
    if (colors) variants[mode] = colors;
  }
  return Object.keys(variants).length > 0 ? variants : null;
}

export function readStoredCustomThemes(): ReadonlyArray<ImportedThemePalette> {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(CUSTOM_THEMES_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const valid: ImportedThemePalette[] = [];
    for (const item of parsed) {
      if (!isRecord(item)) continue;
      const id = typeof item["id"] === "string" ? item["id"].trim() : "";
      const label = typeof item["label"] === "string" ? item["label"].trim() : "";
      const appearance =
        item["appearance"] === "light" ? "light" : item["appearance"] === "dark" ? "dark" : null;
      const safeColors = sanitizeThemeColorMap(item["colors"]);
      if (!id || !label || !appearance || !safeColors) continue;
      if (!safeColors["canvas"] || !safeColors["text"]) continue;
      const variants = readStoredThemeVariants(item["variants"]);
      const css = readThemeCss(item["css"]);
      valid.push({
        id,
        label,
        appearance,
        colors: safeColors,
        ...(variants ? { variants } : {}),
        ...(css ? { css } : {}),
        source:
          item["source"] === "native-json"
            ? "native-json"
            : item["source"] === "host-environment"
              ? "host-environment"
              : "editor-json",
      });
    }
    return valid;
  } catch {
    return [];
  }
}

export function writeStoredCustomThemes(themes: ReadonlyArray<ImportedThemePalette>): boolean {
  if (typeof window === "undefined") return true;
  try {
    if (themes.length === 0) {
      window.localStorage.removeItem(CUSTOM_THEMES_STORAGE_KEY);
    } else {
      window.localStorage.setItem(CUSTOM_THEMES_STORAGE_KEY, JSON.stringify(themes));
    }
    return true;
  } catch {
    return false;
  }
}

export function getThemeSwatchColors(
  theme: ThemeDefinition | ImportedThemePalette,
  appearance: ThemeAppearance,
): ThemeSwatchColors {
  let colors: Readonly<Record<string, string>> = theme.colors;
  if ("sidebarArtwork" in theme || BUILT_IN_THEMES.some((builtIn) => builtIn.id === theme.id)) {
    const builtIn = BUILT_IN_THEMES.find((item) => item.id === theme.id);
    if (builtIn) {
      colors = getThemeColorsForAppearance(builtIn, appearance) ?? builtIn.colors;
    }
  } else if (theme.variants?.[appearance]) {
    colors = theme.variants[appearance] ?? theme.colors;
  }
  const fallback = appearance === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;
  return {
    canvas: colors["canvas"] ?? fallback.canvas,
    sidebar: colors["sidebar"] ?? fallback.sidebar,
    accent: colors["accent"] ?? fallback.accent,
    text: colors["text"] ?? fallback.text,
  };
}

function resolvePaletteColors(
  paletteId: string,
  appearance: ThemeAppearance,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme?: ImportedThemePalette | null,
): Readonly<Record<string, string>> | null {
  if (paletteId === DEFAULT_THEME_PALETTE_ID) return null;
  const builtIn = BUILT_IN_THEMES.find((item) => item.id === paletteId);
  if (builtIn) {
    return getThemeColorsForAppearance(builtIn, appearance) ?? null;
  }
  const custom = customThemes.find((item) => item.id === paletteId);
  if (custom) {
    const customVariant = custom.variants?.[appearance];
    if (customVariant) return customVariant;
    return custom.appearance === appearance ? custom.colors : null;
  }
  if (environmentTheme && environmentTheme.id === paletteId) {
    const environmentVariant = environmentTheme.variants?.[appearance];
    if (environmentVariant) return environmentVariant;
    return environmentTheme.appearance === appearance ? environmentTheme.colors : null;
  }
  return null;
}

/** A theme record's CSS when it is a non-empty string within GOAT 1's limit; the sanitizer checks the rest. */
export function readThemeCss(raw: unknown): string | undefined {
  return typeof raw === "string" && raw.trim().length > 0 && raw.length <= THEME_CSS_MAX_LENGTH ? raw : undefined;
}

function resolvePaletteCss(
  paletteId: string,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme?: ImportedThemePalette | null,
): string | undefined {
  // Same precedence as resolvePaletteColors: a built-in id always shows the built-in theme, which has no CSS.
  if (paletteId === DEFAULT_THEME_PALETTE_ID || BUILT_IN_THEMES.some((item) => item.id === paletteId)) return undefined;
  const custom = customThemes.find((item) => item.id === paletteId);
  if (custom) return custom.css;
  return environmentTheme?.id === paletteId ? environmentTheme.css : undefined;
}

/** Applies (or clears) the selected palette CSS custom properties (both [data-v1] and --goat2-* shell chrome) on documentElement. */
export function applyThemePaletteToDom(
  requestedPaletteId: string,
  appearance: ThemeAppearance,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme?: ImportedThemePalette | null,
): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (!root) return;
  // Appearance safe mode paints the default look: no palette, no theme CSS.
  const paletteId = isSafeAppearance() ? DEFAULT_THEME_PALETTE_ID : requestedPaletteId;

  // Always clear previously applied tokens first so switching palettes never leaves stale overrides behind.
  for (const prop of APPLIED_CSS_PROPERTIES) {
    root.style.removeProperty(prop);
  }

  const colors = resolvePaletteColors(paletteId, appearance, customThemes, environmentTheme);
  // The theme's own CSS shows with its colors, and goes with them (GOAT 1 useTheme.ts:426-428).
  syncThemeCss(colors ? resolvePaletteCss(paletteId, customThemes, environmentTheme) : undefined);
  if (!colors) {
    root.removeAttribute("data-theme-palette");
    syncPaletteScope([]);
    return;
  }

  root.setAttribute("data-theme-palette", paletteId);
  // Every applied token, also written once for the [data-v1] boundaries below (appearancePaletteScope.ts).
  const scoped: Array<readonly [string, string]> = [];
  const setIf = (prop: string, value: string | undefined) => {
    if (value && isSafeCssColor(value)) {
      root.style.setProperty(prop, value);
      scoped.push([prop, value]);
    }
  };

  const canvas = colors["canvas"];
  const surface = colors["surface"] ?? canvas;
  const surfaceRaised = colors["surfaceRaised"] ?? colors["muted"] ?? surface;
  const surfaceOverlay = colors["surfaceOverlay"] ?? surface;
  const text = colors["text"];
  const textMuted = colors["mutedForeground"] ?? colors["textMuted"];
  const accent = colors["accent"];
  const accentForeground = colors["accentForeground"];
  const secondary = colors["secondary"] ?? surfaceRaised;
  const secondaryForeground = colors["secondaryForeground"] ?? text;
  const muted = colors["muted"] ?? surfaceRaised;
  const accentSurface = colors["accentSurface"] ?? secondary;
  const accentSurfaceForeground = colors["accentSurfaceForeground"] ?? text;
  const border = colors["border"];
  const input = colors["input"] ?? border;
  const focus = colors["focus"] ?? accent;
  const sidebar = colors["sidebar"] ?? canvas;
  const sidebarForeground = colors["sidebarForeground"] ?? text;
  const sidebarBorder = colors["sidebarBorder"] ?? border;
  const sidebarMuted = colors["sidebarControlSurface"] ?? muted ?? sidebar;
  const rowSelected = colors["sidebarRowSelected"] ?? accentSurface ?? secondary;
  const messageBot = colors["messageSurface"] ?? surfaceRaised ?? muted;

  // Lifted [data-v1] semantic tokens
  setIf("--background", canvas);
  setIf("--foreground", text);
  setIf("--card", surface);
  setIf("--card-foreground", text);
  setIf("--popover", surfaceOverlay);
  setIf("--popover-foreground", text);
  setIf("--primary", accent);
  setIf("--primary-foreground", accentForeground);
  setIf("--secondary", secondary);
  setIf("--secondary-foreground", secondaryForeground);
  setIf("--muted", muted);
  setIf("--muted-foreground", textMuted);
  setIf("--accent", accentSurface);
  setIf("--accent-foreground", accentSurfaceForeground);
  setIf("--border", border);
  setIf("--input", input);
  setIf("--ring", focus);
  setIf("--sidebar", sidebar);
  setIf("--sidebar-foreground", sidebarForeground);
  setIf("--sidebar-border", sidebarBorder);

  // GOAT 2 shell chrome variables (apps/web/src/app.css)
  setIf("--goat2-bg", appearance === "dark" ? sidebar : canvas);
  setIf("--goat2-canvas", canvas);
  setIf("--goat2-surface", surface);
  setIf("--goat2-surface-subtle", surfaceRaised);
  setIf("--goat2-surface-muted", muted);
  setIf("--goat2-popover", surfaceOverlay);
  setIf("--goat2-composer", surface);
  setIf("--goat2-rail", colors["chrome"] ?? sidebar);
  setIf("--goat2-sidebar", sidebar);
  setIf("--goat2-sidebar-muted", sidebarMuted);
  setIf("--goat2-input-bg", colors["input"] ?? surfaceRaised);
  setIf("--goat2-row-selected", rowSelected);
  setIf("--goat2-popover-selected", rowSelected);
  setIf("--goat2-selected-strong", rowSelected);
  setIf("--goat2-seg-track", muted);
  setIf("--goat2-seg-active", surface);
  setIf("--goat2-ink", text);
  setIf("--goat2-ink-soft", text);
  setIf("--goat2-ink-body", text);
  setIf("--goat2-ink-secondary", secondaryForeground);
  setIf("--goat2-muted", textMuted);
  setIf("--goat2-muted-soft", textMuted);
  setIf("--goat2-faint", textMuted);
  setIf("--goat2-border", border);
  setIf("--goat2-border-soft", border);
  setIf("--goat2-border-strong", sidebarBorder);
  setIf("--goat2-input-border", border);
  setIf("--goat2-line", border);
  setIf("--goat2-card-border", border);
  setIf("--goat2-accent-blue", accent);
  setIf("--goat2-focus-ring", focus);
  setIf("--goat2-primary-ink", accentForeground);
  setIf("--goat2-message-bot", messageBot);
  setIf("--goat2-message-user", accent);
  setIf("--goat2-message-user-ink", accentForeground);
  setIf("--goat2-analysis-bg", canvas);

  // Legacy palette mirror tokens
  setIf("--goat2-palette-canvas", canvas);
  setIf("--goat2-palette-surface", surface);
  setIf("--goat2-palette-text", text);
  setIf("--goat2-palette-accent", accent);
  setIf("--goat2-palette-sidebar", sidebar);

  for (const [prop, value] of semanticShellTokens(colors)) setIf(prop, value);
  syncPaletteScope(scoped);
}

/** Reads persisted active palette + imported themes and applies them to documentElement (or clears if default). */
export function applyStoredThemePalette(
  resolvedAppearance: ThemeAppearance,
  environmentTheme?: ImportedThemePalette | null,
): void {
  const paletteId = readStoredActivePaletteId();
  const customThemes = readStoredCustomThemes();
  applyThemePaletteToDom(paletteId, resolvedAppearance, customThemes, environmentTheme);
}

export function __resetThemePaletteForTests(): void {
  __resetThemeCssForTests();
  if (typeof document !== "undefined" && document.documentElement) {
    const root = document.documentElement;
    root.removeAttribute("data-theme-palette");
    for (const prop of APPLIED_CSS_PROPERTIES) {
      root.style.removeProperty(prop);
    }
    syncPaletteScope([]);
  }
}
