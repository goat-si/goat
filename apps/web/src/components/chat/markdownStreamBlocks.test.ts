import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import {
  EMPTY_FINISHED_MARKDOWN_BLOCKS,
  matchAtxHeading,
  splitStreamingMarkdownBlocks,
} from "./markdownStreamBlocks";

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

describe("splitStreamingMarkdownBlocks", () => {
  it("keeps finalized prefix blocks intact and reuses finishedBlocks identity when display math, directives, raw HTML, or duplicate headings arrive in the tail", () => {
    const step1 = splitStreamingMarkdownBlocks(
      "First paragraph.\n\nSecond paragraph.",
      EMPTY_FINISHED_MARKDOWN_BLOCKS,
    );
    expect(step1?.blocks).toEqual(["First paragraph.\n\n", "Second paragraph."]);
    expect(step1?.finishedBlocks).toEqual(["First paragraph.\n\n"]);

    // Mid-stream display math arrives after finalized paragraphs
    const mathOpen = splitStreamingMarkdownBlocks(
      "First paragraph.\n\nSecond paragraph.\n\n$$\n\\lambda = 1",
      step1?.finishedBlocks,
    );
    expect(mathOpen?.blocks).toEqual([
      "First paragraph.\n\n",
      "Second paragraph.\n\n",
      "$$\n\\lambda = 1",
    ]);
    const mathClosed = splitStreamingMarkdownBlocks(
      "First paragraph.\n\nSecond paragraph.\n\n$$\n\\lambda = 1\n$$\n\nAfter math.",
      mathOpen?.finishedBlocks,
    );
    expect(mathClosed?.blocks).toEqual([
      "First paragraph.\n\n",
      "Second paragraph.\n\n",
      "$$\n\\lambda = 1\n$$\n\nAfter math.",
    ]);
    // Finished prefix array identity is preserved across tail-only deltas (WeakMap cache hit).
    expect(mathClosed?.finishedBlocks).toBe(mathOpen?.finishedBlocks);

    // Mid-stream container directive `:::` keeps earlier paragraphs mounted
    const directive = splitStreamingMarkdownBlocks(
      "First paragraph.\n\nSecond paragraph.\n\n:::note\nBody\n\nMore\n:::",
      step1?.finishedBlocks,
    );
    expect(directive?.blocks).toEqual([
      "First paragraph.\n\n",
      "Second paragraph.\n\n",
      ":::note\nBody\n\nMore\n:::",
    ]);

    // Mid-stream raw HTML keeps earlier paragraphs mounted
    const rawHtml = splitStreamingMarkdownBlocks(
      "First paragraph.\n\nSecond paragraph.\n\n<details>\n<summary>Info</summary>\n\nBody\n</details>",
      step1?.finishedBlocks,
    );
    expect(rawHtml?.blocks).toEqual([
      "First paragraph.\n\n",
      "Second paragraph.\n\n",
      "<details>\n<summary>Info</summary>\n\nBody\n</details>",
    ]);

    // Duplicate heading slug in the tail keeps earlier blocks mounted
    const heading1 = splitStreamingMarkdownBlocks(
      "# Summary\n\nBody text.",
      EMPTY_FINISHED_MARKDOWN_BLOCKS,
    );
    expect(heading1?.blocks).toEqual(["# Summary\n\n", "Body text."]);
    const headingDup = splitStreamingMarkdownBlocks(
      "# Summary\n\nBody text.\n\n# Summary\n\nMore text.",
      heading1?.finishedBlocks,
    );
    expect(headingDup?.blocks).toEqual([
      "# Summary\n\n",
      "Body text.\n\n",
      "# Summary\n\nMore text.",
    ]);
  });

  it("safely falls back to full-document parse when a retroactive reference link definition or footnote affects an earlier block", () => {
    const withRef = splitStreamingMarkdownBlocks(
      "See [docs][d1].\n\nSecond paragraph.",
      EMPTY_FINISHED_MARKDOWN_BLOCKS,
    );
    expect(withRef?.blocks).toEqual(["See [docs][d1].\n\n", "Second paragraph."]);
    expect(
      splitStreamingMarkdownBlocks(
        "See [docs][d1].\n\nSecond paragraph.\n\n[d1]: https://example.com",
        withRef?.finishedBlocks,
      ),
    ).toBeNull();

    // Footnote call in block 0 + definition in tail
    const withFootnote = splitStreamingMarkdownBlocks(
      "Intro paragraph.\n\nSee note[^1].\n\n[^1]: Footnote body.",
      EMPTY_FINISHED_MARKDOWN_BLOCKS,
    );
    // Block 0 has no footnote call, so Block 0 stays finalized and the footnote pair stays in Block 1.
    expect(withFootnote?.blocks).toEqual([
      "Intro paragraph.\n\n",
      "See note[^1].\n\n[^1]: Footnote body.",
    ]);
    // When block 0 itself has a footnote call, fallback returns null so whole document resolves it.
    expect(
      splitStreamingMarkdownBlocks("See note[^1].\n\n[^1]: Footnote body."),
    ).toBeNull();
  });
});
