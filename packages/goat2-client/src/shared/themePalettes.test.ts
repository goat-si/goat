import { describe, expect, it } from "vitest";
import {
  BUILT_IN_THEME_IDS,
  BUILT_IN_THEMES,
  EMBER_THEME,
  GOAT_CHAT_THEME,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
  GROVE_THEME,
  IRIS_THEME,
  OCEAN_THEME,
  THEME_COLOR_ROLES,
  getThemeColorsForAppearance,
} from "./themePalettes.ts";

function rgb(hex: string): [number, number, number] {
  expect(hex).toMatch(/^#[0-9a-f]{6}$/);
  return [
    Number.parseInt(hex.slice(1, 3), 16),
    Number.parseInt(hex.slice(3, 5), 16),
    Number.parseInt(hex.slice(5, 7), 16),
  ];
}

function luminance(hex: string): number {
  const linear = rgb(hex).map((byte) => {
    const c = byte / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * linear[0]! + 0.7152 * linear[1]! + 0.0722 * linear[2]!;
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

describe("@goat2/client Recessed Precision 6-palette sync", () => {
  it("matches exact verified Recessed Precision quads for Stock and all 5 built-in palettes", () => {
    expect(BUILT_IN_THEMES.map((theme) => theme.id)).toEqual([...BUILT_IN_THEME_IDS]);

    const expectedQuads = [
      {
        id: "stock",
        light: { canvas: "#fbfcfd", surface: "#eff1f5", surfaceRaised: "#fdfdfe", accent: "#115ea6" },
        dark: { canvas: "#16171a", surface: "#24262c", surfaceRaised: "#2b2e35", accent: "#83c1ff" },
        colors: { light: GOAT_LIGHT_THEME_COLORS, dark: GOAT_DARK_THEME_COLORS },
      },
      {
        id: "goat-chat",
        light: { canvas: "#fdfbfc", surface: "#f3eef2", surfaceRaised: "#fefcfd", accent: "#9e315c" },
        dark: { canvas: "#19161a", surface: "#28242c", surfaceRaised: "#302b34", accent: "#f3a1c5" },
        colors: {
          light: getThemeColorsForAppearance(GOAT_CHAT_THEME, "light")!,
          dark: getThemeColorsForAppearance(GOAT_CHAT_THEME, "dark")!,
        },
      },
      {
        id: "grove",
        light: { canvas: "#f9fcfa", surface: "#ecf2ee", surfaceRaised: "#fcfefd", accent: "#126847" },
        dark: { canvas: "#141916", surface: "#222924", surfaceRaised: "#29322c", accent: "#80d6a1" },
        colors: {
          light: getThemeColorsForAppearance(GROVE_THEME, "light")!,
          dark: getThemeColorsForAppearance(GROVE_THEME, "dark")!,
        },
      },
      {
        id: "ocean",
        light: { canvas: "#f9fbfe", surface: "#ecf1f6", surfaceRaised: "#fcfdfd", accent: "#105e9c" },
        dark: { canvas: "#14181d", surface: "#222831", surfaceRaised: "#29303b", accent: "#84c5ff" },
        colors: {
          light: getThemeColorsForAppearance(OCEAN_THEME, "light")!,
          dark: getThemeColorsForAppearance(OCEAN_THEME, "dark")!,
        },
      },
      {
        id: "ember",
        light: { canvas: "#fdfbf9", surface: "#f4efeb", surfaceRaised: "#fefdfc", accent: "#99421c" },
        dark: { canvas: "#1b1614", surface: "#2b2521", surfaceRaised: "#342d28", accent: "#f8b08a" },
        colors: {
          light: getThemeColorsForAppearance(EMBER_THEME, "light")!,
          dark: getThemeColorsForAppearance(EMBER_THEME, "dark")!,
        },
      },
      {
        id: "iris",
        light: { canvas: "#fbfafe", surface: "#f0eef7", surfaceRaised: "#fdfcff", accent: "#6242a6" },
        dark: { canvas: "#18161e", surface: "#272431", surfaceRaised: "#302c3a", accent: "#c1afff" },
        colors: {
          light: getThemeColorsForAppearance(IRIS_THEME, "light")!,
          dark: getThemeColorsForAppearance(IRIS_THEME, "dark")!,
        },
      },
    ] as const;

    for (const entry of expectedQuads) {
      for (const appearance of ["light", "dark"] as const) {
        const c = entry.colors[appearance];
        const quad = entry[appearance];
        expect(c.canvas, `${entry.id}.${appearance}.canvas`).toBe(quad.canvas);
        expect(c.surface, `${entry.id}.${appearance}.surface`).toBe(quad.surface);
        expect(c.surfaceRaised, `${entry.id}.${appearance}.surfaceRaised`).toBe(quad.surfaceRaised);
        expect(c.accent, `${entry.id}.${appearance}.accent`).toBe(quad.accent);
        expect(c.focus, `${entry.id}.${appearance}.focus`).toBe(quad.accent);
        for (const role of THEME_COLOR_ROLES) {
          expect(c[role], `${entry.id}.${appearance}.${role}`).toMatch(/^#[0-9a-f]{6}$/);
        }
      }
    }
  });

  it("passes WCAG 2.2 AA (>= 4.5:1) across all 6 palettes x Light/Dark surfaces and inks", () => {
    const palettes = [
      { id: "stock", light: GOAT_LIGHT_THEME_COLORS, dark: GOAT_DARK_THEME_COLORS },
      ...BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
    ];

    for (const palette of palettes) {
      for (const appearance of ["light", "dark"] as const) {
        const c = palette[appearance];
        const surfaces = [
          ["chrome", c.chrome],
          ["sidebar", c.sidebar],
          ["canvas", c.canvas],
          ["codeBackground", c.codeBackground],
          ["surface", c.surface],
          ["surfaceRaised", c.surfaceRaised],
          ["surfaceOverlay", c.surfaceOverlay],
          ["sidebarRowHover", c.sidebarRowHover],
          ["sidebarRowActive", c.sidebarRowActive],
          ["sidebarRowSelected", c.sidebarRowSelected],
        ] as const;
        const inks = [
          ["text", c.text],
          ["mutedForeground", c.mutedForeground],
          ["placeholder", c.placeholder],
          ["accent", c.accent],
          ["errorForeground", c.errorForeground],
          ["warningForeground", c.warningForeground],
        ] as const;
        for (const [inkName, ink] of inks) {
          for (const [surfName, surf] of surfaces) {
            expect(
              contrast(ink, surf),
              `${palette.id}.${appearance}: ${inkName} (${ink}) on ${surfName} (${surf})`,
            ).toBeGreaterThanOrEqual(4.5);
          }
        }
        expect(contrast(c.accentForeground, c.accent)).toBeGreaterThanOrEqual(4.5);
        expect(contrast(c.messageActionForeground, c.messageAction)).toBeGreaterThanOrEqual(4.5);
      }
    }
  });
});
