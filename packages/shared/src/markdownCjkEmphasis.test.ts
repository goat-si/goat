import { describe, expect, it } from "vite-plus/test";
import { markdownWithCommonMarkCjkEmphasis } from "./markdownCjkEmphasis.ts";

describe("CommonMark CJK emphasis", () => {
  it("preserves text around multiple repaired spans", () => {
    expect(markdownWithCommonMarkCjkEmphasis("")).toBe("");
    const prefix = `${"x".repeat(100_000)}😀\ud800 `;
    expect(markdownWithCommonMarkCjkEmphasis(`${prefix}**한글(강조)**입니다`)).toBe(
      `${prefix}**한글(강조)\u2060**입니다`,
    );
  });
});
