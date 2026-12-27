import { describe, expect, it } from "vitest";
import { isCurrencyAmountQuery } from "./composerTrigger.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";
import { replaceParentheticals } from "./modelShortName.ts";

const PARENTHETICAL = /\(.*?\)/g;
const CURRENCY_AMOUNT = /^\.?[0-9][0-9,._]*(?:[kKmMbBtT]|[eE][0-9]+)?[.,;:!?)]*$/;

describe("replaceParentheticals", () => {
  const fixed = ["", "(", ")", "()", "(a)", "a (b) c (d", "((a)", "(a))", "(a\nb)", "(a\rb) (c)", "(\u2028) (x)", "Claude (new) Opus (beta)", "(💡)", "x(y(z)w)v"];
  it("matches text.replace(/\\(.*?\\)/g, \" \")", () => {
    for (const text of [...fixed, ...seededTextCases(0x1f2e3d4c, ["(", ")", "a", " ", "\n", "\r", "\u2028", "é"])]) {
      expect(replaceParentheticals(text)).toBe(text.replace(PARENTHETICAL, " "));
    }
  });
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
  const fixed = ["", ".", "5", "$5", ".5", "5.", "10k", "10k.", "10K!)", "1e9", "1e", "1e.", "1E10,", "9.99", "9,999.99?", "5)", "5km", "5..,,", "5_000", "5e9e9", "x5", ".x", "5 "];
  it("matches the regex on fixed and seeded queries", () => {
    for (const text of [...fixed, ...seededTextCases(0x6a5b4c3d, ["0", "9", ".", ",", "_", "k", "e", "E", "!", ")", "x", " "])]) {
      expect(isCurrencyAmountQuery(text)).toBe(CURRENCY_AMOUNT.test(text));
    }
  });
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
