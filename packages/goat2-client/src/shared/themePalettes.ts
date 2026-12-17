// Moved from packages/v1 shared (Cut 2B): the built-in theme palettes and their color roles, shared by the web,
// desktop, and phone. Synced to Recessed Precision (DESIGN.md §2.1-§2.2, Wave 3A): all 6 built-in palettes share
// the neutral chrome, sidebar, overlay, code-well, row, ink, and signal tokens (FE-COLOR-RESTRAINT-01) and vary
// only canvas, surface, surfaceRaised, and accent.
import { mixOklab } from "./oklabMix.ts";

export { mixOklab };

export const BUILT_IN_THEME_IDS = ["goat-chat", "grove", "ocean", "ember", "iris"] as const;

export const MOBILE_DEFAULT_THEME_ID = "goat-code";

export const MOBILE_THEME_IDS = [MOBILE_DEFAULT_THEME_ID, ...BUILT_IN_THEME_IDS] as const;

export type BuiltInThemeId = (typeof BUILT_IN_THEME_IDS)[number];
export type MobileThemeId = (typeof MOBILE_THEME_IDS)[number];
export type ThemeAppearance = "light" | "dark";

export const THEME_COLOR_ROLES = [
  "canvas",
  "chrome",
  "toolbar",
  "toolbarForeground",
  "toolbarBorder",
  "toolbarControl",
  "toolbarControlForeground",
  "toolbarControlHover",
  "surface",
  "surfaceRaised",
  "surfaceOverlay",
  "text",
  "textMuted",
  "border",
  "input",
  "focus",
  "accent",
  "accentForeground",
  "secondary",
  "secondaryForeground",
  "muted",
  "mutedForeground",
  "placeholder",
  "secondaryLabel",
  "iconMuted",
  "error",
  "errorForeground",
  "errorSurface",
  "warning",
  "warningForeground",
  "warningSurface",
  "update",
  "updateForeground",
  "updateSurface",
  "accentSurface",
  "accentSurfaceForeground",
  "messageSurface",
  "messageForeground",
  "messageAction",
  "messageActionForeground",
  "messageActionHover",
  "codeBackground",
  "codeForeground",
  "searchMatchBackground",
  "searchMatchForeground",
  "searchMatchActiveBackground",
  "searchMatchActiveForeground",
  "sidebar",
  "sidebarForeground",
  "sidebarMutedForeground",
  "sidebarControlSurface",
  "sidebarRowHover",
  "sidebarRowActive",
  "sidebarRowSelected",
  "sidebarBorder",
  "terminalBackground",
  "terminalForeground",
  "terminalCursor",
  "terminalSelection",
  "terminalScrollbar",
  "terminalScrollbarHover",
] as const;

export type ThemeColorRole = (typeof THEME_COLOR_ROLES)[number];
export type ThemeColors = Readonly<Record<ThemeColorRole, string>>;

/** Effective roles also let Android's system palette derive the same semantic tones. */
export function deriveSemanticColorsFrom(
  input: Pick<
    ThemeColors,
    "text" | "canvas" | "mutedForeground" | "messageAction" | "errorForeground"
  > & { readonly appearance: ThemeAppearance; readonly error?: string },
) {
  const dark = input.appearance === "dark";
  // Web mixes with contrast-adjusted muted text. Mobile has no contrast slider,
  // so semantic tones use the palette's mutedForeground directly.
  return {
    prOpen: mixOklab(
      dark ? "oklch(76.5% 0.177 163.223)" : "oklch(50.8% 0.118 165.612)",
      input.mutedForeground,
      0.55,
    ),
    prClosed: mixOklab(input.errorForeground, input.mutedForeground, 0.55),
    prMerged: mixOklab(
      dark ? "oklch(70.2% 0.183 293.541)" : "oklch(49.1% 0.27 292.581)",
      input.mutedForeground,
      0.55,
    ),
    composerSend: mixOklab(input.messageAction, "#000000", 0.86),
    ...(input.error === undefined ? {} : { composerStop: mixOklab(input.error, "#000000", 0.86) }),
    goatAvatar: mixOklab(input.text, input.canvas, 0.06),
    goatAvatarBorder: mixOklab(input.text, input.canvas, 0.12),
    goatAvatarForeground: mixOklab(input.text, input.canvas, 0.82),
    // GOAT Bot's conversation: a soft card for the bot, an ink pill (a raised gray in dark) for the person.
    goatBotMessage: mixOklab(input.text, input.canvas, 0.06),
    goatPersonMessage: dark ? mixOklab(input.text, input.canvas, 0.2) : input.text,
    goatPersonMessageForeground: dark ? input.text : input.canvas,
  };
}

export function deriveSemanticColors(colors: ThemeColors, appearance: ThemeAppearance) {
  const semantic = deriveSemanticColorsFrom({ ...colors, appearance });
  // A complete palette always supplies the solid destructive role, so the stop color is always derived.
  return { ...semantic, composerStop: semantic.composerStop ?? mixOklab(colors.error, "#000000", 0.86) };
}

export type ThemeVariants = Readonly<Partial<Record<ThemeAppearance, ThemeColors>>>;
export type ThemeDefinition = Readonly<{
  id: string;
  label: string;
  appearance: ThemeAppearance;
  colors: ThemeColors;
  variants?: ThemeVariants;
  css?: string;
  collection?: Readonly<{ id: string; label: string }>;
  sidebarArtwork?: boolean;
  managed?: boolean;
}>;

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

export const GOAT_LIGHT_THEME_COLORS: ThemeColors = buildRecessedColors("light", {
  canvas: "#fbfcfd",
  surface: "#eff1f5",
  surfaceRaised: "#fdfdfe",
  accent: "#115ea6",
});

export const GOAT_DARK_THEME_COLORS: ThemeColors = buildRecessedColors("dark", {
  canvas: "#16171a",
  surface: "#24262c",
  surfaceRaised: "#2b2e35",
  accent: "#83c1ff",
});

export const GOAT_CHAT_THEME: ThemeDefinition = createRecessedTheme(
  "goat-chat",
  "GOAT Chat",
  { canvas: "#fdfbfc", surface: "#f3eef2", surfaceRaised: "#fefcfd", accent: "#9e315c" },
  { canvas: "#19161a", surface: "#28242c", surfaceRaised: "#302b34", accent: "#f3a1c5" },
);

export const GROVE_THEME: ThemeDefinition = createRecessedTheme(
  "grove",
  "Grove",
  { canvas: "#f9fcfa", surface: "#ecf2ee", surfaceRaised: "#fcfefd", accent: "#126847" },
  { canvas: "#141916", surface: "#222924", surfaceRaised: "#29322c", accent: "#80d6a1" },
);

export const OCEAN_THEME: ThemeDefinition = createRecessedTheme(
  "ocean",
  "Ocean",
  { canvas: "#f9fbfe", surface: "#ecf1f6", surfaceRaised: "#fcfdfd", accent: "#105e9c" },
  { canvas: "#14181d", surface: "#222831", surfaceRaised: "#29303b", accent: "#84c5ff" },
);

export const EMBER_THEME: ThemeDefinition = createRecessedTheme(
  "ember",
  "Ember",
  { canvas: "#fdfbf9", surface: "#f4efeb", surfaceRaised: "#fefdfc", accent: "#99421c" },
  { canvas: "#1b1614", surface: "#2b2521", surfaceRaised: "#342d28", accent: "#f8b08a" },
);

export const IRIS_THEME: ThemeDefinition = createRecessedTheme(
  "iris",
  "Iris",
  { canvas: "#fbfafe", surface: "#f0eef7", surfaceRaised: "#fdfcff", accent: "#6242a6" },
  { canvas: "#18161e", surface: "#272431", surfaceRaised: "#302c3a", accent: "#c1afff" },
);

export const BUILT_IN_THEMES: ReadonlyArray<ThemeDefinition> = [
  GOAT_CHAT_THEME,
  GROVE_THEME,
  OCEAN_THEME,
  EMBER_THEME,
  IRIS_THEME,
];

export function getThemeColorsForAppearance(
  theme: ThemeDefinition,
  appearance: ThemeAppearance,
): ThemeColors | null {
  if (theme.appearance === appearance) return theme.colors;
  return theme.variants?.[appearance] ?? null;
}
