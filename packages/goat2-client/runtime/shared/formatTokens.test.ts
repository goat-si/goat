import { describe, expect, it } from "vitest";
import { formatTokens } from "./formatTokens.ts";

describe("formatTokens", () => {
  it("moves to the next unit when rounding reaches it", () => {
    expect(formatTokens(999_999)).toBe("1M");
    expect(formatTokens(999_999_999)).toBe("1B");
    expect(formatTokens(-999_999)).toBe("-1M");
  });
});
