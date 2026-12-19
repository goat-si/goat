import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import {
  isTableSeparatorLine,
  matchHeadingLine,
  matchListItemLine,
  matchTaskItemLine,
  replaceFootnotes,
  replaceImages,
  replaceLinkedImages,
  replaceMarkdownLinks,
  replaceRawInlineHtml,
  type LinearMarkdownMatch,
  type LinearMarkdownReplacer,
} from "./markdownWysiwygLinear";

const TABLE_SEPARATOR_RE = /^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)*\|?\s*$/;
const TASK_ITEM_RE = /^(\s*)[-*+]\s+\[([ xX])\]\s+(.*)$/;
const LIST_ITEM_RE = /^(\s*)(?:([-*+])|(\d+)\.)\s+(.*)$/;
const LINKED_IMAGE_RE = /\[!\[[^\]]*\]\([^)\n]+\)\]\([^)\s\n]+\)/g;
const IMAGE_RE = /!\[[^\]]*\]\([^)\n]+\)/g;
const FOOTNOTE_RE = /\[\^[^\]\s]+\]/g;
const RAW_HTML_RE = /<[a-zA-Z][\w-]*(?:\s[^>\n]*)?>[^<\n]*<\/[a-zA-Z][\w-]*>|<[a-zA-Z][\w-]*(?:\s[^>\n]*)?\s*\/>/g;
const LINK_RE = /\[([^\]\n]+)\]\(([^)\s\n]+)\)/g;
const HEADING_RE = /^(#{1,6})\s+(.*)$/;

function regexMatch(pattern: RegExp, text: string): LinearMarkdownMatch | null {
  const match = pattern.exec(text);
  if (!match) return null;
  const captures: Array<string | undefined> = [];
  for (let i = 1; i < match.length; i += 1) captures.push(match[i]);
  return { full: match[0], captures, index: match.index };
}

function comparable(match: LinearMarkdownMatch | null): unknown {
  return match
    ? {
        full: match.full,
        captures: match.captures.map((capture) => capture ?? null),
        index: match.index,
      }
    : null;
}

function oracleReplace(
  pattern: RegExp,
  text: string,
  replacer: LinearMarkdownReplacer,
): string {
  pattern.lastIndex = 0;
  let cursor = 0;
  let output = "";
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    const captures: Array<string | undefined> = [];
    for (let i = 1; i < match.length; i += 1) captures.push(match[i]);
    output += text.slice(cursor, match.index);
    output += replacer({ full: match[0], captures, index: match.index });
    cursor = match.index + match[0].length;
  }
  pattern.lastIndex = 0;
  return output + text.slice(cursor);
}

const encodingReplacer: LinearMarkdownReplacer = (match) =>
  `\u0000${JSON.stringify(comparable(match))}\u0000`;

function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return (state >>> 0) / 0x1_0000_0000;
  };
}

function randomStrings(alphabet: string, seed: number, count = 400): string[] {
  const random = seededRandom(seed);
  const chars = Array.from(alphabet);
  const output: string[] = [];
  for (let caseIndex = 0; caseIndex < count; caseIndex += 1) {
    const length = Math.floor(random() * 54);
    let text = "";
    for (let i = 0; i < length; i += 1) {
      text += chars[Math.floor(random() * chars.length)] ?? "";
    }
    output.push(text);
  }
  return output;
}

const sharedVectors = ["", "plain markdown", "\r\n", "\r", "한글 🚀", "\u2028", "\u2029"];

function expectAnchoredEquivalence(
  pattern: RegExp,
  replacement: (text: string) => LinearMarkdownMatch | null,
  vectors: readonly string[],
): void {
  for (const text of [...sharedVectors, ...vectors]) {
    expect(comparable(replacement(text)), JSON.stringify(text)).toEqual(comparable(regexMatch(pattern, text)));
  }
}

function expectReplacementEquivalence(
  pattern: RegExp,
  replacement: (text: string, replacer: LinearMarkdownReplacer) => string,
  vectors: readonly string[],
): void {
  for (const text of [...sharedVectors, ...vectors]) {
    expect(replacement(text, encodingReplacer), JSON.stringify(text)).toBe(
      oracleReplace(pattern, text, encodingReplacer),
    );
  }
}

function expectLinearSteps(text: string, run: (meter: LinearScanMeter) => void): void {
  const meter: LinearScanMeter = { steps: 0 };
  run(meter);
  expect(meter.steps).toBeGreaterThan(0);
  expect(meter.steps).toBeLessThanOrEqual(text.length * 8 + 16);
}

describe("markdown WYSIWYG linear scanners", () => {
  it("matches table separators exactly", () => {
    const vectors = [
      "| --- | --- |",
      " :---: | ---: | ",
      "---",
      "|| --- ||",
      "| -- | --- |",
      "\t| --- |\r\n",
      " ".repeat(100) + "| --- |",
      ...randomStrings(" \t\r\n|:-a\u00a0", 0x51a7),
    ];
    for (const text of [...sharedVectors, ...vectors]) {
      expect(isTableSeparatorLine(text), JSON.stringify(text)).toBe(TABLE_SEPARATOR_RE.test(text));
    }
    expectLinearSteps(" ".repeat(32_500) + "| --- |" + " ".repeat(32_490), (meter) => {
      isTableSeparatorLine(" ".repeat(32_500) + "| --- |" + " ".repeat(32_490), meter);
    });
  });

  it("matches task items with identical captures", () => {
    const vectors = [
      "- [ ] task",
      "\t* [X] done  ",
      "+ [x]",
      "- [ ] ",
      "- [ ] \r\n",
      "- [ ] 한글 🚀",
      "- [y] no",
      "- [ ] two\nlines",
      " ".repeat(100) + "- [ ] ",
      ...randomStrings(" -*+[ ]xX\t\r\nabc\u00a0", 0x51a8),
    ];
    expectAnchoredEquivalence(TASK_ITEM_RE, matchTaskItemLine, vectors);
    const hostile = " \t".repeat(32_497) + "- [ ] ";
    expectLinearSteps(hostile, (meter) => {
      matchTaskItemLine(hostile, meter);
    });
  });

  it("matches list items with identical captures", () => {
    const vectors = [
      "- item",
      "  + item  ",
      "12. ordered",
      "001. ordered",
      "3. ",
      "3. \r",
      "3. 한글 🚀",
      ". no",
      "3 no",
      "3. two\nlines",
      ...randomStrings(" -*+.01239 \t\r\nabc\u00a0", 0x51a9),
    ];
    expectAnchoredEquivalence(LIST_ITEM_RE, matchListItemLine, vectors);
    const hostile = "123456789. " + " ".repeat(64_989);
    expectLinearSteps(hostile, (meter) => {
      matchListItemLine(hostile, meter);
    });
  });

  it("matches ATX heading lines with identical captures", () => {
    const vectors = [
      "# heading",
      "###### six",
      "####### seven",
      "# ",
      "# \r\n",
      "## 한글 🚀",
      "# two\nlines",
      ...randomStrings("# \t\r\nabc\u00a0", 0x51aa),
    ];
    expectAnchoredEquivalence(HEADING_RE, matchHeadingLine, vectors);
    const hostile = "# " + " ".repeat(64_998);
    expectLinearSteps(hostile, (meter) => {
      matchHeadingLine(hostile, meter);
    });
  });

  it("replaces linked images exactly", () => {
    const vectors = [
      "[![alt](image.png)](https://example.com)",
      "x [![한글 🚀](img)] tail",
      "[![alt](img)](href with space)",
      "[![alt](img\n)](href)",
      "[![]()]()",
      "[![" + "[".repeat(30),
      ...randomStrings("[![]( )]abc\t\r\n\u00a0🚀", 0x51ab),
    ];
    expectReplacementEquivalence(LINKED_IMAGE_RE, replaceLinkedImages, vectors);
    const hostile = "[![" + "[!".repeat(21_666) + "\n".repeat(13);
    expectLinearSteps(hostile, (meter) => {
      replaceLinkedImages(hostile, encodingReplacer, meter);
    });
  });

  it("replaces images exactly", () => {
    const vectors = [
      "![alt](image.png)",
      "![]x",
      "![](image.png)",
      "![alt](image\n.png)",
      "![한글 🚀](이미지.png)",
      "![" + "[".repeat(30),
      ...randomStrings("![]( )abc\t\r\n\u00a0🚀", 0x51ac),
    ];
    expectReplacementEquivalence(IMAGE_RE, replaceImages, vectors);
    const hostile = "![".repeat(32_500);
    expectLinearSteps(hostile, (meter) => {
      replaceImages(hostile, encodingReplacer, meter);
    });
  });

  it("replaces footnotes exactly", () => {
    const vectors = [
      "[^note]",
      "[^한글🚀]",
      "[^]",
      "[^two words]",
      "[^note\n]",
      "[^" + "!".repeat(30),
      ...randomStrings("[^]abc! \t\r\n\u00a0🚀", 0x51ad),
    ];
    expectReplacementEquivalence(FOOTNOTE_RE, replaceFootnotes, vectors);
    const hostile = "[^".repeat(32_500);
    expectLinearSteps(hostile, (meter) => {
      replaceFootnotes(hostile, encodingReplacer, meter);
    });
  });

  it("replaces raw inline HTML exactly, including alternation priority", () => {
    const vectors = [
      "<kbd>⌘K</kbd>",
      "<sup class=\"x\">1</different>",
      "<br/>",
      "<br />",
      "<br />tail</other>",
      "<a x>body</b>",
      "<a x>bo<dy</b>",
      "<a x>bo\n</b>",
      "<한글>no</한글>",
      "<a " + " ".repeat(30),
      ...randomStrings("<>/abAB09_-\"' \t\r\n🚀", 0x51ae, 600),
    ];
    expectReplacementEquivalence(RAW_HTML_RE, replaceRawInlineHtml, vectors);
    const hostile = "<a ".repeat(21_666) + "ab";
    expectLinearSteps(hostile, (meter) => {
      replaceRawInlineHtml(hostile, encodingReplacer, meter);
    });
  });

  it("replaces Markdown links with identical captures", () => {
    const vectors = [
      "[label](https://example.com)",
      "[한글 🚀](경로)",
      "[](empty)",
      "[label]()",
      "[label](two words)",
      "[label\n](href)",
      "[a][b](c)",
      "[" + "\r".repeat(30),
      ...randomStrings("[]( )abc\t\r\n\u00a0🚀", 0x51af),
    ];
    expectReplacementEquivalence(LINK_RE, replaceMarkdownLinks, vectors);
    const hostile = "[".repeat(65_000);
    expectLinearSteps(hostile, (meter) => {
      replaceMarkdownLinks(hostile, encodingReplacer, meter);
    });
  });
});
