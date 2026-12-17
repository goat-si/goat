import { describe, expect, it } from "vite-plus/test";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "./themePalettes.ts";
import {
  mixThemePreviewBase,
  STANDARD_THEME_PREVIEW_COLORS,
  THEME_PREVIEW_RENDER_SPECS,
} from "./themePreview.ts";

describe("Recessed Precision shared theme preview tokens", () => {
  it("derives STANDARD_THEME_PREVIEW_COLORS directly from Recessed Precision Stock palettes", () => {
    expect(STANDARD_THEME_PREVIEW_COLORS.light).toEqual({
      canvas: "#fbfcfd",
      accent: "#115ea6",
      messageAction: "#15171b",
    });
    expect(STANDARD_THEME_PREVIEW_COLORS.dark).toEqual({
      canvas: "#16171a",
      accent: "#83c1ff",
      messageAction: "#f1f2f5",
    });
    expect(STANDARD_THEME_PREVIEW_COLORS.light.canvas).toBe(GOAT_LIGHT_THEME_COLORS.canvas);
    expect(STANDARD_THEME_PREVIEW_COLORS.dark.canvas).toBe(GOAT_DARK_THEME_COLORS.canvas);
    expect(STANDARD_THEME_PREVIEW_COLORS.light.messageAction).not.toBe("#4f46e5");
    expect(STANDARD_THEME_PREVIEW_COLORS.dark.messageAction).not.toBe("#8b9cff");
  });

  it("preserves mobile-compatible baseTargets and mixes both HEX and OKLCH canvases", () => {
    expect(THEME_PREVIEW_RENDER_SPECS.light.baseTarget).toBe("#ffffff");
    expect(THEME_PREVIEW_RENDER_SPECS.dark.baseTarget).toBe("#09090b");
    expect(mixThemePreviewBase(STANDARD_THEME_PREVIEW_COLORS.light, "light")).toMatch(/^#[\da-f]{6}$/);
    expect(mixThemePreviewBase(STANDARD_THEME_PREVIEW_COLORS.dark, "dark")).toMatch(/^#[\da-f]{6}$/);
    expect(
      mixThemePreviewBase(
        { canvas: "oklch(0.95 0.01 240)", accent: "#115ea6", messageAction: "#15171b" },
        "light",
      ),
    ).toMatch(/^#[\da-f]{6}$/);
    expect(
      mixThemePreviewBase(
        { canvas: "not-a-color", accent: "#115ea6", messageAction: "#15171b" },
        "light",
      ),
    ).toBe("not-a-color");
  });
});
