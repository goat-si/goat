// usageNumberFormat.ts: the GOAT 1 usage formatter edge cases (packages/shared/src/usageFormat.test.ts) plus rounding.
import { describe, expect, it } from "vitest";
import { formatCount, formatPercent, formatUsd } from "./usageNumberFormat";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";

describe("usage number formatting", () => {
  it("rounds counts and groups thousands", () => {
    expect(formatCount(0)).toBe("0");
    expect(formatCount(2.5)).toBe("3");
    expect(formatCount(1234567)).toBe("1,234,567");
  });

  it("prints dollars with cents", () => {
    expect(formatUsd(0)).toBe("$0.00");
    expect(formatUsd(1234.5)).toBe("$1,234.50");
    expect(formatUsd(0.005)).toBe("$0.01");
  });

  it("scales tokens and moves to the next unit when rounding reaches it", () => {
    expect(formatTokens(999)).toBe("999");
    expect(formatTokens(999.6)).toBe("1K");
    // Only an all-zero fraction is dropped: 1.50K keeps GOAT 1's two digits below 10.
    expect(formatTokens(1500)).toBe("1.50K");
    expect(formatTokens(2000)).toBe("2K");
    expect(formatTokens(12_340)).toBe("12.3K");
    expect(formatTokens(999_999)).toBe("1M");
    expect(formatTokens(999_999_999)).toBe("1B");
    expect(formatTokens(-999_999)).toBe("-1M");
    expect(formatTokens(5e15)).toBe("5000T");
  });

  it("keeps partial shares off 0% and 100%", () => {
    expect(formatPercent(0)).toBe("0.0%");
    expect(formatPercent(0.0004)).toBe("<0.1%");
    expect(formatPercent(0.9996)).toBe(">99.9%");
    expect(formatPercent(0.999)).toBe("99.9%");
    expect(formatPercent(1)).toBe("100.0%");
    expect(formatPercent(0.004, 0)).toBe("<1%");
    expect(formatPercent(0.5, 0)).toBe("50%");
  });
});
