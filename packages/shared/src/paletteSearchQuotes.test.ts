import { describe, expect, it } from "vite-plus/test";
import { seededTextCases } from "./linearTextTestUtils.ts";
import { stripWrappingQuotes } from "./paletteSearch.ts";

const WRAPPING_QUOTES = /^\s*["'\x60“”‘’]+|["'\x60“”‘’]+\s*$/g;

describe("stripWrappingQuotes", () => {
  const fixed = ["", "\"", "\"\"", " \" ", "\"fix sidebar\"", "  'x'  ", "“a”", "‘a’ ", "a\"", "\" a", "a \" ", "\u3000\"x\"\u3000", " ", "x", "\"\" \"\"", "\" \"", "a\"\"\n"];
  it("matches query.replace(WRAPPING_QUOTES, \"\")", () => {
    for (const text of [...fixed, ...seededTextCases(0x2b3c4d5e, ["\"", "'", "\x60", "“", "”", "‘", "’", " ", "\n", "\u3000", "a"])]) {
      expect(stripWrappingQuotes(text)).toBe(text.replace(WRAPPING_QUOTES, ""));
    }
  });
  it("visits each character a bounded number of times", () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["\"".repeat(65_000) + "x", "x"],
      ["x" + "\"".repeat(65_000) + "\u0001", "x" + "\"".repeat(65_000) + "\u0001"],
      [" ".repeat(65_000) + "x", " ".repeat(65_000) + "x"],
      ["x" + "\" ".repeat(32_500), "x" + "\" ".repeat(32_499)],
    ];
    for (const [text, expected] of cases) {
      const meter = { steps: 0 };
      expect(stripWrappingQuotes(text, meter)).toBe(expected);
      expect(meter.steps).toBeLessThanOrEqual(3 * text.length + 4);
    }
  });
});
