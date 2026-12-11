import { describe, expect, it } from "vite-plus/test";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "@goat2/shared/themePalettes";
import { createMobileThemeVariables } from "./mobileTheme";
import { resolveHostThemeVariables, resolveMobileLayoutTokens } from "./hostAppearance";

describe("host appearance", () => {
  const settings = {
    themeId: "agent",
    environmentTheme: {
      id: "agent",
      appearance: "light",
      colors: { canvas: "#123456" },
      variants: { dark: { canvas: "#010203" } },
    },
  };

  it("uses a matching variant and restores the person's palette when unselected", () => {
    expect(resolveHostThemeVariables(settings, "dark")).toEqual(
      createMobileThemeVariables(
        {
          ...GOAT_DARK_THEME_COLORS,
          canvas: "#010203",
        },
        "dark",
      ),
    );
    expect(resolveHostThemeVariables({ ...settings, themeId: "other" }, "light")).toBeNull();
    expect(
      resolveHostThemeVariables(
        { ...settings, environmentTheme: { ...settings.environmentTheme, variants: undefined } },
        "dark",
      ),
    ).toBeNull();
  });

  it("drops unsafe and unknown colors while retaining defaults", () => {
    const value = {
      ...settings,
      environmentTheme: {
        ...settings.environmentTheme,
        colors: {
          canvas: "#123456",
          text: "url(https://invalid)",
          unknown: "#ffffff",
        },
      },
    };
    expect(resolveHostThemeVariables(value, "light")).toEqual(
      createMobileThemeVariables(
        {
          ...GOAT_LIGHT_THEME_COLORS,
          canvas: "#123456",
        },
        "light",
      ),
    );
  });

  it("maps only supported layout slots and protects other controls", () => {
    expect(
      resolveMobileLayoutTokens({
        composerStyle: "docked",
        cornerRadius: "sharp",
        toolbarDensity: "compact",
        toolbarVisibility: { attach: false, voice: false, send: false },
      }),
    ).toEqual({
      radiusScale: 0.5,
      shadow: true,
      docked: true,
      controlGap: 4,
      hideAttach: true,
      hideVoice: true,
    });
    expect(resolveMobileLayoutTokens({ composerStyle: "minimal" }).shadow).toBe(false);
    expect(resolveMobileLayoutTokens(undefined)).toEqual({
      radiusScale: 1,
      shadow: true,
      docked: false,
      controlGap: 8,
      hideAttach: false,
      hideVoice: false,
    });
  });
});
