// Owner 2026-12-07 (#4266, Grok Bot reference): the phone Bot chat's person pill, bot bubble and the bubble's 1px edge
// must read as shapes on the dark canvas, including a pure-black (OLED) one, where a fixed text-on-canvas mix fades
// to near-black (#010101 bubble, #060606 edge on #000000 before this floor).
import { describe, expect, it } from "vite-plus/test";
import { GOAT_LIGHT_THEME_COLORS, MOBILE_THEME_IDS } from "@goat2/shared/themePalettes";

import { createMobileThemeVariables, getMobileThemeVariables, themeColorToNativeColor } from "./mobileTheme";

function channels(color: string): [number, number, number] {
  const hex = themeColorToNativeColor(color);
  const match = /^#([\da-f]{2})([\da-f]{2})([\da-f]{2})$/i.exec(hex);
  if (!match) throw new Error("not an opaque hex colour: " + hex);
  return [Number.parseInt(match[1]!, 16), Number.parseInt(match[2]!, 16), Number.parseInt(match[3]!, 16)];
}
function luminance(hex: string): number {
  const [r, g, b] = channels(hex).map((c) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

function expectDistinctBubbles(vars: Record<string, string>) {
  const canvas = vars["--color-screen"]!;
  const person = vars["--color-goat-person-message"]!;
  const bot = vars["--color-goat-bot-message"]!;
  const edge = vars["--color-goat-bot-message-border"]!;
  expect(contrast(person, canvas)).toBeGreaterThanOrEqual(1.5);
  expect(contrast(bot, canvas)).toBeGreaterThanOrEqual(1.1);
  expect(contrast(edge, canvas)).toBeGreaterThanOrEqual(1.3);
  expect(contrast(vars["--color-goat-person-message-foreground"]!, person)).toBeGreaterThanOrEqual(4.5);
  expect(contrast(vars["--color-foreground"]!, bot)).toBeGreaterThanOrEqual(4.5);
}

describe("phone Bot chat bubbles in dark", () => {
  it.each(MOBILE_THEME_IDS)("%s: person pill, bot bubble and its edge read on the canvas", (themeId) => {
    expectDistinctBubbles(getMobileThemeVariables(themeId, "dark") as Record<string, string>);
  });

  it("keeps all three visible on a pure-black OLED canvas", () => {
    const vars = createMobileThemeVariables(
      { ...GOAT_LIGHT_THEME_COLORS, text: "#ececec", canvas: "#000000", mutedForeground: "#9a9a9a" },
      "dark",
    ) as Record<string, string>;
    expect(vars["--color-screen"]).toBe("#000000");
    expectDistinctBubbles(vars);
  });

  it("keeps the default dark palette Grok's: a #3c3c3c pill and a #222222 bubble on #181818", () => {
    const vars = getMobileThemeVariables("goat-code", "dark") as Record<string, string>;
    expect(vars["--color-screen"]).toBe("#181818");
    expect(vars["--color-goat-person-message"]).toBe("#3c3c3c");
    expect(vars["--color-goat-bot-message"]).toBe("#222222");
  });
});

