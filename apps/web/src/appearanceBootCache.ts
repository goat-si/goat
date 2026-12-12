// Boot cache for the appearance store (owner report 2026-12-12: Desktop and Web painted the default look for 1-2 s,
// then switched to the kept host environment theme once the host answered). Two localStorage entries:
// - goat2:environment-theme: the host's environment theme as last received, so a cold boot resolves a palette id that
//   points at it on its first frame. Only the theme record: never the review or history.
// - goat2:theme-boot: the shell colours of the selected palette for each appearance, which public/theme-boot.js paints
//   on <html> before the stylesheet and the app load. The appearance applier clears them on its first run.
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import {
  DEFAULT_THEME_PALETTE_ID,
  isSafeCssColor,
  parseStoredTheme,
  resolvePaletteColors,
  type ImportedThemePalette,
} from "./appearanceThemeImport.ts";
import { paletteDeclarations } from "./appearancePaletteTokens.ts";

export const ENVIRONMENT_THEME_STORAGE_KEY = "goat2:environment-theme";
export const THEME_BOOT_STORAGE_KEY = "goat2:theme-boot";

/**
 * The properties theme-boot.js may paint: what shows before the app's first render (the page background and the
 * shell's three surfaces with their ink). theme-boot.js keeps the same list; appearanceHostSync.bootCache.test.ts
 * checks that the two match and that the applier clears every one of them.
 */
export const THEME_BOOT_CSS_PROPERTIES: ReadonlyArray<string> = [
  "--goat2-bg",
  "--goat2-canvas",
  "--goat2-surface",
  "--goat2-sidebar",
  "--goat2-rail",
  "--goat2-ink",
  "--surface-shell",
  "--surface-sidebar",
  "--surface-well",
  "--fg-primary",
  "--background",
  "--foreground",
  "--sidebar",
  "--app-chrome-background",
];

const BOOT_PROPERTIES = new Set(THEME_BOOT_CSS_PROPERTIES);

export function readStoredEnvironmentTheme(): ImportedThemePalette | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(ENVIRONMENT_THEME_STORAGE_KEY);
    if (!raw) return null;
    const theme = parseStoredTheme(JSON.parse(raw));
    return theme ? { ...theme, source: "host-environment" } : null;
  } catch {
    return null;
  }
}

/** Stores (or, for null, forgets) the host environment theme. False when storage refused the write. */
export function writeStoredEnvironmentTheme(theme: ImportedThemePalette | null): boolean {
  if (typeof window === "undefined") return true;
  try {
    if (theme === null) window.localStorage.removeItem(ENVIRONMENT_THEME_STORAGE_KEY);
    else window.localStorage.setItem(ENVIRONMENT_THEME_STORAGE_KEY, JSON.stringify(theme));
    return true;
  } catch {
    return false;
  }
}

/** The boot colours of a palette for one appearance, or null when the palette paints nothing there. */
function bootHalf(
  paletteId: string,
  appearance: ThemeAppearance,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme: ImportedThemePalette | null,
): Record<string, string> | null {
  const colors = resolvePaletteColors(paletteId, appearance, customThemes, environmentTheme);
  if (!colors) return null;
  const half: Record<string, string> = {};
  for (const [prop, value] of paletteDeclarations(colors, appearance)) {
    if (BOOT_PROPERTIES.has(prop) && value && isSafeCssColor(value)) half[prop] = value.trim();
  }
  return Object.keys(half).length > 0 ? half : null;
}

/**
 * Rewrites goat2:theme-boot for the selected palette (removed for Default or a palette with no colours). Writes only
 * when the content changed. False when storage refused the write.
 */
export function writeThemeBootCache(
  paletteId: string,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme: ImportedThemePalette | null,
): boolean {
  if (typeof window === "undefined") return true;
  const light = paletteId === DEFAULT_THEME_PALETTE_ID ? null : bootHalf(paletteId, "light", customThemes, environmentTheme);
  const dark = paletteId === DEFAULT_THEME_PALETTE_ID ? null : bootHalf(paletteId, "dark", customThemes, environmentTheme);
  try {
    const storage = window.localStorage;
    if (!light && !dark) {
      storage.removeItem(THEME_BOOT_STORAGE_KEY);
      return true;
    }
    const next = JSON.stringify({ palette: paletteId, ...(light ? { light } : {}), ...(dark ? { dark } : {}) });
    if (storage.getItem(THEME_BOOT_STORAGE_KEY) !== next) storage.setItem(THEME_BOOT_STORAGE_KEY, next);
    return true;
  } catch {
    return false;
  }
}

