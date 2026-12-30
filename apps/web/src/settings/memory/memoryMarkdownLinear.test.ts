import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import {
  matchHeadingLine as matchMemoryHeading,
  matchListItemLine as matchMemoryListItem,
  replaceMemoryImages,
  type LinearMarkdownMatch as LinearMemoryMatch,
  type LinearMarkdownReplacer as LinearMemoryReplacer,
} from "~/lib/markdownLinear.ts";

const IMAGE_RE = /!\[[^\]\n]*\]\([^)\n]*\)/g;
const LIST_ITEM_RE = /^(\s*)(?:([-*+])|(\d+)\.)\s+(.*)$/;
const HEADING_RE = /^(#{1,6})\s+(.*)$/;

type Matcher = (text: string, meter?: LinearScanMeter) => LinearMemoryMatch | null;

function regexMatch(pattern: RegExp, text: string): LinearMemoryMatch | null {
  const match = pattern.exec(text);
  return match ? { full: match[0], captures: match.slice(1), index: match.index } : null;
}

function comparable(match: LinearMemoryMatch | null): unknown {
  return match
    ? { full: match.full, captures: match.captures.map((capture) => capture ?? null), index: match.index }
    : null;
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

const sharedVectors = ["", "plain markdown", "\r\n", "\r", "한글 🚀", "\u2028", "\u2029"];

function expectAnchoredEquivalence(pattern: RegExp, matcher: Matcher, vectors: readonly string[]): void {
  for (const text of [...sharedVectors, ...vectors]) {
    expect(comparable(matcher(text)), JSON.stringify(text)).toEqual(comparable(regexMatch(pattern, text)));
  }
}

const encodingReplacer: LinearMemoryReplacer = (match) => `\u0000${JSON.stringify(comparable(match))}\u0000`;

function oracleReplace(pattern: RegExp, text: string, replacer: LinearMemoryReplacer): string {
  pattern.lastIndex = 0;
  let cursor = 0;
  let output = "";
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    output += text.slice(cursor, match.index);
    output += replacer({ full: match[0], captures: match.slice(1), index: match.index });
    cursor = match.index + match[0].length;
  }
  pattern.lastIndex = 0;
  return output + text.slice(cursor);
}

function expectImageEquivalence(vectors: readonly string[]): void {
  for (const text of [...sharedVectors, ...vectors]) {
    expect(replaceMemoryImages(text, encodingReplacer), JSON.stringify(text)).toBe(
      oracleReplace(IMAGE_RE, text, encodingReplacer),
    );
  }
}

function hostile(atom: string): string {
  return atom.repeat(Math.ceil(65_000 / atom.length)).slice(0, 65_000);
}

function expectLinearSteps(text: string, run: (meter: LinearScanMeter) => void): void {
  expect(text).toHaveLength(65_000);
  const meter: LinearScanMeter = { steps: 0 };
  run(meter);
  expect(meter.steps).toBeGreaterThan(0);
  expect(meter.steps).toBeLessThanOrEqual(text.length * 10 + 32);
}

describe("memory Markdown linear scanners", () => {
  it("replaces image syntax exactly while excluding LF from both fields", () => {
    expectImageEquivalence([
      "![alt](image.png)",
      "![]()",
      "![a]x![b](c)",
      "![a\nb](c)",
      "![a](b\nc)",
      "![a\rb](c\rd)",
      "![한글 🚀](경로)",
      "![unclosed](x",
      ...randomStrings("![]()abc \t\r\n\u00a0🚀", 0x710d, 800),
    ]);
    const input = hostile("![");
    expectLinearSteps(input, (meter) => replaceMemoryImages(input, encodingReplacer, meter));
  });

  it("matches list items with identical captures", () => {
    expectAnchoredEquivalence(LIST_ITEM_RE, matchMemoryListItem, [
      "- item",
      "  + item  ",
      "12. ordered",
      "001. ordered",
      "3. ",
      "3. \r",
      "3. \r\n",
      "3. \n\n",
      "3. 한글 🚀",
      ". no",
      "3 no",
      "3. two\nlines",
      ...randomStrings(" -*+.01239 \t\r\n\u2028\u2029abc\u00a0", 0x710e, 800),
    ]);
    const input = hostile(" \t");
    expectLinearSteps(input, (meter) => matchMemoryListItem(input, meter));
  });

  it("matches ATX headings with identical captures", () => {
    expectAnchoredEquivalence(HEADING_RE, matchMemoryHeading, [
      "# heading",
      "###### six",
      "####### seven",
      "# ",
      "# \r\n",
      "# \n\n",
      "## 한글 🚀",
      "# two\nlines",
      ...randomStrings("# \t\r\n\u2028\u2029abc\u00a0", 0x710f, 800),
    ]);
    const input = "# " + " ".repeat(64_998);
    expectLinearSteps(input, (meter) => matchMemoryHeading(input, meter));
  });
});
