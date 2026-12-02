// Seam (bundle split): keeps readable syntax theme constants and contrast transforms out of the cold boot
// @pierre/diffs graph while preserving verbatim v1 lib/readableSyntaxTheme.ts. Registers custom "goat-light" and
// "goat-dark" palettes idempotently once @pierre/diffs is dynamically loaded by lazySyntaxHighlighting.ts.
import type { DiffsTheme, getResolvedOrResolveTheme, registerCustomTheme } from "@pierre/diffs";

/** pierre-light with every syntax color darkened until it reads on every light code surface. */
export const READABLE_LIGHT_THEME_NAME = "goat-light";
/** pierre-dark with every syntax color lightened until it reads on every dark code surface. */
export const READABLE_DARK_THEME_NAME = "goat-dark";

const MIN_CONTRAST = 4.5;
// The darkest light code surface is a changed word on a deleted line (#f8d3d4, luminance 0.71), rounded down.
const DARKEST_SURFACE_LUMINANCE = 0.69;
// The lightest dark code surface is a changed word on a deleted line in the blue-orange diff colors (#4c2f0e).
const LIGHTEST_DARK_SURFACE_LUMINANCE = 0.037;

type Rgb = [number, number, number];

function channelLuminance(channel: number): number {
  const value = channel / 255;
  return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function luminance(rgb: Rgb): number {
  const [r, g, b] = rgb.map(channelLuminance) as Rgb;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

const LIGHT_CODE = {
  contrast: (rgb: Rgb) => (DARKEST_SURFACE_LUMINANCE + 0.05) / (luminance(rgb) + 0.05),
  step: (channel: number) => Math.floor(channel * 0.96),
};

const DARK_CODE = {
  contrast: (rgb: Rgb) => (luminance(rgb) + 0.05) / (LIGHTEST_DARK_SURFACE_LUMINANCE + 0.05),
  step: (channel: number) => 255 - Math.floor((255 - channel) * 0.96),
};

function readableOnCode(
  color: string,
  minContrast: number,
  code: typeof LIGHT_CODE | typeof DARK_CODE,
): string {
  const match = /^#([0-9a-f]{6})([0-9a-f]{2})?$/i.exec(color);
  const hex = match?.[1];
  if (!hex) return color;
  let rgb = [0, 2, 4].map((start) => Number.parseInt(hex.slice(start, start + 2), 16)) as Rgb;
  if (code.contrast(rgb) >= minContrast) return color;
  while (code.contrast(rgb) < minContrast) {
    rgb = rgb.map(code.step) as Rgb;
  }
  return `#${rgb.map((channel) => channel.toString(16).padStart(2, "0")).join("")}${match[2] ?? ""}`;
}

export function readableOnLightCode(color: string, minContrast = MIN_CONTRAST): string {
  return readableOnCode(color, minContrast, LIGHT_CODE);
}

export function readableOnDarkCode(color: string, minContrast = MIN_CONTRAST): string {
  return readableOnCode(color, minContrast, DARK_CODE);
}

type ZedTheme = NonNullable<DiffsTheme["zed"]>;

const FURTHER_COLORS = new Set(["#1ca1c7", "#636363", "#1a85d4"]);
const FURTHER_MIN_CONTRAST = 6;

export function readableSyntaxColor(color: string): string {
  return readableOnLightCode(
    color,
    FURTHER_COLORS.has(color.toLowerCase()) ? FURTHER_MIN_CONTRAST : MIN_CONTRAST,
  );
}

const DARK_FURTHER_MIN_CONTRAST = new Map([
  ["#636363", 5],
  ["#a3a3a3", 5.5],
]);

export function readableDarkSyntaxColor(color: string): string {
  return readableOnDarkCode(
    color,
    DARK_FURTHER_MIN_CONTRAST.get(color.toLowerCase()) ?? MIN_CONTRAST,
  );
}

function withReadableSyntax(
  theme: ZedTheme,
  name: string,
  readable: (color: string) => string,
): ZedTheme {
  const syntax = Object.fromEntries(
    Object.entries(theme.style.syntax ?? {}).map(([scope, style]) => [
      scope,
      typeof style === "string"
        ? readable(style)
        : style.color
          ? { ...style, color: readable(style.color) }
          : style,
    ]),
  );
  return { ...theme, name, style: { ...theme.style, syntax } };
}

export interface ReadableThemeRegistrar {
  readonly getResolvedOrResolveTheme?: typeof getResolvedOrResolveTheme | undefined;
  readonly registerCustomTheme?: typeof registerCustomTheme | undefined;
}

let registered = false;

export function ensureReadableSyntaxThemes(diffsMod: ReadableThemeRegistrar): void {
  if (registered) return;
  const { getResolvedOrResolveTheme: resolveTheme, registerCustomTheme: registerTheme } = diffsMod;
  if (typeof resolveTheme !== "function" || typeof registerTheme !== "function") return;
  registered = true;
  for (const [name, baseName, readable] of [
    [READABLE_LIGHT_THEME_NAME, "pierre-light", readableSyntaxColor],
    [READABLE_DARK_THEME_NAME, "pierre-dark", readableDarkSyntaxColor],
  ] as const) {
    registerTheme(
      name,
      async () => {
        const base = await resolveTheme(baseName, "highlights");
        if (!base.zed) throw new Error(`${baseName} has no Highlights palette`);
        return withReadableSyntax(base.zed, name, readable);
      },
      "zed",
    );
  }
}
