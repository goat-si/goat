import { describe, expect, it } from "vitest";
import type { LinearScanMeter } from "@goat2/client/linear-text";
import {
  isSpeechTableSeparator,
  replaceSpeechAutolinks,
  replaceSpeechCodeSpans,
  replaceSpeechComments,
  replaceSpeechDisplayMath,
  replaceSpeechEmphasis,
  replaceSpeechFootnotes,
  replaceSpeechHtmlTags,
  replaceSpeechImages,
  replaceSpeechLinks,
  replaceSpeechReferenceLinks,
  replaceSpeechScriptStyles,
  type LinearSpeechMatch,
  type LinearSpeechReplacer,
} from "./markdownSpeechLinear.ts";

const TABLE_SEPARATOR_RE = /^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/;
const CODE_SPAN_RE = /(`+)([^`]+?)\1/g;
const COMMENT_RE = /<!--[\s\S]*?-->/g;
const SCRIPT_STYLE_RE = /<(script|style)\b[^>]*>[\s\S]*?<\/\1>/gi;
const IMAGE_RE = /!\[([^\]]*)\]\([^)]*\)/g;
const LINK_RE = /\[([^\]]+)\]\([^)]*\)/g;
const REFERENCE_LINK_RE = /\[([^\]]+)\]\[[^\]]*\]/g;
const AUTOLINK_RE = /<https?:\/\/[^>\s]+>/gi;
const FOOTNOTE_RE = /\[\^[^\]]+\]/g;
const HTML_TAG_RE = /<\/?[A-Za-z][^>]*>/g;
const EMPHASIS_RE = /(\*\*|__|~~)(.*?)\1/g;
const DISPLAY_MATH_RE = /\$\$[\s\S]*?\$\$/g;

type Scanner = (text: string, replacer: LinearSpeechReplacer, meter?: LinearScanMeter) => string;

function comparable(match: LinearSpeechMatch): unknown {
  return { full: match.full, captures: match.captures, index: match.index };
}

const encodingReplacer: LinearSpeechReplacer = (match) => `\u0000${JSON.stringify(comparable(match))}\u0000`;

function oracleReplace(pattern: RegExp, text: string, replacer: LinearSpeechReplacer): string {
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
    const length = Math.floor(random() * 60);
    let text = "";
    for (let i = 0; i < length; i += 1) text += chars[Math.floor(random() * chars.length)] ?? "";
    output.push(text);
  }
  return output;
}

const sharedVectors = ["", "plain markdown", "\r\n", "\r", "한글 🚀", "\u2028", "\u2029"];

function expectEquivalence(pattern: RegExp, scanner: Scanner, vectors: readonly string[]): void {
  for (const text of [...sharedVectors, ...vectors]) {
    expect(scanner(text, encodingReplacer), JSON.stringify(text)).toBe(oracleReplace(pattern, text, encodingReplacer));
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
  expect(meter.steps).toBeLessThanOrEqual(text.length * 40 + 64);
}

describe("markdown speech linear scanners", () => {
  it("matches table separators exactly", () => {
    const vectors = [
      "| --- | --- |",
      " --- | :---: ",
      "---",
      "---|",
      "|---|---|",
      "| -- | --- |",
      "\t| --- | --- |\r\n",
      ...randomStrings(" \t\r\n|:-a\u00a0", 0x7101),
    ];
    for (const text of [...sharedVectors, ...vectors]) {
      expect(isSpeechTableSeparator(text), JSON.stringify(text)).toBe(TABLE_SEPARATOR_RE.test(text));
    }
    const input = hostile(" \t|:-");
    expectLinearSteps(input, (meter) => isSpeechTableSeparator(input, meter));
  });

  it("replaces code spans with identical matches and captures", () => {
    expectEquivalence(CODE_SPAN_RE, replaceSpeechCodeSpans, [
      "`code` and ``two``",
      "``x`",
      "`x``",
      "```x`` and ```x````",
      "`` ` ``",
      "`\r\n`",
      "`한글 🚀`",
      "`".repeat(80),
      ...randomStrings("`abc \t\r\n🚀", 0x7102, 800),
    ]);
    const input = hostile("`a");
    expectLinearSteps(input, (meter) => replaceSpeechCodeSpans(input, encodingReplacer, meter));
  });

  it("replaces HTML comments exactly", () => {
    expectEquivalence(COMMENT_RE, replaceSpeechComments, [
      "a<!-- hidden -->b",
      "<!-- one <!-- two --> tail -->",
      "<!-- unclosed",
      "<!--\r\n-->🇰🇷",
      ...randomStrings("<!->abc \t\r\n🚀", 0x7103),
    ]);
    const input = hostile("<!--");
    expectLinearSteps(input, (meter) => replaceSpeechComments(input, encodingReplacer, meter));
  });

  it("replaces script and style blocks exactly, including failed earlier openers", () => {
    expectEquivalence(SCRIPT_STYLE_RE, replaceSpeechScriptStyles, [
      "<script>alert(1)</script>",
      "<ScRiPt x='>'>한글</sCrIpT>",
      "<script>x</style><style>y</style>",
      "<script>unclosed<style>ok</style>",
      "<scripture>no</scripture>",
      "<script/x>ok</script>",
      "<style>\r\n</STYLE>",
      ...randomStrings("<>/scriptyleSCRIPTYLE abc09_\t\r\n🚀", 0x7104, 700),
    ]);
    const input = hostile("<script>");
    expectLinearSteps(input, (meter) => replaceSpeechScriptStyles(input, encodingReplacer, meter));
  });

  it("replaces images with identical alt captures", () => {
    expectEquivalence(IMAGE_RE, replaceSpeechImages, [
      "![alt](image.png)",
      "![]()",
      "![a]x![b](c)",
      "![a\r\nb](c\r\nd)",
      "![한글 🚀](경로)",
      "![unclosed](x",
      ...randomStrings("![]()abc \t\r\n🚀", 0x7105),
    ]);
    const input = hostile("![");
    expectLinearSteps(input, (meter) => replaceSpeechImages(input, encodingReplacer, meter));
  });

  it("replaces inline links with identical label captures", () => {
    expectEquivalence(LINK_RE, replaceSpeechLinks, [
      "[label](https://example.com)",
      "[](empty label)",
      "[label]()",
      "[a]x[b](c)",
      "![image](alt-is-label)",
      "[한글 🚀](경로)",
      ...randomStrings("![]()abc \t\r\n🚀", 0x7106),
    ]);
    const input = hostile("[");
    expectLinearSteps(input, (meter) => replaceSpeechLinks(input, encodingReplacer, meter));
  });

  it("replaces reference links with identical label captures", () => {
    expectEquivalence(REFERENCE_LINK_RE, replaceSpeechReferenceLinks, [
      "[label][ref]",
      "[label][]",
      "[][ref]",
      "[a]x[b][c]",
      "[a[b]][ref]",
      "[한글 🚀][참조]",
      ...randomStrings("[]abc \t\r\n🚀", 0x7107),
    ]);
    const input = hostile("[");
    expectLinearSteps(input, (meter) => replaceSpeechReferenceLinks(input, encodingReplacer, meter));
  });

  it("replaces autolinks exactly with JavaScript whitespace semantics", () => {
    expectEquivalence(AUTOLINK_RE, replaceSpeechAutolinks, [
      "<http://example.com>",
      "<HTTPS://example.com/a?b=c>",
      "<http://>",
      "<http://two words>",
      "<http://a\u00a0>",
      "<http://한글🚀>",
      ...randomStrings("<>/:httpsHTTPabc \t\r\n\u00a0🚀", 0x7108),
    ]);
    const input = hostile("<http://x >");
    expectLinearSteps(input, (meter) => replaceSpeechAutolinks(input, encodingReplacer, meter));
  });

  it("replaces footnote references exactly", () => {
    expectEquivalence(FOOTNOTE_RE, replaceSpeechFootnotes, [
      "[^note]",
      "[^two words]",
      "[^]",
      "[^a\r\nb]",
      "[^한글🚀]",
      ...randomStrings("[^]abc! \t\r\n🚀", 0x7109),
    ]);
    const input = hostile("[^");
    expectLinearSteps(input, (meter) => replaceSpeechFootnotes(input, encodingReplacer, meter));
  });

  it("replaces remaining HTML tags exactly", () => {
    expectEquivalence(HTML_TAG_RE, replaceSpeechHtmlTags, [
      "<ReadAloudButton />",
      "</div>",
      "<a href='x'>",
      "<1>",
      "<한글>",
      "<a\r\n>",
      ...randomStrings("<>/abAB09_-\"' \t\r\n🚀", 0x710a),
    ]);
    const input = hostile("<a>");
    expectLinearSteps(input, (meter) => replaceSpeechHtmlTags(input, encodingReplacer, meter));
  });

  it("replaces paired emphasis with identical captures and line boundaries", () => {
    expectEquivalence(EMPHASIS_RE, replaceSpeechEmphasis, [
      "**bold** __under__ ~~strike~~",
      "****",
      "***",
      "**a\n**",
      "**a\r**",
      "**a\u2028**",
      "__한글 🚀__",
      "**a__b**c__",
      ...randomStrings("*_~abc \t\r\n\u2028\u2029🚀", 0x710b, 800),
    ]);
    const input = hostile("**\n");
    expectLinearSteps(input, (meter) => replaceSpeechEmphasis(input, encodingReplacer, meter));
  });

  it("replaces display math exactly, including the Hermes hostile dollar run", () => {
    expectEquivalence(DISPLAY_MATH_RE, replaceSpeechDisplayMath, [
      "$$x+y$$",
      "$$$$",
      "$$$",
      "$$a$$b$$c$$",
      "$$\r\n한글🚀$$",
      "$$unclosed",
      ...randomStrings("$abc \t\r\n🚀", 0x710c),
    ]);
    const input = "$".repeat(65_000);
    expectLinearSteps(input, (meter) => replaceSpeechDisplayMath(input, encodingReplacer, meter));
    expect(replaceSpeechDisplayMath(input + "\u0001", () => " ")).toBe(" ".repeat(65_000 / 4) + "\u0001");
  });
});
