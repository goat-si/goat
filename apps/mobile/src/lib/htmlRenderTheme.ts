import {
  HTML_RENDER_DEFAULT_FONTS,
  htmlRenderTheme,
  type HtmlRenderTheme,
} from "@goat2/shared/htmlRender";
import * as ReactNative from "react-native";

import {
  DEFAULT_MOBILE_THEME_ID,
  getMobileThemeColors,
  nativeColors,
  type MobileThemeAppearance,
  type MobileThemeId,
  type MobileThemeVariables,
} from "./mobileTheme";

export const MOBILE_FONT_SCALE_MIN = 0.85;
export const MOBILE_FONT_SCALE_MAX = 1.35;

export interface MobileSafeAreaInsets {
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly left: number;
}

const ZERO_SAFE_AREA_INSETS: MobileSafeAreaInsets = {
  top: 0,
  right: 0,
  bottom: 0,
  left: 0,
};

export interface MobileHtmlRenderTheme extends HtmlRenderTheme {
  readonly mode: MobileThemeAppearance;
  readonly highContrast: boolean;
  readonly reducedMotion: boolean;
  readonly fontScale: number;
  readonly safeAreaInsets: MobileSafeAreaInsets;
}

export interface GoatVizThemePayload {
  readonly type: "goat/theme";
  readonly mode: MobileThemeAppearance;
  readonly highContrast: boolean;
  readonly reducedMotion: boolean;
  readonly fontScale: number;
  readonly safeAreaInsets: MobileSafeAreaInsets;
  readonly tokens: Readonly<Record<string, string>>;
}

export function clampMobileFontScale(scale: number): number {
  if (!Number.isFinite(scale) || scale <= 0) return 1;
  return Math.min(MOBILE_FONT_SCALE_MAX, Math.max(MOBILE_FONT_SCALE_MIN, scale));
}

export function readMobileFontScale(): number {
  let raw = 1;
  try {
    const pixelRatio = ReactNative.PixelRatio;
    if (typeof pixelRatio?.getFontScale === "function") {
      raw = pixelRatio.getFontScale();
    }
  } catch {
    raw = 1;
  }
  return clampMobileFontScale(raw);
}

function normalizeInset(value: number | undefined): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? Math.round(value)
    : 0;
}

function normalizeSafeAreaInsets(
  insets?: Partial<MobileSafeAreaInsets> | null,
): MobileSafeAreaInsets {
  if (!insets) return ZERO_SAFE_AREA_INSETS;
  return {
    top: normalizeInset(insets.top),
    right: normalizeInset(insets.right),
    bottom: normalizeInset(insets.bottom),
    left: normalizeInset(insets.left),
  };
}

/** WebViews cannot load bundled app fonts; use system stacks and sync dynamic font & safe-area tokens. */
export function mobileHtmlRenderTheme(input: {
  readonly themeId: MobileThemeId;
  readonly appearance: MobileThemeAppearance;
  readonly variables: MobileThemeVariables;
  readonly systemColors: boolean;
  readonly platform: string;
  readonly fontScale?: number | undefined;
  readonly highContrast?: boolean | undefined;
  readonly reducedMotion?: boolean | undefined;
  readonly safeAreaInsets?: Partial<MobileSafeAreaInsets> | null | undefined;
}): MobileHtmlRenderTheme {
  const { variables: v } = input;
  const palette = getMobileThemeColors(
    input.themeId === "material-you" ? DEFAULT_MOBILE_THEME_ID : input.themeId,
    input.appearance,
  );
  const colors = nativeColors(
    input.systemColors
      ? {
          ...palette,
          text: v["--color-foreground"],
          textMuted: v["--color-foreground-secondary"],
          muted: v["--color-subtle"],
          mutedForeground: v["--color-foreground-muted"],
          surface: v["--color-card"],
          surfaceRaised: v["--color-card-alt"],
          surfaceOverlay: v["--color-card-alt"],
          border: v["--color-border"],
          input: v["--color-input-border"],
          focus: v["--color-focus"],
          accent: v["--color-primary"],
          accentForeground: v["--color-primary-foreground"],
          accentSurface: v["--color-inline-skill-background"],
          accentSurfaceForeground: v["--color-inline-skill-foreground"],
          messageAction: v["--color-primary"],
          messageActionForeground: v["--color-primary-foreground"],
          secondary: v["--color-secondary"],
          secondaryForeground: v["--color-secondary-foreground"],
          errorSurface: v["--color-danger"],
          errorForeground: v["--color-danger-foreground"],
          codeBackground: v["--color-md-code-bg"],
          codeForeground: v["--color-md-code-text"],
        }
      : palette,
  );
  const canvas = v[input.platform === "android" ? "--color-thread-canvas" : "--color-screen"];
  const base = htmlRenderTheme({ ...colors, canvas }, input.appearance, HTML_RENDER_DEFAULT_FONTS);
  const fontScale =
    input.fontScale !== undefined ? clampMobileFontScale(input.fontScale) : readMobileFontScale();
  const highContrast = input.highContrast === true;
  const reducedMotion = input.reducedMotion === true;
  const safeAreaInsets = normalizeSafeAreaInsets(input.safeAreaInsets);

  return {
    appearance: base.appearance,
    mode: base.appearance,
    highContrast,
    reducedMotion,
    fontScale,
    safeAreaInsets,
    variables: {
      ...base.variables,
      "--goat-font-scale": String(fontScale),
      "--goat-safe-area-top": `${safeAreaInsets.top}px`,
      "--goat-safe-area-right": `${safeAreaInsets.right}px`,
      "--goat-safe-area-bottom": `${safeAreaInsets.bottom}px`,
      "--goat-safe-area-left": `${safeAreaInsets.left}px`,
    },
  };
}

export function createGoatVizThemePayload(
  theme: Partial<MobileHtmlRenderTheme> & { readonly variables: Readonly<Record<string, string>> },
): GoatVizThemePayload {
  const mode: MobileThemeAppearance =
    theme.mode ?? theme.appearance ?? "dark";
  const fontScale =
    theme.fontScale !== undefined ? clampMobileFontScale(theme.fontScale) : 1;
  const safeAreaInsets = normalizeSafeAreaInsets(theme.safeAreaInsets);
  return {
    type: "goat/theme",
    mode,
    highContrast: theme.highContrast === true,
    reducedMotion: theme.reducedMotion === true,
    fontScale,
    safeAreaInsets,
    tokens: theme.variables,
  };
}

function serializeForInjectedScript(value: unknown): string {
  return JSON.stringify(value)
    .replace(/</g, "\\u003c")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

/**
 * Generates a reload-free `injectJavaScript` snippet that updates theme tokens,
 * dynamic font scale, safe-area insets, high-contrast, and reduced-motion flags
 * inside both live streaming widgets (`__goatVizApplyTheme`) and asset-backed HTML renders.
 */
export function buildGoatVizThemeInjectScript(
  theme: Partial<MobileHtmlRenderTheme> & { readonly variables: Readonly<Record<string, string>> },
): string {
  const payload = createGoatVizThemePayload(theme);
  const encodedPayload = serializeForInjectedScript(payload);
  const hostContextMessage = serializeForInjectedScript({
    jsonrpc: "2.0",
    method: "ui/notifications/host-context-changed",
    params: {
      theme: payload.mode,
      styles: { variables: payload.tokens },
    },
  });
  return `(function(){var p=${encodedPayload};if(typeof window.__goatVizApplyTheme==="function"){window.__goatVizApplyTheme(p);}else if(typeof window.__goatVizTheme==="function"){window.__goatVizTheme(p);}else{window.postMessage(p,"*");window.postMessage(${hostContextMessage},"*");}})();true;`;
}
