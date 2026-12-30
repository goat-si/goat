import { expect, it } from "vitest";
import {
  heardPrefix,
  tailForPill,
  detectLang,
  paragraphBreaks,
} from "./normalize.ts";

it("never cuts a grapheme, number, URL or abbreviation", () => {
  for (const glyph of ["👩‍💻", "한", "á", "🇰🇷"]) {
    for (let i = 1; i < glyph.length; i++)
      expect(heardPrefix("a " + glyph + " end", 2 + i)).toBe("a");
    expect(tailForPill("a " + glyph + " end", 5)).toBe("end");
  }
  expect(heardPrefix("a    b c", 5)).toBe("a");
  expect(paragraphBreaks("a".repeat(420) + " U.S. next 2.3 https://a.b/c now")).toEqual([]);
  expect(["가", "abc", "中文 a"].map(detectLang)).toEqual(["ko", "en", "und"]);
});
