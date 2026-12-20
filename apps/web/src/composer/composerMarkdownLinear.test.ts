import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import { scanInlineChips, type InlineChipMatch } from "./composerMarkdownLinear";

const INLINE_CHIP_PATTERN =
  /(?<!!)\[((?:\\.|[^\]\n])+?)\]\(([^\s)\n]+)\)|(?:^|[\s(["'])(model:([A-Za-z0-9._-]+)\/([A-Za-z0-9._:@-]+))(?=$|[\s.,;:!?)}\]"'])|(?:^|[\s(["'])(\$([A-Za-z0-9][A-Za-z0-9._:-]*))(?=$|[\s.,;:!?)}\]"'])/g;

function originalMatches(text: string): InlineChipMatch[] {
  INLINE_CHIP_PATTERN.lastIndex = 0;
  const output: InlineChipMatch[] = [];
  let match: RegExpExecArray | null;
  while ((match = INLINE_CHIP_PATTERN.exec(text)) !== null) {
    const captures: Array<string | undefined> = [];
    for (let i = 1; i < match.length; i += 1) captures.push(match[i]);
    output.push({ full: match[0], captures, index: match.index });
  }
  INLINE_CHIP_PATTERN.lastIndex = 0;
  return output;
}

function comparable(matches: readonly InlineChipMatch[]): unknown {
  return matches.map((match) => ({
    full: match.full,
    captures: match.captures.map((capture) => capture ?? null),
    index: match.index,
  }));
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

function randomStrings(count = 700): string[] {
  const random = seededRandom(0xc41f);
  const chars = Array.from("[]()\\!model:$goat-/._:@abcABC019 \t\r\n.,;!?)}\"'🚀");
  const output: string[] = [];
  for (let caseIndex = 0; caseIndex < count; caseIndex += 1) {
    const length = Math.floor(random() * 48);
    let text = "";
    for (let i = 0; i < length; i += 1) text += chars[Math.floor(random() * chars.length)] ?? "";
    output.push(text);
  }
  return output;
}

describe("composer inline chip scanner", () => {
  it("keeps every match, offset and capture identical", () => {
    const vectors = [
      "",
      "[Thread: title](thread:abc)",
      "![image](path)",
      "!![not image](path)",
      "[a\\]b](href)",
      "[a\\]](href)",
      "[a\\\r](href)",
      "[a\\\n](href)",
      "[한글 🚀](경로)",
      "model:coding/gpt-6",
      "(model:coding/gpt-6)",
      "[model:coding/gpt-6]",
      "model:coding/gpt.[",
      "model:coding/gpt.[next",
      "model:coding/gpt..[next",
      "$goat-discipline",
      " '$goat:skill-name'",
      "$goat:skill.[",
      "$goat:skill.[next",
      "model:a/b $goat-docs [file](path)",
      "\r\nmodel:a/b\r$goat-docs",
      "[\\" + " \\".repeat(12),
      ...randomStrings(),
    ];
    for (const text of vectors) {
      expect(comparable(Array.from(scanInlineChips(text))), JSON.stringify(text)).toEqual(
        comparable(originalMatches(text)),
      );
    }
  });

  it("reuses suffix answers on the hostile ambiguous link label", () => {
    const text = "[\\" + " \\".repeat(32_499);
    expect(text).toHaveLength(65_000);
    const meter: LinearScanMeter = { steps: 0 };
    expect(Array.from(scanInlineChips(text, meter))).toEqual([]);
    expect(meter.steps).toBeGreaterThan(0);
    expect(meter.steps).toBeLessThanOrEqual(text.length * 8 + 8);
  });
});
