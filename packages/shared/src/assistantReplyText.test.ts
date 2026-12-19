import { describe, expect, it } from "vite-plus/test";
import { JS_WHITESPACE, trimEdgeChars } from "@goat2/client/linear-text";

import { isSubstantiveAssistantReplyText, THIN_ASSISTANT_REPLY_CHARS } from "./assistantReplyText.ts";

// The same cases as crates/goat2-contracts/src/turn_item/assistant_reply.rs: one rule on the host and every client.
describe("isSubstantiveAssistantReplyText", () => {
  it("matches the original edge trim with bounded scanning", () => {
    const original = /^[\s\u0085\uFEFF]+|[\s\u0085\uFEFF]+$/g;
    const chars = `a#\r\n\u0085\ufeff ${JS_WHITESPACE}🙂`;
    let seed = 12345;
    const vectors = ["", "normal markdown", "\r\n", "\r", "\u0085🙂\ufeff", " ".repeat(65000) + "x"];
    for (let i = 0; i < 500; i++) {
      let value = "";
      for (let j = 0; j < 80; j++) {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        value += chars.charAt(seed % chars.length);
      }
      vectors.push(value);
    }
    for (const value of vectors) {
      const meter = { steps: 0 };
      expect(trimEdgeChars(value, `${JS_WHITESPACE}\u0085`, meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 2);
    }
  });
  it.each(["", "Done.", "Checking files.", "Answer before the steer", "1.5 seconds"])("%j is thin narration", (text) => {
    expect(isSubstantiveAssistantReplyText(text)).toBe(false);
  });

  it.each(["# Summary", "Done:\n- fixed a\n- fixed b", "  * nested", "+ plus", "1. first", "| a | b |", "```\ncode\n```"])(
    "%j is a substantive reply",
    (text) => {
      expect(isSubstantiveAssistantReplyText(text)).toBe(true);
    },
  );

  it("counts characters after trimming, from the shared threshold", () => {
    const edge = "x".repeat(THIN_ASSISTANT_REPLY_CHARS);
    expect(isSubstantiveAssistantReplyText(edge)).toBe(true);
    expect(isSubstantiveAssistantReplyText(edge.slice(1))).toBe(false);
    expect(isSubstantiveAssistantReplyText(`  ${edge.slice(1)}  `)).toBe(false);
  });

  it("trims next line and the byte order mark like the host rule, at both ends and at every line start", () => {
    const edge = "x".repeat(THIN_ASSISTANT_REPLY_CHARS);
    expect(isSubstantiveAssistantReplyText("\uFEFF# Summary")).toBe(true);
    expect(isSubstantiveAssistantReplyText("\u0085- item")).toBe(true);
    expect(isSubstantiveAssistantReplyText("Note:\n\uFEFF\u00851. first")).toBe(true);
    expect(isSubstantiveAssistantReplyText(`\uFEFF${edge.slice(1)}\u0085`)).toBe(false);
    expect(isSubstantiveAssistantReplyText("\uFEFF\u0085")).toBe(false);
  });

  it("breaks lines at \\n, \\r\\n and a lone \\r like the host rule", () => {
    expect(isSubstantiveAssistantReplyText("a\r# heading")).toBe(true);
    expect(isSubstantiveAssistantReplyText("Steps:\r1. first")).toBe(true);
    expect(isSubstantiveAssistantReplyText("a\r\n- item")).toBe(true);
    expect(isSubstantiveAssistantReplyText("a\rb")).toBe(false);
  });
});
