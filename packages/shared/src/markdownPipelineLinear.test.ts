import { describe, expect, it } from "vite-plus/test";
import { trimEndChars } from "@goat2/client/linear-text";

import { trimTrailingMarkdownLineBreak } from "./markdownPipelineLinear.ts";

function vectors(atoms: readonly string[]): string[] {
  const out = ["", "normal markdown", "\r\n", "\r", "🙂", "\u2028\u2029"];
  let seed = 0x4d44;
  for (let index = 0; index < 500; index += 1) {
    let value = "";
    for (let part = 0; part < 100; part += 1) {
      seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
      value += atoms[seed % atoms.length] ?? "";
    }
    out.push(value);
  }
  return out;
}

describe("linear markdown pipeline replacements", () => {
  it("matches the original trailing comma trim", () => {
    const original = /,+$/;
    for (const value of vectors([",", "x", " ", "\r\n", "🙂"])) {
      const meter = { steps: 0 };
      expect(trimEndChars(value, ",", meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 1);
    }
    const hostile = ",".repeat(65_000);
    const meter = { steps: 0 };
    expect(trimEndChars(hostile, ",", meter)).toBe("");
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
  });

  it("matches the original trailing Markdown line break, including CRLF and lone CR", () => {
    const original = /[ \t]*(?:\r\n|\r|\n)[ \t]*$/;
    for (const value of vectors([" ", "\t", "\r", "\n", "x", "🙂", "\u2028"])) {
      const meter = { steps: 0 };
      expect(trimTrailingMarkdownLineBreak(value, meter), JSON.stringify(value)).toBe(
        value.replace(original, ""),
      );
      expect(meter.steps).toBeLessThanOrEqual(value.length + 2);
    }
    const hostile = " ".repeat(65_000);
    const meter = { steps: 0 };
    expect(trimTrailingMarkdownLineBreak(hostile, meter)).toBe(hostile);
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
  });

  it("matches the original trailing script punctuation trim", () => {
    const original = /[!"'*,.:;?_~]+$/;
    const punctuation = "!\"'*,.:;?_~";
    for (const value of vectors([...punctuation, "x", "\r", "🙂"])) {
      const meter = { steps: 0 };
      expect(trimEndChars(value, punctuation, meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 1);
    }
    const hostile = "!".repeat(65_000);
    const meter = { steps: 0 };
    expect(trimEndChars(hostile, punctuation, meter)).toBe("");
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
  });
});
