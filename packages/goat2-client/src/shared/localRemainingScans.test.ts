import { describe, expect, it } from "vitest";
import { isCurrencyAmountQuery } from "./composerTrigger.ts";
import { replaceParentheticals } from "./modelShortName.ts";

describe("replaceParentheticals", () => {
  it("visits each character a bounded number of times", () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["(".repeat(65_000), "(".repeat(65_000)],
      ["(".repeat(65_000) + ")", " "],
      ["(\n".repeat(32_500) + ")", "(\n".repeat(32_500) + ")"],
      ["()".repeat(32_500), " ".repeat(32_500)],
    ];
    for (const [text, expected] of cases) {
      const meter = { steps: 0 };
      expect(replaceParentheticals(text, meter)).toBe(expected);
      expect(meter.steps).toBeLessThanOrEqual(4 * text.length + 4);
    }
  });
});

describe("isCurrencyAmountQuery", () => {
  it("visits each character a bounded number of times", () => {
    const cases: ReadonlyArray<readonly [string, boolean]> = [
      ["1" + ".".repeat(65_000) + "x", false],
      ["1" + ",.".repeat(32_500) + "k", true],
      ["1e" + "9".repeat(65_000) + "?", true],
    ];
    for (const [text, expected] of cases) {
      const meter = { steps: 0 };
      expect(isCurrencyAmountQuery(text, meter)).toBe(expected);
      expect(meter.steps).toBeLessThanOrEqual(3 * text.length + 4);
    }
  });
});
