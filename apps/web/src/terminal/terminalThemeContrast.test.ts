import { describe, expect, it } from "vitest";
import { contrastRatio } from "../lib/colorLuminance";
import type { GhosttyColor, GhosttyTheme } from "./ghostty/core";
import {
  enforceTerminalThemeContrast,
  ensureMinimumContrast,
  TERMINAL_ANSI_PALETTES,
  TERMINAL_MIN_CONTRAST,
} from "./terminalThemeContrast";

const hex = (v: string): GhosttyColor => {
  const n = Number.parseInt(v.slice(1), 16);
  return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
};

describe("terminalThemeContrast", () => {
  const lightBgs = ["#ffffff", "#fbfcfd", "#f5f6f8", "#fdfbfc", "#f9fcfa", "#f9fbfe", "#fdfbf9", "#fbfafe", "#eff1f5"];
  const darkBgs = ["#0b0b0d", "#0e1218", "#101114", "#14181d", "#141916", "#16171a", "#18161e", "#19161a", "#1b1614"];

  it("satisfies >= 4.5:1 across all Recessed Precision Light (all 16 incl. white) and Dark ([1..15]) palettes", () => {
    for (const bgHex of lightBgs) {
      const bg = hex(bgHex);
      for (const [i, c] of TERMINAL_ANSI_PALETTES.light.entries()) {
        expect(contrastRatio(c, bg), `light[${i}] on ${bgHex}`).toBeGreaterThanOrEqual(TERMINAL_MIN_CONTRAST);
      }
    }
    for (const bgHex of darkBgs) {
      const bg = hex(bgHex);
      for (let i = 1; i < TERMINAL_ANSI_PALETTES.dark.length; i += 1) {
        expect(contrastRatio(TERMINAL_ANSI_PALETTES.dark[i]!, bg), `dark[${i}] on ${bgHex}`).toBeGreaterThanOrEqual(TERMINAL_MIN_CONTRAST);
      }
    }
  });

  it("lifts unreadable Light (incl. pure white ANSI 7/15) and Dark themes to >= 4.5:1 while keeping dark black [0]", () => {
    const poorLight: GhosttyTheme = {
      background: hex("#fbfcfd"),
      foreground: hex("#9ca3af"),
      cursor: hex("#115ea6"),
      palette: [
        "#000000", "#cd3131", "#107c10", "#949800", "#0451a5", "#bc05bc", "#0598bc", "#ffffff",
        "#888888", "#cd3131", "#14ce14", "#b5ba00", "#0451a5", "#bc05bc", "#0598bc", "#e5e5e5",
      ].map(hex),
    };
    const light = enforceTerminalThemeContrast(poorLight);
    expect(contrastRatio(light.foreground, light.background)).toBeGreaterThanOrEqual(TERMINAL_MIN_CONTRAST);
    for (const [i, c] of light.palette!.entries()) {
      expect(contrastRatio(c, light.background), `light[${i}]`).toBeGreaterThanOrEqual(TERMINAL_MIN_CONTRAST);
    }

    const poorDark: GhosttyTheme = {
      background: hex("#16171a"),
      foreground: hex("#444954"),
      cursor: hex("#83c1ff"),
      palette: [
        "#000000", "#8a1c1c", "#0dbc79", "#e5e510", "#2472c8", "#bc3fbc", "#11a8cd", "#e5e5e5",
        "#555555", "#f14c4c", "#23d18b", "#f5f543", "#3b8eea", "#d670d6", "#29b8db", "#e5e5e5",
      ].map(hex),
    };
    const dark = enforceTerminalThemeContrast(poorDark);
    expect(contrastRatio(dark.foreground, dark.background)).toBeGreaterThanOrEqual(TERMINAL_MIN_CONTRAST);
    expect(dark.palette![0]).toEqual(hex("#000000"));
    for (let i = 1; i < 16; i += 1) {
      expect(contrastRatio(dark.palette![i]!, dark.background), `dark[${i}]`).toBeGreaterThanOrEqual(TERMINAL_MIN_CONTRAST);
    }

    const ink = hex("#15171b");
    expect(ensureMinimumContrast(ink, hex("#fbfcfd"))).toBe(ink);
  });
});
