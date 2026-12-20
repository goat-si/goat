import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import { matchAtxHeading } from "./markdownStreamBlocks";

const ATX_HEADING_PATTERN =
  /^(?:[ \t]*(?:>|[-*+](?=[ \t])|\d{1,9}[.)](?=[ \t])))*[ \t]*#{1,6}(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;

function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return (state >>> 0) / 0x1_0000_0000;
  };
}

function randomStrings(count = 800): string[] {
  const random = seededRandom(0xa71c);
  const chars = Array.from(" >-*+.)0123456789#abc\t\r\n\u2028\u2029🚀");
  const output: string[] = [];
  for (let caseIndex = 0; caseIndex < count; caseIndex += 1) {
    const length = Math.floor(random() * 72);
    let text = "";
    for (let i = 0; i < length; i += 1) text += chars[Math.floor(random() * chars.length)] ?? "";
    output.push(text);
  }
  return output;
}

describe("matchAtxHeading", () => {
  it("keeps the original match and heading capture", () => {
    const vectors = [
      "",
      "#",
      "# ",
      "#    ",
      "# heading",
      "###### six",
      "####### seven",
      "# ###",
      "#  ###  ",
      "# foo ###  ",
      "# # #",
      "> - 2. ## hello ##  ",
      ">>>### 한글 🚀",
      "1) # ordered",
      "123456789. # nine",
      "1234567890. # ten",
      "-# no lookahead space",
      "# CRLF\r\n",
      "# lone CR\r",
      "# unicode\u2028line",
      ...randomStrings(),
    ];
    for (const line of vectors) {
      const original = ATX_HEADING_PATTERN.exec(line);
      const replacement = matchAtxHeading(line);
      expect(
        replacement
          ? { full: replacement.full, headingText: replacement.headingText ?? null, index: replacement.index }
          : null,
        JSON.stringify(line),
      ).toEqual(original ? { full: original[0], headingText: original[1] ?? null, index: original.index } : null);
    }
  });

  it("bounds work on a 65,000-character hostile heading", () => {
    const line = "# " + " ".repeat(64_998);
    const meter: LinearScanMeter = { steps: 0 };
    expect(matchAtxHeading(line, meter)?.headingText).toBe("");
    expect(meter.steps).toBeGreaterThan(0);
    expect(meter.steps).toBeLessThanOrEqual(line.length * 6 + 8);
  });
});
