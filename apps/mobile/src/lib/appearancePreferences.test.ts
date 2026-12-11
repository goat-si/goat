import { describe, expect, it } from "vite-plus/test";

import {
  DEFAULT_CODE_FONT_SIZE,
  MAX_CODE_FONT_SIZE,
  MIN_CODE_FONT_SIZE,
  resolveAppearancePreferences,
  resolveComposerTextRole,
  resolveMobileCodeSurface,
} from "./appearancePreferences";

// Line numbers are monospaced and right-aligned with pr-3 (12px) before the code (SourceFileSurface).
const MONO_ADVANCE_EM = 0.62;
const LINE_NUMBER_TRAILING_PADDING = 12;

describe("appearancePreferences", () => {
  it("migrates the legacy markdownFontSize key to baseFontSize", () => {
    expect(resolveAppearancePreferences({ markdownFontSize: 18 }).baseFontSize).toBe(18);
    expect(
      resolveAppearancePreferences({ baseFontSize: 16, markdownFontSize: 18 }).baseFontSize,
    ).toBe(16);
  });

  it("scales iOS composer metrics once and leaves Android to scale its sp", () => {
    const body = { fontSize: 16, lineHeight: 23 };
    expect(resolveComposerTextRole(body, 1, "ios")).toEqual(body);
    expect(resolveComposerTextRole(body, 2.643, "ios")).toEqual({
      fontSize: 16 * 2.643,
      lineHeight: 23 * 2.643,
    });
    expect(resolveComposerTextRole(body, 2.643, "android")).toEqual(body);
  });

  it("keeps a 4-digit line number inside the gutter at every code size and system text scale", () => {
    for (let codeFontSize = MIN_CODE_FONT_SIZE; codeFontSize <= MAX_CODE_FONT_SIZE; codeFontSize += 1) {
      for (const fontScale of [1, 1.35, 2]) {
        const surface = resolveMobileCodeSurface(codeFontSize, fontScale);
        const lineNumberWidth = 4 * surface.lineNumberFontSize * fontScale * MONO_ADVANCE_EM + LINE_NUMBER_TRAILING_PADDING;
        expect(surface.gutterWidth, `code ${codeFontSize}px at system scale ${fontScale}`).toBeGreaterThanOrEqual(
          lineNumberWidth,
        );
      }
    }
  });

  it("grows the gutter with the code size and system text scale and keeps the default width", () => {
    const base = resolveMobileCodeSurface(DEFAULT_CODE_FONT_SIZE);
    expect(base.gutterWidth).toBe(46);
    expect(resolveMobileCodeSurface(DEFAULT_CODE_FONT_SIZE * 1.5).gutterWidth).toBe(69);
    expect(resolveMobileCodeSurface(DEFAULT_CODE_FONT_SIZE, 2).gutterWidth).toBe(92);
    // Smaller code keeps the default gutter: the trailing padding does not shrink with the digits.
    expect(resolveMobileCodeSurface(MIN_CODE_FONT_SIZE).gutterWidth).toBe(46);
    // The system text scale widens only the gutter; native views scale their own text and take the default scale.
    expect({ ...resolveMobileCodeSurface(DEFAULT_CODE_FONT_SIZE, 2), gutterWidth: 0 }).toEqual({ ...base, gutterWidth: 0 });
  });
});
