import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import {
  lengthAfterTrimmingTrailingSpaces,
  removeHorizontalSpaceBeforeNewlines,
  wrapInlineMarker,
} from "./markdownClipboardLinear";

const INLINE_EDGES_RE = /^(\s*)([\s\S]*?)(\s*)$/;
const BEFORE_NEWLINE_RE = /[ \t]+(?=\n)/g;
const TRAILING_SPACES_RE = / +$/;

function originalWrap(content: string, marker: string): string {
  const match = INLINE_EDGES_RE.exec(content);
  const core = match?.[2] ?? "";
  if (!core) return content;
  return `${match?.[1] ?? ""}${marker}${core}${marker}${match?.[3] ?? ""}`;
}

function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return (state >>> 0) / 0x1_0000_0000;
  };
}

function randomStrings(alphabet: string, seed: number, count = 500): string[] {
  const random = seededRandom(seed);
  const chars = Array.from(alphabet);
  const output: string[] = [];
  for (let caseIndex = 0; caseIndex < count; caseIndex += 1) {
    const length = Math.floor(random() * 64);
    let text = "";
    for (let i = 0; i < length; i += 1) text += chars[Math.floor(random() * chars.length)] ?? "";
    output.push(text);
  }
  return output;
}

const vectors = [
  "",
  "plain markdown",
  "  **bold**  ",
  " \t\n한글 🚀\r\n ",
  "\r\n",
  "\r",
  "\u2028\u2029",
  " ".repeat(100),
  ...randomStrings(" ab\t\r\n\u2028\u2029\u00a0🚀", 0xc11b),
];

function metered(text: string, run: (meter: LinearScanMeter) => void): void {
  const meter: LinearScanMeter = { steps: 0 };
  run(meter);
  expect(meter.steps).toBeGreaterThan(0);
  expect(meter.steps).toBeLessThanOrEqual(text.length * 3 + 4);
}

describe("markdown clipboard linear scans", () => {
  it("preserves inline whitespace captures", () => {
    for (const text of vectors) {
      expect(wrapInlineMarker(text, "**"), JSON.stringify(text)).toBe(originalWrap(text, "**"));
    }
    const hostile = " ".repeat(65_000);
    metered(hostile, (meter) => {
      wrapInlineMarker(hostile, "**", meter);
    });
  });

  it("removes exactly the horizontal runs immediately before LF", () => {
    for (const text of vectors) {
      expect(removeHorizontalSpaceBeforeNewlines(text), JSON.stringify(text)).toBe(
        text.replace(BEFORE_NEWLINE_RE, ""),
      );
    }
    const hostile = " \t".repeat(32_500);
    metered(hostile, (meter) => {
      removeHorizontalSpaceBeforeNewlines(hostile, meter);
    });
  });

  it("returns the length after trimming ordinary trailing spaces", () => {
    for (const text of vectors) {
      expect(lengthAfterTrimmingTrailingSpaces(text), JSON.stringify(text)).toBe(
        text.replace(TRAILING_SPACES_RE, "").length,
      );
    }
    const hostile = " ".repeat(65_000);
    metered(hostile, (meter) => {
      lengthAfterTrimmingTrailingSpaces(hostile, meter);
    });
  });
});
