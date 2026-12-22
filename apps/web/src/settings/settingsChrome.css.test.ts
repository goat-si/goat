import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { BUILT_IN_THEMES, GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../lib/themePaletteColors.ts";
import { PAGE_COLUMN } from "./projects/styles.tsx";

describe("Settings focus and layout", () => {
  it("keeps navigation focus visible over inline resets", () => {
    const css = readFileSync(new URL("./settingsChrome.css", import.meta.url), "utf8");
    const rule = css.match(/\[data-settings-nav\] \[data-settings-section\]:focus-visible,[\s\S]*?\{([^}]*)\}/)?.[1];
    expect(rule).toMatch(/outline:\s*2px solid var\(--goat2-focus-ring\)\s*!important/);
    expect(rule).toMatch(/outline-offset:\s*-1px\s*!important/);
  });

  it("reduces project column side padding on narrow viewports", () => {
    expect(PAGE_COLUMN.padding).toBe("28px min(28px, 5vw) 48px");
  });

  it("keeps route/tab entrance transitions transform-safe for fixed dialogs and respects reduced motion", () => {
    const css = readFileSync(new URL("./settingsChrome.css", import.meta.url), "utf8");
    const keyframes = css.match(/@keyframes settings-panel-enter\s*\{[\s\S]*?\n\}/)?.[0] ?? "";
    expect(keyframes).toContain("transform: none");
    expect(css).toContain("animation: settings-panel-enter 160ms cubic-bezier(0.22, 1, 0.36, 1) backwards;");
    expect(css).not.toMatch(/settings-panel-enter[^;]*\b(forwards|both)\b/);
    expect(css).toMatch(/@media\s*\(prefers-reduced-motion:\s*reduce\)[\s\S]*?\[data-settings-route-view\][\s\S]*?animation:\s*none/);
    expect(css).toContain("[data-settings-search-mark]");
    expect(css).toContain("[data-settings-drilldown-row]");
  });
});

describe("Settings machine scope frame styles", () => {
  const css = readFileSync(new URL("./settingsChrome.css", import.meta.url), "utf8");
  const app = readFileSync(new URL("../app.css", import.meta.url), "utf8");
  const rules = [...css.matchAll(/([^{}]*data-settings-scope-(?:frame|bar|return)[^{}]*)\{([^}]*)\}/g)].map((match) => match[2] ?? "");

  it("frames all four sides and stays static", () => {
    const frame = css.match(/\[data-settings-scope-frame="remote"\],[\s\S]*?\{([^}]*)\}/)?.[1];
    expect(frame?.trim()).toBe("border: 2px solid var(--settings-scope-remote-rim);");
    expect(rules.length).toBeGreaterThan(4);
    for (const rule of rules) {
      expect(rule).not.toMatch(/animation|transition|transform|filter|box-shadow|contain:|position:|will-change/);
      expect(rule).not.toMatch(/border-(left|right|inline|inline-start|inline-end):/);
    }
  });

  const channels = (hex: string) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
  const mix = (top: readonly number[], under: readonly number[], share: number) => top.map((value, i) => value * share + (under[i] ?? 0) * (1 - share));
  const luminance = (color: readonly number[]) => {
    const [r = 0, g = 0, b = 0] = color.map((value) => (value / 255 <= 0.04045 ? value / 255 / 12.92 : ((value / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const contrast = (a: readonly number[], b: readonly number[]) => {
    const [low = 0, high = 0] = [luminance(a), luminance(b)].sort((x, y) => x - y);
    return (high + 0.05) / (low + 0.05);
  };
  // Light is declared first in app.css, dark second.
  const declared = (name: string, mode: "light" | "dark") => [...app.matchAll(new RegExp("^  " + name + ": (.*);$", "gm"))][mode === "light" ? 0 : 1]?.[1] ?? "";
  const share = (name: string, mode: "light" | "dark") => Number(declared(name, mode).match(/(\d+)%/)?.[1]) / 100;

  it.each(["light", "dark"] as const)("keeps the rim at 3:1 and the text at 4.5:1 in every built-in palette (%s)", (mode) => {
    const canvases = [
      mode === "light" ? GOAT_LIGHT_THEME_COLORS.canvas : GOAT_DARK_THEME_COLORS.canvas,
      ...BUILT_IN_THEMES.flatMap((theme) => { const colors = mode === "light" ? theme.colors : theme.variants?.dark; return colors ? [colors.canvas] : []; }),
    ];
    expect(new Set(canvases).size).toBe(6);
    const warning = channels(declared("--signal-warning", mode));
    for (const canvas of canvases) {
      const well = channels(canvas);
      const bar = mix(warning, well, share("--settings-scope-remote-surface", mode));
      const rim = mix(warning, well, share("--settings-scope-remote-rim", mode));
      expect(contrast(rim, well), canvas + " rim on well").toBeGreaterThanOrEqual(3);
      expect(contrast(rim, bar), canvas + " rim on bar").toBeGreaterThanOrEqual(3);
      for (const ink of ["--fg-primary", "--fg-muted"]) {
        expect(contrast(channels(declared(ink, mode)), bar), canvas + " " + ink).toBeGreaterThanOrEqual(4.5);
      }
    }
  });
});
