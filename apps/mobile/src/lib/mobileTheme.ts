import {
  deriveSemanticColors,
  normalizeThemeId,
  MOBILE_DEFAULT_THEME_ID,
  MOBILE_THEME_IDS as SHARED_MOBILE_THEME_IDS,
  type MobileThemeId as SharedMobileThemeId,
  type ThemeAppearance,
  type ThemeColors,
} from "@goat2/shared/themePalettes";
import type { ThemePreviewColors } from "@goat2/shared/themePreview";

import {
  getMobileBuiltInThemeColors,
  MOBILE_BUILT_IN_THEMES,
  MOBILE_GOAT_CHAT_THEME,
  MOBILE_GOAT_DARK_THEME_COLORS,
  MOBILE_GOAT_LIGHT_THEME_COLORS,
  MOBILE_STANDARD_THEME_PREVIEW_COLORS,
  VELVET_SPHERE_MATERIAL,
} from "./mobileThemePaletteColors.ts";

export {
  MOBILE_BUILT_IN_THEMES,
  MOBILE_GOAT_CHAT_THEME,
  MOBILE_GOAT_DARK_THEME_COLORS,
  MOBILE_GOAT_LIGHT_THEME_COLORS,
  VELVET_SPHERE_MATERIAL,
};

export const DEFAULT_MOBILE_THEME_ID = MOBILE_DEFAULT_THEME_ID;
export const MOBILE_THEME_IDS = [...SHARED_MOBILE_THEME_IDS, "material-you"] as const;
export type MobileThemeId = SharedMobileThemeId | "material-you";
export type MobileThemeAppearance = ThemeAppearance;
export type MobileThemeMode = MobileThemeAppearance | "system";
export type MobileThemeIds = Readonly<Record<MobileThemeAppearance, MobileThemeId>>;

export const MOBILE_THEME_OPTIONS: ReadonlyArray<{
  readonly id: MobileThemeId;
  readonly label: string;
}> = [
  { id: DEFAULT_MOBILE_THEME_ID, label: "GOAT" },
  { id: "material-you", label: "Material You" },
  ...MOBILE_BUILT_IN_THEMES.map((theme) => ({ id: theme.id as MobileThemeId, label: theme.label })),
];

export type MobileThemeVariable = keyof ReturnType<typeof createMobileThemeVariables>;
export type MobileThemeVariables = Readonly<Record<MobileThemeVariable, string>>;

export function normalizeMobileThemeId(value: unknown): MobileThemeId {
  value = typeof value === "string" ? normalizeThemeId(value) : value;
  return typeof value === "string" && (MOBILE_THEME_IDS as readonly string[]).includes(value)
    ? (value as MobileThemeId)
    : DEFAULT_MOBILE_THEME_ID;
}

export function normalizeMobileThemeMode(value: unknown): MobileThemeMode {
  return value === "light" || value === "dark" || value === "system" ? value : "system";
}

export function resolveMobileThemeIds(preferences: {
  readonly themeId?: unknown;
  readonly lightThemeId?: unknown;
  readonly darkThemeId?: unknown;
}): MobileThemeIds {
  const legacyThemeId = normalizeMobileThemeId(preferences.themeId);
  return {
    light:
      preferences.lightThemeId === undefined
        ? legacyThemeId
        : normalizeMobileThemeId(preferences.lightThemeId),
    dark:
      preferences.darkThemeId === undefined
        ? legacyThemeId
        : normalizeMobileThemeId(preferences.darkThemeId),
  };
}

export function createMobileThemeSelectionPatch(
  themeIds: MobileThemeIds,
  activeAppearance: MobileThemeAppearance,
  selectedAppearance: MobileThemeAppearance,
  value: MobileThemeId,
) {
  const nextThemeIds: MobileThemeIds = {
    light: selectedAppearance === "light" ? value : themeIds.light,
    dark: selectedAppearance === "dark" ? value : themeIds.dark,
  };
  return {
    lightThemeId: nextThemeIds.light,
    darkThemeId: nextThemeIds.dark,
    themeId: nextThemeIds[activeAppearance],
  };
}

export function createMobileThemePairPatch(value: MobileThemeId) {
  return {
    lightThemeId: value,
    darkThemeId: value,
    themeId: value,
  };
}

const OKLCH_PATTERN = /^oklch\(\s*([\d.]+)\s+([\d.]+)\s+(-?[\d.]+)(?:\s*\/\s*([\d.]+))?\s*\)$/;

function linearToSrgb(value: number): number {
  const converted = value <= 0.0031308 ? 12.92 * value : 1.055 * value ** (1 / 2.4) - 0.055;
  return Math.round(Math.min(1, Math.max(0, converted)) * 255);
}

function oklabToLinearSrgb(lightness: number, a: number, b: number) {
  const l = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (lightness - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ] as const;
}

function oklabToSrgb(lightness: number, a: number, b: number) {
  const [red, green, blue] = oklabToLinearSrgb(lightness, a, b);
  return [linearToSrgb(red), linearToSrgb(green), linearToSrgb(blue)] as const;
}

/** React Native does not accept OKLCH ColorValues, so palettes cross the app boundary as sRGB. */
export function themeColorToNativeColor(value: string): string {
  const match = OKLCH_PATTERN.exec(value);
  if (!match) return value;

  const lightness = Number(match[1]);
  const chroma = Number(match[2]);
  const hue = (Number(match[3]) * Math.PI) / 180;
  const alpha = match[4] === undefined ? 1 : Number(match[4]);
  const [red, green, blue] = oklabToSrgb(lightness, chroma * Math.cos(hue), chroma * Math.sin(hue));

  return alpha < 1
    ? `rgba(${red}, ${green}, ${blue}, ${Number(alpha.toFixed(4))})`
    : `#${[red, green, blue].map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
}

export function nativeColors(colors: ThemeColors): ThemeColors {
  return Object.fromEntries(
    Object.entries(colors).map(([role, color]) => [role, themeColorToNativeColor(color)]),
  ) as ThemeColors;
}

function withAlpha(color: string, alpha: number): string {
  const hex = color.startsWith("#") ? color.slice(1) : "";
  if (hex.length !== 6) return color;
  const [red, green, blue] = [0, 2, 4].map((offset) =>
    Number.parseInt(hex.slice(offset, offset + 2), 16),
  );
  return `rgba(${red}, ${green}, ${blue}, ${alpha})`;
}

function rgbChannels(color: string): readonly [number, number, number] | null {
  const match = /^#([\da-f]{2})([\da-f]{2})([\da-f]{2})(?:[\da-f]{2})?$/i.exec(color);
  if (!match) return null;
  const [, red = "0", green = "0", blue = "0"] = match;
  return [Number.parseInt(red, 16), Number.parseInt(green, 16), Number.parseInt(blue, 16)];
}

/** Native chips and opaque overlays require opaque hex; flatten translucent roles (#RGBA, #RRGGBBAA, rgba). */
export function flattenThemeColor(color: string, surface: string): string {
  const trimmed = color.trim();
  const shortAlphaHex = /^#([\da-f])([\da-f])([\da-f])([\da-f])$/i.exec(trimmed);
  if (shortAlphaHex) {
    const r = Number.parseInt(shortAlphaHex[1]! + shortAlphaHex[1]!, 16);
    const g = Number.parseInt(shortAlphaHex[2]! + shortAlphaHex[2]!, 16);
    const b = Number.parseInt(shortAlphaHex[3]! + shortAlphaHex[3]!, 16);
    const a = Number.parseInt(shortAlphaHex[4]! + shortAlphaHex[4]!, 16) / 255;
    return flattenThemeColor(`rgba(${r}, ${g}, ${b}, ${a})`, surface);
  }
  const alphaHex = /^#([\da-f]{6})([\da-f]{2})$/i.exec(trimmed);
  if (alphaHex) {
    const channels = rgbChannels(trimmed)!;
    return flattenThemeColor(
      `rgba(${channels[0]}, ${channels[1]}, ${channels[2]}, ${Number.parseInt(alphaHex[2]!, 16) / 255})`,
      surface,
    );
  }
  const match = /^rgba?\(\s*(\d+)[,\s]+(\d+)[,\s]+(\d+)(?:[,\s/]+([\d.]+))?\s*\)$/i.exec(trimmed);
  if (!match) return color;
  const alpha = match[4] === undefined ? 1 : Number(match[4]);
  const behind = rgbChannels(surface) ?? [0, 0, 0];
  const channels = [match[1], match[2], match[3]].map((channel, index) =>
    Math.max(0, Math.min(255, Math.round(Number(channel) * alpha + behind[index]! * (1 - alpha)))),
  );
  return `#${channels.map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
}

function srgbToLinear(channel: number): number {
  const value = channel / 255;
  return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function srgbToOklab(channels: readonly [number, number, number]) {
  const [red = 0, green = 0, blue = 0] = channels.map(srgbToLinear);
  const l = Math.cbrt(0.4122214708 * red + 0.5363325363 * green + 0.0514459929 * blue);
  const m = Math.cbrt(0.2119034982 * red + 0.6806995451 * green + 0.1073969566 * blue);
  const s = Math.cbrt(0.0883024619 * red + 0.2817188376 * green + 0.6299787005 * blue);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ] as const;
}

function relativeLuminance(channels: readonly [number, number, number]): number {
  const [red, green, blue] = channels.map(srgbToLinear);
  return 0.2126 * red! + 0.7152 * green! + 0.0722 * blue!;
}

export function isDarkThemeColor(color: string): boolean {
  const channels = rgbChannels(color);
  return channels !== null && relativeLuminance(channels) < 0.18;
}

function contrastRatio(
  first: readonly [number, number, number],
  second: readonly [number, number, number],
): number {
  const firstLuminance = relativeLuminance(first);
  const secondLuminance = relativeLuminance(second);
  return (
    (Math.max(firstLuminance, secondLuminance) + 0.05) /
    (Math.min(firstLuminance, secondLuminance) + 0.05)
  );
}

export function themeColorWithContrast(
  accent: string,
  surface: string | ReadonlyArray<string>,
  minimum = 4.5,
): string {
  const accentChannels = rgbChannels(accent);
  const surfaceChannels = (typeof surface === "string" ? [surface] : surface)
    .map(rgbChannels)
    .filter((channels) => channels !== null);
  const minimumContrast = (channels: readonly [number, number, number]) =>
    Math.min(...surfaceChannels.map((surface) => contrastRatio(channels, surface)));
  if (
    !accentChannels ||
    surfaceChannels.length === 0 ||
    minimumContrast(accentChannels) >= minimum
  ) {
    return accent;
  }

  const black = [0, 0, 0] as const;
  const white = [255, 255, 255] as const;
  const target = minimumContrast(black) >= minimumContrast(white) ? black : white;
  let readable: readonly [number, number, number] = target;
  let lowerAmount = 0;
  let upperAmount = 1;
  for (let index = 0; index < 12; index += 1) {
    const amount = (lowerAmount + upperAmount) / 2;
    const candidate: readonly [number, number, number] = [
      Math.round(accentChannels[0] + (target[0] - accentChannels[0]) * amount),
      Math.round(accentChannels[1] + (target[1] - accentChannels[1]) * amount),
      Math.round(accentChannels[2] + (target[2] - accentChannels[2]) * amount),
    ];
    if (minimumContrast(candidate) >= minimum) {
      readable = candidate;
      upperAmount = amount;
    } else {
      lowerAmount = amount;
    }
  }
  return `#${readable.map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
}

/**
 * Unlike `themeColorWithContrast`, which blends toward black or white and greys the color out,
 * this moves only OKLCH lightness and takes the most chroma sRGB allows at each step, so a vivid
 * accent stays vivid at the contrast it needs.
 */
export function themeAccentWithContrast(
  accent: string,
  surfaces: ReadonlyArray<string>,
  minimum = 4.5,
): string {
  const accentChannels = rgbChannels(accent);
  const surfaceChannels = surfaces.map(rgbChannels).filter((channels) => channels !== null);
  const minimumContrast = (channels: readonly [number, number, number]) =>
    Math.min(...surfaceChannels.map((surface) => contrastRatio(channels, surface)));
  if (
    !accentChannels ||
    surfaceChannels.length === 0 ||
    minimumContrast(accentChannels) >= minimum
  ) {
    return accent;
  }

  const [lightness, a, b] = srgbToOklab(accentChannels);
  const hue = Math.atan2(b, a);
  const inGamut = (channels: ReadonlyArray<number>) =>
    channels.every((channel) => channel >= -1e-4 && channel <= 1 + 1e-4);
  const mostVivid = (stepLightness: number) => {
    let chroma = 0;
    let lower = 0;
    let upper = Math.max(Math.hypot(a, b), 0.2);
    for (let index = 0; index < 20; index += 1) {
      const candidate = (lower + upper) / 2;
      if (
        inGamut(
          oklabToLinearSrgb(stepLightness, candidate * Math.cos(hue), candidate * Math.sin(hue)),
        )
      ) {
        chroma = candidate;
        lower = candidate;
      } else {
        upper = candidate;
      }
    }
    return oklabToSrgb(stepLightness, chroma * Math.cos(hue), chroma * Math.sin(hue));
  };

  const lighten = minimumContrast([255, 255, 255]) >= minimumContrast([0, 0, 0]);
  const step = lighten ? 0.002 : -0.002;
  for (let next = lightness; lighten ? next <= 1 : next >= 0; next += step) {
    const candidate = mostVivid(next);
    if (minimumContrast(candidate) >= minimum) {
      return `#${candidate.map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
    }
  }
  return lighten ? "#ffffff" : "#000000";
}

export function themeColorWithAlpha(color: string, alpha: number): string {
  const channels = rgbChannels(color);
  if (channels) {
    return `rgba(${channels[0]}, ${channels[1]}, ${channels[2]}, ${alpha})`;
  }
  const rgb = /^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)/.exec(color);
  return rgb ? `rgba(${rgb[1]}, ${rgb[2]}, ${rgb[3]}, ${alpha})` : color;
}

export function createMobileThemeVariables(
  colors: ThemeColors,
  appearance: MobileThemeAppearance,
  groupedCardColor = colors.surface,
  _prominentAction?: readonly [string, string],
) {
  const c = nativeColors(colors);
  const baseBackdrop = appearance === "dark" ? "#0b0b0d" : "#fbfcfd";
  const opaqueCanvas = flattenThemeColor(c.canvas, baseBackdrop);
  const opaqueChrome = flattenThemeColor(c.chrome, opaqueCanvas);
  const opaqueSurfaceRaised = flattenThemeColor(c.surfaceRaised, opaqueCanvas);
  const opaqueOverlay = flattenThemeColor(c.surfaceOverlay, opaqueCanvas);
  const semantic = deriveSemanticColors(colors, appearance);
  const prSurfaceAlpha = appearance === "dark" ? 0.16 : 0.12;
  const groupedCard = flattenThemeColor(themeColorToNativeColor(groupedCardColor), opaqueChrome);
  const textSurfaces = [
    opaqueCanvas,
    c.surface,
    opaqueSurfaceRaised,
    opaqueOverlay,
    opaqueChrome,
    c.sidebar,
    c.secondary,
    groupedCard,
  ];
  // FE-COLOR-RESTRAINT-01: Recessed Precision neutral ink primaries (DESIGN.md §2.2).
  const neutralPrimary = appearance === "dark" ? "#f1f2f5" : "#15171b";
  const neutralPrimaryForeground = appearance === "dark" ? "#15171b" : "#ffffff";
  const attention = themeColorWithContrast(
    appearance === "dark" ? "#fcd34d" : "#9a4708",
    textSurfaces,
  );
  const statusOnline = appearance === "dark" ? "#6ee7b7" : "#0f6d43";
  return {
    "--color-pr-open": semantic.prOpen,
    "--color-pr-open-surface": themeColorWithAlpha(semantic.prOpen, prSurfaceAlpha),
    "--color-pr-closed": semantic.prClosed,
    "--color-pr-closed-surface": themeColorWithAlpha(semantic.prClosed, prSurfaceAlpha),
    "--color-pr-merged": semantic.prMerged,
    "--color-pr-merged-surface": themeColorWithAlpha(semantic.prMerged, prSurfaceAlpha),
    "--color-composer-send": semantic.composerSend,
    "--color-composer-stop": semantic.composerStop,
    "--color-composer-stop-foreground": "#ffffff",
    "--color-goat-avatar": semantic.goatAvatar,
    "--color-goat-avatar-border": semantic.goatAvatarBorder,
    "--color-goat-avatar-foreground": semantic.goatAvatarForeground,
    // Bot chat bubbles (owner 2026-12-07, #4266, Grok reference): in dark each surface keeps a floor of contrast against
    // the canvas, so on a near-black or pure-black (OLED) canvas the person's pill, the bot's bubble and its 1px edge
    // still read as shapes (Grok: #3C3C3C pill 1.7:1, #1F1F1F bubble with a #272727 edge on #121212).
    "--color-goat-bot-message":
      appearance === "dark"
        ? themeColorWithContrast(semantic.goatBotMessage, c.canvas, 1.1)
        : semantic.goatBotMessage,
    "--color-goat-bot-message-border":
      appearance === "dark"
        ? themeColorWithContrast(semantic.goatAvatarBorder, c.canvas, 1.3)
        : semantic.goatAvatarBorder,
    "--color-goat-person-message":
      appearance === "dark"
        ? themeColorWithContrast(semantic.goatPersonMessage, c.canvas, 1.5)
        : semantic.goatPersonMessage,
    "--color-goat-person-message-foreground": semantic.goatPersonMessageForeground,
    "--color-screen": opaqueCanvas,
    "--color-sheet": opaqueChrome,
    "--color-sheet-solid": opaqueChrome,
    "--color-card": c.surface,
    "--color-grouped-card": groupedCard,
    "--color-card-alt": opaqueSurfaceRaised,
    "--color-popover": opaqueOverlay,
    "--color-card-translucent": withAlpha(c.surface, 0.8),
    "--color-thread-canvas": opaqueCanvas,
    "--color-thread-selected": c.sidebarRowActive,
    "--color-thread-selected-foreground": c.sidebarForeground,
    "--color-thread-selected-foreground-muted": themeColorWithContrast(
      c.sidebarMutedForeground,
      c.sidebarRowActive,
    ),
    "--color-thread-hover": c.sidebarRowHover,
    "--color-row-hover": c.toolbarControlHover,
    "--color-composer-panel": opaqueCanvas,
    "--color-composer-surface": opaqueSurfaceRaised,
    "--color-composer-border": themeColorWithAlpha(
      c.border,
      groupedCard === c.surface ? (appearance === "dark" ? 0.68 : 0.72) : 0.85,
    ),
    "--color-foreground": c.text,
    "--color-foreground-secondary": themeColorWithContrast(c.textMuted, textSurfaces),
    "--color-foreground-muted": themeColorWithContrast(c.mutedForeground, textSurfaces),
    "--color-foreground-tertiary": c.secondaryLabel,
    "--color-border": c.border,
    "--color-focus": c.focus,
    "--color-border-subtle": withAlpha(c.border, 0.7),
    "--color-separator": withAlpha(c.border, 0.55),
    "--color-subtle": c.muted,
    "--color-subtle-strong": c.secondary,
    "--color-inline-skill-background": c.accentSurface,
    "--color-inline-skill-border": withAlpha(c.accent, 0.42),
    "--color-inline-skill-foreground": c.accentSurfaceForeground,
    "--color-primary": neutralPrimary,
    "--color-prominent-action": neutralPrimary,
    "--color-prominent-action-foreground": neutralPrimaryForeground,
    "--color-primary-foreground": neutralPrimaryForeground,
    "--color-primary-text": themeColorWithContrast(neutralPrimary, textSurfaces),
    "--color-primary-shadow": "#000000",
    "--color-secondary": c.secondary,
    "--color-secondary-foreground": c.secondaryForeground,
    "--color-secondary-border": c.border,
    "--color-switch-active-track": neutralPrimary,
    "--color-switch-active-thumb": neutralPrimaryForeground,
    "--color-switch-inactive-track": c.secondary,
    "--color-switch-inactive-thumb": c.mutedForeground,
    "--color-attention": attention,
    "--color-attention-surface": themeColorWithAlpha(
      attention,
      appearance === "dark" ? 0.16 : 0.12,
    ),
    "--color-status-online": statusOnline,
    "--color-warning": c.warningSurface,
    "--color-warning-border": withAlpha(c.warning, 0.32),
    "--color-warning-foreground": c.warningForeground,
    "--color-danger": c.errorSurface,
    "--color-danger-border": withAlpha(c.error, 0.32),
    "--color-danger-foreground": c.errorForeground,
    "--color-update": c.updateSurface,
    "--color-update-foreground": c.updateForeground,
    "--color-input": c.surface,
    "--color-input-border": c.input,
    "--color-sidebar-search": c.sidebarControlSurface,
    "--color-placeholder": themeColorWithContrast(c.placeholder, textSurfaces),
    "--color-icon": c.text,
    "--color-icon-muted": c.iconMuted,
    "--color-icon-subtle": c.secondaryLabel,
    "--color-header": c.toolbar,
    "--color-header-foreground": c.toolbarForeground,
    "--color-header-border": c.toolbarBorder,
    "--color-glass-surface": withAlpha(opaqueOverlay, 0.74),
    "--color-glass-fallback": opaqueOverlay,
    "--color-glass-tint": withAlpha(opaqueOverlay, 0.22),
    "--color-status-bar": c.canvas,
    "--color-md-body": c.text,
    "--color-md-strong": c.text,
    "--color-md-link": themeColorWithContrast(c.accent, c.canvas),
    "--color-md-blockquote-border": c.border,
    "--color-md-blockquote-bg": c.muted,
    "--color-md-code-bg": c.codeBackground,
    "--color-md-code-text": c.codeForeground,
    "--color-md-user-code-bg": withAlpha(c.messageForeground, 0.18),
    "--color-md-user-code-text": c.messageForeground,
    "--color-md-user-fence-bg": withAlpha("#000000", appearance === "dark" ? 0.28 : 0.16),
    "--color-md-user-fence-text": c.messageForeground,
    "--color-md-hr": c.border,
    "--color-user-bubble": c.messageSurface,
    "--color-user-bubble-foreground": c.messageForeground,
    "--color-user-bubble-foreground-muted": withAlpha(c.messageForeground, 0.78),
    "--color-user-bubble-skill-foreground": themeColorWithContrast(c.accent, c.messageSurface),
    "--color-backdrop": withAlpha("#000000", appearance === "dark" ? 0.48 : 0.22),
    "--color-drawer": c.sidebar,
    "--color-drawer-foreground": c.sidebarForeground,
    "--color-drawer-foreground-muted": themeColorWithContrast(c.sidebarMutedForeground, [
      c.sidebar,
      c.sidebarRowHover,
    ]),
    "--color-drawer-border": c.sidebarBorder,
    "--color-drawer-shadow": withAlpha("#000000", appearance === "dark" ? 0.32 : 0.12),
    "--color-dot-separator": withAlpha(c.textMuted, 0.35),
    "--color-wordmark": c.text,
    "--color-chevron": withAlpha(c.textMuted, 0.42),
  };
}

export const MOBILE_THEME_VARIABLE_NAMES = Object.keys(
  createMobileThemeVariables(MOBILE_GOAT_CHAT_THEME.colors, "light"),
) as ReadonlyArray<MobileThemeVariable>;

export function getMobileThemeColors(
  themeId: SharedMobileThemeId,
  appearance: MobileThemeAppearance,
): ThemeColors {
  if (themeId === DEFAULT_MOBILE_THEME_ID) {
    return appearance === "dark"
      ? MOBILE_GOAT_DARK_THEME_COLORS
      : MOBILE_GOAT_LIGHT_THEME_COLORS;
  }
  const theme =
    MOBILE_BUILT_IN_THEMES.find((candidate) => candidate.id === themeId) ?? MOBILE_GOAT_CHAT_THEME;
  return getMobileBuiltInThemeColors(theme, appearance);
}

export function getMobileThemeVariables(
  themeId: SharedMobileThemeId,
  appearance: MobileThemeAppearance,
  overrides: Partial<MobileThemeVariables> | null = null,
): MobileThemeVariables {
  const colors = getMobileThemeColors(themeId, appearance);
  // 5-step Recessed Precision surface scale (DESIGN.md §2.1 & §10.2):
  // Light grouped cards lift onto surfaceRaised (#fdfdfe) above the #f1f2f4 chrome floor;
  // Dark grouped cards step onto surface (#24262c) above the #0b0b0d chrome floor.
  const groupedCard = appearance === "light" ? colors.surfaceRaised : colors.surface;
  const baseVariables = createMobileThemeVariables(
    colors,
    appearance,
    groupedCard,
    themeId === "goat-chat" && appearance === "dark"
      ? [colors.messageActionForeground, colors.messageAction]
      : themeId !== DEFAULT_MOBILE_THEME_ID && themeId !== "goat-chat"
        ? [colors.messageAction, colors.messageActionForeground]
        : undefined,
  );

  return overrides ? ({ ...baseVariables, ...overrides } as MobileThemeVariables) : baseVariables;
}

export function getMobileThemePreviewColors(
  themeId: MobileThemeId,
  appearance: MobileThemeAppearance,
): ThemePreviewColors {
  if (themeId === DEFAULT_MOBILE_THEME_ID || themeId === "material-you")
    return MOBILE_STANDARD_THEME_PREVIEW_COLORS[appearance];
  const theme =
    MOBILE_BUILT_IN_THEMES.find((candidate) => candidate.id === themeId) ?? MOBILE_GOAT_CHAT_THEME;
  const colors = getMobileBuiltInThemeColors(theme, appearance);
  return {
    canvas: themeColorToNativeColor(colors.canvas),
    accent: themeColorToNativeColor(colors.accent),
    messageAction: themeColorToNativeColor(colors.messageAction),
  };
}

/** WCAG AA (>= 4.5:1) fallback text tokens for sandboxed Live Visual WebViews. */
export const LIVE_VISUAL_CONTRAST_FALLBACKS = {
  light: {
    mutedForeground: "#555e6b",
    foreground: "#15171b",
  },
  dark: {
    mutedForeground: "#9ba3b3",
    foreground: "#f1f2f5",
  },
} as const;
