import { describe, expect, it } from "vitest";
import { capToolOutput } from "./toolOutputDisplayCap";

const limit = 64 * 1024;
describe("capToolOutput", () => {
  it("leaves empty, small and exactly 64 KiB output unchanged", () => {
    for (const text of ["", "hello", "a".repeat(limit)]) {
      expect(capToolOutput(text)).toEqual({ text, totalBytes: text.length, truncated: false });
    }
  });
  it("keeps the tail within the byte limit", () => {
    const result = capToolOutput("a".repeat(limit + 1));
    expect(result).toEqual({ text: "a".repeat(limit), totalBytes: limit + 1, truncated: true });
  });
  it("does not split a multibyte character or emoji", () => {
    for (const char of ["é", "😀"]) {
      const text = char + "a".repeat(limit - 1);
      const result = capToolOutput(text);
      expect(result.text).toBe("a".repeat(limit - 1));
      expect(result.totalBytes).toBe(new TextEncoder().encode(text).length);
      expect(result.truncated).toBe(true);
    }
  });
});
