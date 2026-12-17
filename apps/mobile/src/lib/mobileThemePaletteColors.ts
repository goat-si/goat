// Recessed Precision (Phase 15, DESIGN.md §2.1-§2.2 & §10.2): verified Light & Dark HEX palettes for apps/mobile.
// Mirrors apps/web/src/lib/themePaletteColors.ts without modifying shared packages outside the mobile lane write scope.
// All 6 built-in palettes share the neutral chrome, sidebar, overlay, code-well, row, ink, and signal tokens
// (FE-COLOR-RESTRAINT-01) and vary only canvas, surface, surfaceRaised, and accent.
import type { ThemeAppearance, ThemeColors, ThemeDefinition } from "@goat2/shared/themePalettes";
import type { ThemePreviewColors } from "@goat2/shared/themePreview";

interface PaletteQuad {
  readonly canvas: string;
  readonly surface: string;
  readonly surfaceRaised: string;
  readonly accent: string;
}

function buildRecessedColors(appearance: ThemeAppearance, quad: PaletteQuad): ThemeColors {
  if (appearance === "dark") {
    return {
      canvas: quad.canvas,
      chrome: "#0b0b0d",
      toolbar: "#0b0b0d",
      toolbarForeground: "#f1f2f5",
      toolbarBorder: "#2d3038",
      toolbarControl: quad.surface,
      toolbarControlForeground: "#f1f2f5",
      toolbarControlHover: "#1c1e23",
      surface: quad.surface,
      surfaceRaised: quad.surfaceRaised,
      surfaceOverlay: "#363940",
      text: "#f1f2f5",
      textMuted: "#bcc2cf",
      border: "#2d3038",
      input: "#424651",
      focus: quad.accent,
      accent: quad.accent,
      accentForeground: "#15171b",
      secondary: quad.surface,
      secondaryForeground: "#f1f2f5",
      muted: quad.surface,
      mutedForeground: "#bcc2cf",
      placeholder: "#9ba3b3",
      secondaryLabel: "#9ba3b3",
      iconMuted: "#9ba3b3",
      error: "#ff7b86",
      errorForeground: "#ff7b86",
      errorSurface: "#3a1e22",
      warning: "#fcd34d",
      warningForeground: "#fcd34d",
      warningSurface: "#382c16",
      update: quad.accent,
      updateForeground: quad.accent,
      updateSurface: "#1d2a3a",
      accentSurface: "#23262d",
      accentSurfaceForeground: "#f1f2f5",
      messageSurface: quad.surface,
      messageForeground: "#f1f2f5",
      messageAction: "#f1f2f5",
      messageActionForeground: "#15171b",
      messageActionHover: "#dce0e8",
      codeBackground: "#101114",
      codeForeground: "#f1f2f5",
      searchMatchBackground: "#8c6c1f",
      searchMatchForeground: "#f5f5f5",
      searchMatchActiveBackground: "#eea52b",
      searchMatchActiveForeground: "#21180a",
      sidebar: "#101013",
      sidebarForeground: "#f1f2f5",
      sidebarMutedForeground: "#bcc2cf",
      sidebarControlSurface: quad.surface,
      sidebarRowHover: "#1c1e23",
      sidebarRowActive: "#2c3038",
      sidebarRowSelected: "#23262d",
      sidebarBorder: "#2d3038",
      terminalBackground: "#101114",
      terminalForeground: "#f1f2f5",
      terminalCursor: quad.accent,
      terminalSelection: "#363e4d",
      terminalScrollbar: "#363940",
      terminalScrollbarHover: "#4d525e",
    };
  }
  return {
    canvas: quad.canvas,
    chrome: "#f1f2f4",
    toolbar: "#f1f2f4",
    toolbarForeground: "#15171b",
    toolbarBorder: "#dcdfe5",
    toolbarControl: quad.surface,
    toolbarControlForeground: "#15171b",
    toolbarControlHover: "#eaecf0",
    surface: quad.surface,
    surfaceRaised: quad.surfaceRaised,
    surfaceOverlay: "#ffffff",
    text: "#15171b",
    textMuted: "#363e49",
    border: "#dcdfe5",
    input: "#cfd4dc",
    focus: quad.accent,
    accent: quad.accent,
    accentForeground: "#ffffff",
    secondary: quad.surface,
    secondaryForeground: "#15171b",
    muted: quad.surface,
    mutedForeground: "#363e49",
    placeholder: "#555e6b",
    secondaryLabel: "#555e6b",
    iconMuted: "#555e6b",
    error: "#b51d2b",
    errorForeground: "#b51d2b",
    errorSurface: "#fbecef",
    warning: "#9a4708",
    warningForeground: "#9a4708",
    warningSurface: "#fbf3e6",
    update: quad.accent,
    updateForeground: quad.accent,
    updateSurface: "#e4eef9",
    accentSurface: "#eaecf0",
    accentSurfaceForeground: "#15171b",
    messageSurface: quad.surface,
    messageForeground: "#15171b",
    messageAction: "#15171b",
    messageActionForeground: "#ffffff",
    messageActionHover: "#2a2e36",
    codeBackground: "#f5f6f8",
    codeForeground: "#15171b",
    searchMatchBackground: "#ffde8b",
    searchMatchForeground: "#21180a",
    searchMatchActiveBackground: "#eea52b",
    searchMatchActiveForeground: "#21180a",
    sidebar: "#f6f6f8",
    sidebarForeground: "#15171b",
    sidebarMutedForeground: "#363e49",
    sidebarControlSurface: quad.surface,
    sidebarRowHover: "#eaecf0",
    sidebarRowActive: "#ffffff",
    sidebarRowSelected: "#e0e4eb",
    sidebarBorder: "#dcdfe5",
    terminalBackground: "#f5f6f8",
    terminalForeground: "#15171b",
    terminalCursor: quad.accent,
    terminalSelection: "#d4dce8",
    terminalScrollbar: "#d4d7de",
    terminalScrollbarHover: "#b6bcc8",
  };
}

function createRecessedTheme(
  id: string,
  label: string,
  light: PaletteQuad,
  dark: PaletteQuad,
): ThemeDefinition {
  return {
    id,
    label,
    appearance: "light",
    colors: buildRecessedColors("light", light),
    variants: {
      dark: buildRecessedColors("dark", dark),
    },
    sidebarArtwork: true,
  };
}

export const MOBILE_GOAT_LIGHT_THEME_COLORS: ThemeColors = buildRecessedColors("light", {
  canvas: "#fbfcfd",
  surface: "#eff1f5",
  surfaceRaised: "#fdfdfe",
  accent: "#115ea6",
});

export const MOBILE_GOAT_DARK_THEME_COLORS: ThemeColors = buildRecessedColors("dark", {
  canvas: "#16171a",
  surface: "#24262c",
  surfaceRaised: "#2b2e35",
  accent: "#83c1ff",
});

export const MOBILE_GOAT_CHAT_THEME: ThemeDefinition = createRecessedTheme(
  "goat-chat",
  "GOAT Chat",
  { canvas: "#fdfbfc", surface: "#f3eef2", surfaceRaised: "#fefcfd", accent: "#9e315c" },
  { canvas: "#19161a", surface: "#28242c", surfaceRaised: "#302b34", accent: "#f3a1c5" },
);

export const MOBILE_GROVE_THEME: ThemeDefinition = createRecessedTheme(
  "grove",
  "Grove",
  { canvas: "#f9fcfa", surface: "#ecf2ee", surfaceRaised: "#fcfefd", accent: "#126847" },
  { canvas: "#141916", surface: "#222924", surfaceRaised: "#29322c", accent: "#80d6a1" },
);

export const MOBILE_OCEAN_THEME: ThemeDefinition = createRecessedTheme(
  "ocean",
  "Ocean",
  { canvas: "#f9fbfe", surface: "#ecf1f6", surfaceRaised: "#fcfdfd", accent: "#105e9c" },
  { canvas: "#14181d", surface: "#222831", surfaceRaised: "#29303b", accent: "#84c5ff" },
);

export const MOBILE_EMBER_THEME: ThemeDefinition = createRecessedTheme(
  "ember",
  "Ember",
  { canvas: "#fdfbf9", surface: "#f4efeb", surfaceRaised: "#fefdfc", accent: "#99421c" },
  { canvas: "#1b1614", surface: "#2b2521", surfaceRaised: "#342d28", accent: "#f8b08a" },
);

export const MOBILE_IRIS_THEME: ThemeDefinition = createRecessedTheme(
  "iris",
  "Iris",
  { canvas: "#fbfafe", surface: "#f0eef7", surfaceRaised: "#fdfcff", accent: "#6242a6" },
  { canvas: "#18161e", surface: "#272431", surfaceRaised: "#302c3a", accent: "#c1afff" },
);

export const MOBILE_BUILT_IN_THEMES: ReadonlyArray<ThemeDefinition> = [
  MOBILE_GOAT_CHAT_THEME,
  MOBILE_GROVE_THEME,
  MOBILE_OCEAN_THEME,
  MOBILE_EMBER_THEME,
  MOBILE_IRIS_THEME,
];

export function getMobileBuiltInThemeColors(
  theme: ThemeDefinition,
  appearance: ThemeAppearance,
): ThemeColors {
  return appearance === theme.appearance ? theme.colors : (theme.variants?.[appearance] ?? theme.colors);
}

export const MOBILE_STANDARD_THEME_PREVIEW_COLORS: Readonly<
  Record<ThemeAppearance, ThemePreviewColors>
> = {
  light: {
    canvas: MOBILE_GOAT_LIGHT_THEME_COLORS.canvas,
    accent: MOBILE_GOAT_LIGHT_THEME_COLORS.accent,
    messageAction: MOBILE_GOAT_LIGHT_THEME_COLORS.messageAction,
  },
  dark: {
    canvas: MOBILE_GOAT_DARK_THEME_COLORS.canvas,
    accent: MOBILE_GOAT_DARK_THEME_COLORS.accent,
    messageAction: MOBILE_GOAT_DARK_THEME_COLORS.messageAction,
  },
};

/**
 * Shared Sculpted Velvet material tokens for GOAT Bot (3D >= 28px) and Live Voice Presence Orb
 * (docs/MOTION.md §1.2 & §3.1 — FE-GRADIENT-02 Avatar & Live Orb exemption).
 */
export const VELVET_SPHERE_MATERIAL = {
  light: {
    flat: "#0b0c0e",
    velvetHi: "#2b2d32",
    velvetMid: "#121316",
    velvetCore: "#08090b",
    sheen: "#ffffff",
    sheenOpacity: 0.08,
    rimSweep: "#ffffff",
    ripple: "#15171b",
    eye: "#ffffff",
    ground: "#000000",
    groundOpacity: 0.14,
  },
  dark: {
    flat: "#f2f3f6",
    velvetHi: "#ffffff",
    velvetMid: "#f1f2f5",
    velvetCore: "#d3d7e0",
    sheen: "#ffffff",
    sheenOpacity: 0.45,
    rimSweep: "#15171b",
    ripple: "#f1f2f5",
    eye: "#0e1014",
    ground: "#000000",
    groundOpacity: 0.48,
  },
} as const;
