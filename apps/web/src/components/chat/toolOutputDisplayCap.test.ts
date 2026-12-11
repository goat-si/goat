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
  it("drops an escape sequence cut by the boundary from the start of the tail", () => {
    for (const sequence of ["\u001b[0;31m", "\u001b]8;;x\u0007", "\u001b]8;;x\u001b\\"]) {
      for (let kept = 1; kept < sequence.length; kept++) {
        const tail = "a".repeat(limit - kept - 1) + "Z";
        const result = capToolOutput("z".repeat(16) + sequence + tail);
        expect(result.truncated).toBe(true);
        expect(result.text === tail, JSON.stringify([sequence, kept, result.text.slice(0, 12)])).toBe(true);
      }
    }
  });
  it("keeps a tail that starts at a whole escape sequence or after a finished one", () => {
    const start = "\u001b[0;31m" + "a".repeat(limit - 7);
    expect(capToolOutput("zz" + start).text).toBe(start);
    const after = "b".repeat(limit);
    expect(capToolOutput("\u001b[0m" + after).text).toBe(after);
  });
});
