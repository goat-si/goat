// Seam (Part 12 Visualize): live theme bridge for rendered HTML visuals and iframes.
// Syncs light/dark mode, active built-in/custom/environment palette tokens, data-high-contrast,
// data-reduced-motion, and interface font scale/families reactively so mounted frames update via goat/theme.
import { useSyncExternalStore } from "react";
import { DEFAULT_APPEARANCE_CONTRAST } from "@goat2/contracts";
import {
  HTML_RENDER_DEFAULT_FONTS,
  htmlRenderTheme,
  type HtmlRenderFonts,
  type HtmlRenderTheme,
} from "@goat2/client/html-render";
import {
  getThemeColorsForAppearance,
  type ThemeAppearance,
  type ThemeColors,
} from "@goat2/client/theme-palettes";
import {
  BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
} from "../lib/themePaletteColors.ts";
import { useTheme } from "./useTheme";
import { useAppearancePaletteState } from "../appearanceHostSync.ts";
import {
  DEFAULT_THEME_PALETTE_ID,
  isSafeCssColor,
  type ImportedThemePalette,
} from "../appearanceThemeImport.ts";
import { useReducedMotion } from "./useAppearancePrefs.ts";
import { useClientSettings } from "./useSettings.ts";

interface DomAccessibilityFlags {
  readonly highContrast: boolean;
  readonly reducedMotion: boolean;
}

const DEFAULT_DOM_FLAGS: DomAccessibilityFlags = {
  highContrast: false,
  reducedMotion: false,
};

const domFlagListeners = new Set<() => void>();
let domObserver: MutationObserver | null = null;
let cachedDomFlags: DomAccessibilityFlags = DEFAULT_DOM_FLAGS;

function readDomFlags(): DomAccessibilityFlags {
  if (typeof document === "undefined" || !document.documentElement) {
    return DEFAULT_DOM_FLAGS;
  }
  const root = document.documentElement;
  const highContrast = root.getAttribute("data-high-contrast") === "true";
  const reducedMotionAttr = root.getAttribute("data-reduced-motion") === "true";
  let mediaReduced = false;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    try {
      mediaReduced = window.matchMedia("(prefers-reduced-motion: reduce)")?.matches === true;
    } catch {
      mediaReduced = false;
    }
  }
  const reducedMotion = reducedMotionAttr || mediaReduced;
  if (
    cachedDomFlags.highContrast === highContrast &&
    cachedDomFlags.reducedMotion === reducedMotion
  ) {
    return cachedDomFlags;
  }
  cachedDomFlags = { highContrast, reducedMotion };
  return cachedDomFlags;
}

function subscribeDomFlags(listener: () => void): () => void {
  domFlagListeners.add(listener);
  if (
    domObserver === null &&
    typeof MutationObserver !== "undefined" &&
    typeof document !== "undefined" &&
    document.documentElement
  ) {
    domObserver = new MutationObserver(() => {
      const prev = cachedDomFlags;
      const next = readDomFlags();
      if (prev !== next) {
        for (const fn of domFlagListeners) fn();
      }
    });
    domObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-high-contrast", "data-reduced-motion"],
    });
  }
  return () => {
    domFlagListeners.delete(listener);
    if (domFlagListeners.size === 0 && domObserver !== null) {
      domObserver.disconnect();
      domObserver = null;
    }
  };
}

function resolveActivePaletteOverrides(
  paletteId: string,
  appearance: ThemeAppearance,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme: ImportedThemePalette | null,
): Readonly<Record<string, string>> | null {
  if (!paletteId || paletteId === DEFAULT_THEME_PALETTE_ID) return null;
  const builtIn = BUILT_IN_THEMES.find((item) => item.id === paletteId);
  if (builtIn) {
    return getThemeColorsForAppearance(builtIn, appearance) ?? null;
  }
  const custom = customThemes.find((item) => item.id === paletteId);
  if (custom) {
    return custom.variants?.[appearance] ?? (custom.appearance === appearance ? custom.colors : null);
  }
  if (environmentTheme && environmentTheme.id === paletteId) {
    return (
      environmentTheme.variants?.[appearance] ??
      (environmentTheme.appearance === appearance ? environmentTheme.colors : null)
    );
  }
  return null;
}

function pickSafe(
  overrides: Readonly<Record<string, string>> | null,
  key: string,
  fallback: string,
): string {
  const value = overrides?.[key];
  return typeof value === "string" && isSafeCssColor(value) ? value : fallback;
}

function resolveEffectiveColors(
  appearance: ThemeAppearance,
  paletteId: string,
  customThemes: ReadonlyArray<ImportedThemePalette>,
  environmentTheme: ImportedThemePalette | null,
  highContrast: boolean,
): ThemeColors {
  const base = appearance === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;
  const overrides = resolveActivePaletteOverrides(
    paletteId,
    appearance,
    customThemes,
    environmentTheme,
  );
  const merged: ThemeColors = overrides
    ? {
        ...base,
        canvas: pickSafe(overrides, "canvas", base.canvas),
        surface: pickSafe(overrides, "surface", base.surface),
        surfaceRaised: pickSafe(overrides, "surfaceRaised", base.surfaceRaised),
        surfaceOverlay: pickSafe(overrides, "surfaceOverlay", base.surfaceOverlay),
        text: pickSafe(overrides, "text", base.text),
        muted: pickSafe(overrides, "muted", base.muted),
        mutedForeground: pickSafe(
          overrides,
          "mutedForeground",
          pickSafe(overrides, "textMuted", base.mutedForeground),
        ),
        secondary: pickSafe(overrides, "secondary", base.secondary),
        secondaryForeground: pickSafe(overrides, "secondaryForeground", base.secondaryForeground),
        border: pickSafe(overrides, "border", base.border),
        input: pickSafe(overrides, "input", base.input),
        focus: pickSafe(overrides, "focus", base.focus),
        accent: pickSafe(overrides, "accent", base.accent),
        accentForeground: pickSafe(overrides, "accentForeground", base.accentForeground),
        accentSurface: pickSafe(overrides, "accentSurface", base.accentSurface),
        accentSurfaceForeground: pickSafe(
          overrides,
          "accentSurfaceForeground",
          base.accentSurfaceForeground,
        ),
        codeBackground: pickSafe(overrides, "codeBackground", base.codeBackground),
        codeForeground: pickSafe(overrides, "codeForeground", base.codeForeground),
      }
    : base;

  if (!highContrast) return merged;
  // Matches apps/web/src/app.css html[data-high-contrast="true"] overrides.
  return appearance === "dark"
    ? {
        ...merged,
        text: "#FFFFFF",
        mutedForeground: "#D6D6D6",
        border: "rgb(255 255 255 / 26%)",
        input: "rgb(255 255 255 / 34%)",
      }
    : {
        ...merged,
        mutedForeground: "#2E2E2E",
        border: "#BDBDBD",
        input: "#8F8F8F",
      };
}

function resolveFonts(sans: string | undefined, code: string | undefined): HtmlRenderFonts {
  const cleanSans = sans?.replace(/[\u0000-\u001f\u007f;{}<>]/g, "").trim();
  const cleanCode = code?.replace(/[\u0000-\u001f\u007f;{}<>]/g, "").trim();
  return {
    sans: cleanSans ? `${cleanSans}, ${HTML_RENDER_DEFAULT_FONTS.sans}` : HTML_RENDER_DEFAULT_FONTS.sans,
    mono: cleanCode ? `${cleanCode}, ${HTML_RENDER_DEFAULT_FONTS.mono}` : HTML_RENDER_DEFAULT_FONTS.mono,
  };
}

interface CachedHtmlThemeEntry {
  readonly resolvedTheme: ThemeAppearance;
  readonly activePaletteId: string;
  readonly customThemes: ReadonlyArray<ImportedThemePalette>;
  readonly environmentTheme: ImportedThemePalette | null;
  readonly highContrast: boolean;
  readonly reducedMotion: boolean;
  readonly fontScale: number;
  readonly fontFamilySans: string | undefined;
  readonly fontFamilyCode: string | undefined;
  readonly result: HtmlRenderTheme;
}

let cachedHtmlThemeEntry: CachedHtmlThemeEntry | null = null;

// The one shared theme for every embed: equal inputs return the same object. Outside the hook because React Compiler
// does not compile a hook that writes a module variable.
function cachedHtmlRenderTheme(
  resolvedTheme: CachedHtmlThemeEntry["resolvedTheme"],
  activePaletteId: CachedHtmlThemeEntry["activePaletteId"],
  customThemes: CachedHtmlThemeEntry["customThemes"],
  environmentTheme: CachedHtmlThemeEntry["environmentTheme"],
  highContrast: boolean,
  reducedMotion: boolean,
  fontScale: number,
  fontFamilySans: CachedHtmlThemeEntry["fontFamilySans"],
  fontFamilyCode: CachedHtmlThemeEntry["fontFamilyCode"],
): HtmlRenderTheme {
  if (
    cachedHtmlThemeEntry !== null &&
    cachedHtmlThemeEntry.resolvedTheme === resolvedTheme &&
    cachedHtmlThemeEntry.activePaletteId === activePaletteId &&
    cachedHtmlThemeEntry.customThemes === customThemes &&
    cachedHtmlThemeEntry.environmentTheme === environmentTheme &&
    cachedHtmlThemeEntry.highContrast === highContrast &&
    cachedHtmlThemeEntry.reducedMotion === reducedMotion &&
    cachedHtmlThemeEntry.fontScale === fontScale &&
    cachedHtmlThemeEntry.fontFamilySans === fontFamilySans &&
    cachedHtmlThemeEntry.fontFamilyCode === fontFamilyCode
  ) {
    return cachedHtmlThemeEntry.result;
  }

  const colors = resolveEffectiveColors(
    resolvedTheme,
    activePaletteId,
    customThemes,
    environmentTheme,
    highContrast,
  );
  const fonts = resolveFonts(fontFamilySans, fontFamilyCode);
  const result = htmlRenderTheme(colors, resolvedTheme, fonts, {
    highContrast,
    reducedMotion,
    fontScale,
  });
  cachedHtmlThemeEntry = {
    resolvedTheme,
    activePaletteId,
    customThemes,
    environmentTheme,
    highContrast,
    reducedMotion,
    fontScale,
    fontFamilySans,
    fontFamilyCode,
    result,
  };
  return result;
}

export function useHtmlRenderTheme(): HtmlRenderTheme {
  const { resolvedTheme } = useTheme();
  const paletteState = useAppearancePaletteState();
  const settings = useClientSettings();
  const reducedMotionPref = useReducedMotion();
  const domFlags = useSyncExternalStore(subscribeDomFlags, readDomFlags, () => DEFAULT_DOM_FLAGS);

  const highContrast =
    domFlags.highContrast || settings.appearanceContrast > DEFAULT_APPEARANCE_CONTRAST;
  const reducedMotion = domFlags.reducedMotion || reducedMotionPref;
  const rawInterfaceSize = settings.fontSizeInterface;
  const fontScale =
    typeof rawInterfaceSize === "number" && Number.isFinite(rawInterfaceSize) && rawInterfaceSize > 0
      ? Math.min(1.35, Math.max(0.85, rawInterfaceSize / 14))
      : 1;

  const activePaletteId = paletteState.activePaletteId;
  const customThemes = paletteState.customThemes;
  const environmentTheme = paletteState.environmentTheme;
  const fontFamilySans = settings.fontFamilySans;
  const fontFamilyCode = settings.fontFamilyCode;

  return cachedHtmlRenderTheme(
    resolvedTheme,
    activePaletteId,
    customThemes,
    environmentTheme,
    highContrast,
    reducedMotion,
    fontScale,
    fontFamilySans,
    fontFamilyCode,
  );
}
