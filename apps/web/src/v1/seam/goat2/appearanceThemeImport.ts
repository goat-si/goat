// Helper for Appearance settings: built-in palette selection, editor/native theme JSON import,
// localStorage persistence, basic WCAG contrast checks, and live CSS custom property syncing.
import {
  BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
  getThemeColorsForAppearance,
  type ThemeAppearance,
  type ThemeDefinition,
} from "../../packages/shared/src/themePalettes";

export const ACTIVE_THEME_PALETTE_STORAGE_KEY = "goat2:theme-palette";
export const CUSTOM_THEMES_STORAGE_KEY = "goat2:custom-themes";
export const DEFAULT_THEME_PALETTE_ID = "default";
export const THEME_IMPORT_MAX_BYTES = 200_000;

export const MIN_IMPORT_CONTRAST = 4.5;

export interface ImportedThemePalette {
  readonly id: string;
  readonly label: string;
  readonly appearance: ThemeAppearance;
  readonly colors: Readonly<Record<string, string>>;
  readonly variants?: Readonly<Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>>>;
  readonly source: "editor-json" | "native-json";
}

export type ThemeImportErrorCode =
  | "too_large"
  | "invalid_json"
  | "missing_colors"
  | "invalid_color"
  | "low_contrast";

export type ThemeImportResult =
  | { readonly ok: true; readonly theme: ImportedThemePalette }
  | { readonly ok: false; readonly errorCode: ThemeImportErrorCode; readonly detail: string };

export interface ThemeSwatchColors {
  readonly canvas: string;
  readonly sidebar: string;
  readonly accent: string;
  readonly text: string;
}

const APPLIED_CSS_PROPERTIES: ReadonlyArray<string> = [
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
  "--goat2-palette-canvas",
  "--goat2-palette-surface",
  "--goat2-palette-text",
  "--goat2-palette-accent",
  "--goat2-palette-sidebar",
];

const EDITOR_TOKEN_MAP: ReadonlyArray<readonly [string, ReadonlyArray<string>]> = [
  ["canvas", ["editor.background"]],
  ["surface", ["editorWidget.background", "sideBar.background", "editor.background"]],
  ["text", ["editor.foreground", "foreground"]],
  ["textMuted", ["descriptionForeground", "editorLineNumber.foreground"]],
  ["sidebar", ["sideBar.background", "activityBar.background", "editor.background"]],
  ["sidebarForeground", ["sideBar.foreground", "editor.foreground", "foreground"]],
  ["sidebarBorder", ["sideBar.border", "panel.border", "contrastBorder"]],
  ["accent", ["button.background", "focusBorder", "textLink.foreground", "activityBarBadge.background"]],
  ["accentForeground", ["button.foreground", "activityBarBadge.foreground"]],
  ["focus", ["focusBorder", "button.background"]],
  ["input", ["input.background", "editorWidget.background"]],
  ["border", ["panel.border", "input.border", "sideBar.border", "contrastBorder"]],
  ["codeBackground", ["editor.background", "terminal.background"]],
  ["codeForeground", ["editor.foreground", "terminal.foreground"]],
  ["terminalBackground", ["terminal.background", "editor.background"]],
  ["terminalForeground", ["terminal.foreground", "editor.foreground"]],
  ["messageSurface", ["editorWidget.background", "list.hoverBackground", "sideBar.background"]],
  ["messageForeground", ["editor.foreground", "foreground"]],
  ["errorForeground", ["errorForeground", "editorError.foreground"]],
];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const HEX_COLOR_RE = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
const FUNC_COLOR_RE = /^(?:rgba?|hsla?|oklch)\(\s*[0-9a-zA-Z.,%\s/+-]+\s*\)$/i;

export function isSafeCssColor(raw: string): boolean {
  const value = raw.trim();
  if (value.length === 0 || value.length > 64) return false;
  if (/[;{}<>\\"']/.test(value)) return false;
  const lower = value.toLowerCase();
  if (lower.includes("url(") || lower.includes("expression(")) return false;
  return HEX_COLOR_RE.test(value) || FUNC_COLOR_RE.test(value);
}

interface RgbTuple {
  readonly r: number;
  readonly g: number;
  readonly b: number;
}

function parseHexToRgb(hex: string): RgbTuple | null {
  const body = hex.slice(1);
  if (body.length === 3 || body.length === 4) {
    const r = Number.parseInt(body.charAt(0) + body.charAt(0), 16);
    const g = Number.parseInt(body.charAt(1) + body.charAt(1), 16);
    const b = Number.parseInt(body.charAt(2) + body.charAt(2), 16);
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b)) return null;
    return { r: r / 255, g: g / 255, b: b / 255 };
  }
  if (body.length === 6 || body.length === 8) {
    const r = Number.parseInt(body.slice(0, 2), 16);
    const g = Number.parseInt(body.slice(2, 4), 16);
    const b = Number.parseInt(body.slice(4, 6), 16);
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b)) return null;
    return { r: r / 255, g: g / 255, b: b / 255 };
  }
  return null;
}

function parseColorToRgb(raw: string): RgbTuple | null {
  const value = raw.trim();
  if (value.startsWith("#")) {
    return parseHexToRgb(value);
  }
  const rgbMatch = /^rgba?\(\s*([0-9.]+%?)\s*[,\s]\s*([0-9.]+%?)\s*[,\s]\s*([0-9.]+%?)/i.exec(value);
  if (rgbMatch) {
    const parseCh = (token: string | undefined): number | null => {
      if (!token) return null;
      if (token.endsWith("%")) {
        const n = Number.parseFloat(token.slice(0, -1));
        return Number.isFinite(n) ? Math.min(1, Math.max(0, n / 100)) : null;
      }
      const n = Number.parseFloat(token);
      return Number.isFinite(n) ? Math.min(1, Math.max(0, n / 255)) : null;
    };
    const r = parseCh(rgbMatch[1]);
    const g = parseCh(rgbMatch[2]);
    const b = parseCh(rgbMatch[3]);
    if (r !== null && g !== null && b !== null) return { r, g, b };
  }
  const oklchMatch = /^oklch\(\s*([0-9.]+%?)\s+([0-9.]+%?)\s+([0-9.]+)(?:deg)?/i.exec(value);
  if (oklchMatch) {
    const lRaw = oklchMatch[1] ?? "";
    const cRaw = oklchMatch[2] ?? "";
    const hRaw = oklchMatch[3] ?? "";
    const l = lRaw.endsWith("%") ? Number.parseFloat(lRaw) / 100 : Number.parseFloat(lRaw);
    const c = cRaw.endsWith("%") ? Number.parseFloat(cRaw) * 0.004 : Number.parseFloat(cRaw);
    const hRad = (Number.parseFloat(hRaw) * Math.PI) / 180;
    if (!Number.isFinite(l) || !Number.isFinite(c) || !Number.isFinite(hRad)) return null;
    const a = c * Math.cos(hRad);
    const b = c * Math.sin(hRad);
    const l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    const m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    const s_ = l - 0.0894841775 * a - 1.291485548 * b;
    const l3 = l_ * l_ * l_;
    const m3 = m_ * m_ * m_;
    const s3 = s_ * s_ * s_;
    const toSrgb = (lin: number): number => {
      const clamped = Math.min(1, Math.max(0, lin));
      return clamped <= 0.0031308 ? 12.92 * clamped : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
    };
    return {
      r: toSrgb(4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3),
      g: toSrgb(-1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3),
      b: toSrgb(-0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3),
    };
  }
  return null;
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
    const rgb = parseColorToRgb(canvasColor);
    if (rgb) {
      return relativeLuminance(rgb) >= 0.35 ? "light" : "dark";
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

/** Parses standard editor color-theme JSON or GOAT native theme JSON into an ImportedThemePalette. */
export function parseImportedThemeJson(raw: string, fallbackName?: string): ThemeImportResult {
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

  const isEditorFormat = colorEntries.some(([key]) => key.includes("."));
  const mapped: Record<string, string> = {};

  if (isEditorFormat) {
    const tokenLookup = new Map<string, string>(
      colorEntries.map(([key, value]) => [key, value.trim()]),
    );
    for (const [role, candidates] of EDITOR_TOKEN_MAP) {
      for (const candidate of candidates) {
        const match = tokenLookup.get(candidate);
        if (match !== undefined) {
          if (!isSafeCssColor(match)) {
            return {
              ok: false,
              errorCode: "invalid_color",
              detail: `${candidate}: ${match}`,
            };
          }
          mapped[role] = match;
          break;
        }
      }
    }
    if (!mapped["canvas"] || !mapped["text"]) {
      return {
        ok: false,
        errorCode: "missing_colors",
        detail: 'Editor theme JSON must include at least "editor.background" and "editor.foreground".',
      };
    }
  } else {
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
  }

  const canvasRgb = parseColorToRgb(mapped["canvas"]);
  const textRgb = parseColorToRgb(mapped["text"]);
  if (canvasRgb && textRgb) {
    const ratio = contrastRatio(canvasRgb, textRgb);
    if (ratio < MIN_IMPORT_CONTRAST) {
      return {
        ok: false,
        errorCode: "low_contrast",
        detail: `Canvas/text contrast ratio is ${ratio.toFixed(2)}:1 (minimum ${MIN_IMPORT_CONTRAST.toFixed(1)}:1).`,
      };
    }
  }

  const appearance = inferAppearance(parsed["appearance"] ?? parsed["type"], mapped["canvas"]);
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
      source: isEditorFormat ? "editor-json" : "native-json",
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
      const appearance = item["appearance"] === "light" ? "light" : item["appearance"] === "dark" ? "dark" : null;
      const colors = isRecord(item["colors"]) ? item["colors"] : null;
      if (!id || !label || !appearance || !colors) continue;
      const safeColors: Record<string, string> = {};
      let ok = true;
      for (const [k, v] of Object.entries(colors)) {
        if (typeof v !== "string" || !isSafeCssColor(v)) {
          ok = false;
          break;
        }
        safeColors[k] = v.trim();
      }
      if (!ok || !safeColors["canvas"] || !safeColors["text"]) continue;
      valid.push({
        id,
        label,
        appearance,
        colors: safeColors,
        source: item["source"] === "native-json" ? "native-json" : "editor-json",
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
): Readonly<Record<string, string>> | null {
  if (paletteId === DEFAULT_THEME_PALETTE_ID) return null;
  const builtIn = BUILT_IN_THEMES.find((item) => item.id === paletteId);
  if (builtIn) {
    return getThemeColorsForAppearance(builtIn, appearance) ?? builtIn.colors;
  }
  const custom = customThemes.find((item) => item.id === paletteId);
  if (custom) {
    return custom.variants?.[appearance] ?? custom.colors;
  }
  return null;
}

/** Applies (or clears) the selected palette CSS custom properties and data attribute on documentElement. */
export function applyThemePaletteToDom(
  paletteId: string,
  appearance: ThemeAppearance,
  customThemes: ReadonlyArray<ImportedThemePalette>,
): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (!root) return;

  const colors = resolvePaletteColors(paletteId, appearance, customThemes);
  if (!colors) {
    root.removeAttribute("data-theme-palette");
    for (const prop of APPLIED_CSS_PROPERTIES) {
      root.style.removeProperty(prop);
    }
    return;
  }

  root.setAttribute("data-theme-palette", paletteId);
  const setIf = (prop: string, value: string | undefined) => {
    if (value && isSafeCssColor(value)) {
      root.style.setProperty(prop, value);
    }
  };
  setIf("--background", colors["canvas"]);
  setIf("--foreground", colors["text"]);
  setIf("--card", colors["surface"] ?? colors["canvas"]);
  setIf("--card-foreground", colors["text"]);
  setIf("--popover", colors["surfaceOverlay"] ?? colors["surface"] ?? colors["canvas"]);
  setIf("--popover-foreground", colors["text"]);
  setIf("--primary", colors["accent"]);
  setIf("--primary-foreground", colors["accentForeground"]);
  setIf("--secondary", colors["secondary"] ?? colors["surfaceRaised"]);
  setIf("--secondary-foreground", colors["secondaryForeground"] ?? colors["text"]);
  setIf("--muted", colors["muted"] ?? colors["surfaceRaised"]);
  setIf("--muted-foreground", colors["mutedForeground"] ?? colors["textMuted"]);
  setIf("--accent", colors["accentSurface"] ?? colors["secondary"]);
  setIf("--accent-foreground", colors["accentSurfaceForeground"] ?? colors["text"]);
  setIf("--border", colors["border"]);
  setIf("--input", colors["input"] ?? colors["border"]);
  setIf("--ring", colors["focus"] ?? colors["accent"]);
  setIf("--sidebar", colors["sidebar"] ?? colors["canvas"]);
  setIf("--sidebar-foreground", colors["sidebarForeground"] ?? colors["text"]);
  setIf("--sidebar-border", colors["sidebarBorder"] ?? colors["border"]);
  setIf("--goat2-palette-canvas", colors["canvas"]);
  setIf("--goat2-palette-surface", colors["surface"] ?? colors["canvas"]);
  setIf("--goat2-palette-text", colors["text"]);
  setIf("--goat2-palette-accent", colors["accent"]);
  setIf("--goat2-palette-sidebar", colors["sidebar"] ?? colors["canvas"]);
}

/** Reads persisted active palette + imported themes and applies them to documentElement (or clears if default). */
export function applyStoredThemePalette(resolvedAppearance: ThemeAppearance): void {
  const paletteId = readStoredActivePaletteId();
  const customThemes = readStoredCustomThemes();
  applyThemePaletteToDom(paletteId, resolvedAppearance, customThemes);
}

export function __resetThemePaletteForTests(): void {
  if (typeof document !== "undefined" && document.documentElement) {
    const root = document.documentElement;
    root.removeAttribute("data-theme-palette");
    for (const prop of APPLIED_CSS_PROPERTIES) {
      root.style.removeProperty(prop);
    }
  }
}
