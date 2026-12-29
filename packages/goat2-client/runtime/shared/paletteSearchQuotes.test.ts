import { describe, expect, it } from "vitest";
import { stripWrappingQuotes } from "./paletteSearch.ts";

describe("stripWrappingQuotes", () => {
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
