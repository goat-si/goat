import { describe, expect, it } from "vitest";
import type { GhosttyColor } from "./core";
import {
  compositeOver,
  contrastRatio,
  createSelectionForeground,
  DEFAULT_SELECTION_BACKGROUND,
  parseCssColor,
  resolveSelectionForeground,
  type TranslucentColor,
} from "./terminalColorBlend";

const color = (css: string) => parseCssColor(css) as TranslucentColor;
const plain = (css: string): GhosttyColor => {
  const { r, g, b } = color(css);
  return { r, g, b };
};

describe("parseCssColor", () => {
  it("reads the notations of terminal themes", () => {
    expect(parseCssColor("#fff")).toEqual({ r: 255, g: 255, b: 255, a: 1 });
    expect(parseCssColor("#10203080")).toMatchObject({ r: 16, g: 32, b: 48, a: 128 / 255 });
    expect(parseCssColor("rgba(180, 203, 255, 0.25)")).toEqual({ r: 180, g: 203, b: 255, a: 0.25 });
    expect(parseCssColor("rgb(1 2 3 / 50%)")).toEqual({ r: 1, g: 2, b: 3, a: 0.5 });
    expect(parseCssColor("color(srgb 1 1 1)")).toBeNull();
  });
});

it("measures WCAG contrast", () => {
  expect(contrastRatio(plain("#000"), plain("#fff"))).toBeCloseTo(21, 5);
  expect(contrastRatio(plain("#777"), plain("#fff"))).toBeCloseTo(4.48, 2);
});

describe("selected text", () => {
  const ansi = [
    "#000000", "#cd3131", "#0dbc79", "#e5e510", "#2472c8", "#bc3fbc", "#11a8cd", "#e5e5e5",
    "#666666", "#f14c4c", "#23d18b", "#f5f543", "#3b8eea", "#d670d6", "#29b8db", "#ffffff",
  ].map(plain);
  const themes = [
    { foreground: plain("#e6e6e6"), background: plain("#101114") },
    { foreground: plain("#1c1c1c"), background: plain("#ffffff") },
  ];

  it.each([DEFAULT_SELECTION_BACKGROUND, "rgba(180, 203, 255, 0.25)", "#808080", "rgba(0, 0, 0, 0.12)"])(
    "reaches 4.5:1 for every ANSI text and background color on %s",
    (selection) => {
      for (const theme of themes) {
        const foregroundOf = createSelectionForeground(selection, theme);
        for (const background of [theme.background, ...ansi]) {
          for (const foreground of ansi) {
            const behind = compositeOver(color(selection), background);
            expect(contrastRatio(foregroundOf(foreground, background), behind)).toBeGreaterThanOrEqual(4.5);
          }
        }
      }
    },
  );

  it("keeps a color that is readable already, then prefers the theme's", () => {
    const [dark] = themes as [(typeof themes)[0]];
    const selection = color(DEFAULT_SELECTION_BACKGROUND);
    const green = plain("#23d18b");
    expect(resolveSelectionForeground(green, dark.background, selection, dark.foreground, dark.background)).toEqual(green);
    expect(
      resolveSelectionForeground(plain("#2a2a2a"), dark.background, selection, dark.foreground, dark.background),
    ).toEqual(dark.foreground);
  });

  it("falls back to the default tint for a color it cannot read", () => {
    const [dark] = themes as [(typeof themes)[0]];
    const dim = plain("#333");
    expect(createSelectionForeground("color(srgb 1 0 0)", dark)(dim, dark.background)).toEqual(
      createSelectionForeground(undefined, dark)(dim, dark.background),
    );
  });
});
