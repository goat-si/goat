import { describe, expect, it } from "vite-plus/test";
import { THREAD_LINK_PROTOCOLS } from "@goat2/contracts/legacyT3Names";
import { trimEndChars } from "@goat2/client/linear-text";

import { hasThreadLinkFootnote, ThreadLinkScanner } from "./threadLinkScanner.ts";

const THREAD_HREF = String.raw`(?:${THREAD_LINK_PROTOCOLS.join("|")}):\/\/v1\/`;
const LABEL = String.raw`[^[\]\n]*`;
const AFTER_QUOTE = String.raw`(?:(?<=>)[ \t]*)?`;
const OPENER_LIST_MARKERS = String.raw`(?:(?:[-*+]|\d{1,9}[.)])[ \t]{1,4}(?![ \t]))*`;
const fencedCode = (char: "`" | "~", name: string) => {
  const bq = `${name}Bq`;
  const info = char === "`" ? "[^`\\r\\n]*" : "[^\\r\\n]*";
  const closer = String.raw`[ \t]*\k<${bq}>${AFTER_QUOTE}\k<${name}>${char}*(?!${char})[ \t]*\r?$`;
  return String.raw`^[ \t]*${OPENER_LIST_MARKERS}(?<${bq}>(?:>(?:[ \t]*>)*)?)(?:(?<=>)[ \t]{0,4}(?![ \t])${OPENER_LIST_MARKERS})?(?<${name}>${char}{3,}(?!${char}))${info}(?=\r?$)(?:(?:\r\n?|\n)(?!${closer})[ \t]*\k<${bq}>[^\r\n]*)*(?:(?:\r\n?|\n)${closer})?`;
};
const ESCAPED_CHARACTER = String.raw`\\[!-/:-@[-\`{-~]`;
const LINK_PATTERNS = [
  String.raw`\[${LABEL}\]\((?:<(?<angleHref>${THREAD_HREF}[^\s<>]+)>|(?<href>${THREAD_HREF}[^\s>)]+))\)`,
  String.raw`\[${LABEL}\]\((?:<[^<>\n]*>|[^\s()]*(?:\([^\s()]*\)[^\s()]*)*)(?:[ \t]+(?:"[^"\n]*"|'[^'\n]*'))?\)`,
].join("|");
const THREAD_LINK = new RegExp(`${ESCAPED_CHARACTER}|${LINK_PATTERNS}`, "gm");
const THREAD_LINK_OUTSIDE_CODE = new RegExp(
  [
    ESCAPED_CHARACTER,
    fencedCode("`", "bt"),
    fencedCode("~", "tl"),
    String.raw`(?<spanTicks>\`+)`,
    LINK_PATTERNS,
  ].join("|"),
  "gm",
);
const FOOTNOTE = /\[\^[^\]\r\n]+\]/;

function expectedMatches(text: string, outsideCode: boolean) {
  const pattern = new RegExp(outsideCode ? THREAD_LINK_OUTSIDE_CODE : THREAD_LINK);
  return Array.from(text.matchAll(pattern), (match) => ({
    index: match.index,
    end: match.index + match[0].length,
    href: match.groups?.href,
    angleHref: match.groups?.angleHref,
    spanTicks: match.groups?.spanTicks,
  }));
}

function actualMatches(text: string, outsideCode: boolean, meter?: { steps: number }) {
  const scanner = new ThreadLinkScanner(text, outsideCode, THREAD_LINK_PROTOCOLS, meter);
  const matches = [];
  let from = 0;
  for (let match = scanner.next(from); match !== null; match = scanner.next(from)) {
    matches.push({
      index: match.index,
      end: match.end,
      href: match.href,
      angleHref: match.angleHref,
      spanTicks: match.spanTicks,
    });
    from = match.end;
  }
  return matches;
}

function vectors(): string[] {
  const atoms = [
    "[",
    "]",
    "(",
    ")",
    "<",
    ">",
    "\\",
    "`",
    "~",
    " ",
    "\t",
    "\r",
    "\n",
    "\u2028",
    "x",
    "🙂",
    "t3-thread://v1/",
    "goat-thread://v1/",
    "\"",
    "'",
  ];
  const out = [
    "",
    "normal text",
    "[old](goat-thread://v1/t1)",
    "[old](<t3-thread://v1/a b>)",
    "[x](https://e.test/a_(b) \"title\") [old](goat-thread://v1/t1)",
    "[x](destination )[old](goat-thread://v1/t1)",
    "[x](destination \"title\")[old](goat-thread://v1/t1)",
    "\\[old](goat-thread://v1/t1)",
    "```md\r\n[old](goat-thread://v1/t1)\r\n```\r\n",
    "> > ~~~\r>> [old](goat-thread://v1/t1)\r>>~~~\r",
    "1. >     ```md\n    >     [old](goat-thread://v1/t1)\n    >     ```",
  ];
  let seed = 0x7a11;
  for (let index = 0; index < 500; index += 1) {
    let value = "";
    const length = index % 75;
    for (let part = 0; part < length; part += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      value += atoms[seed % atoms.length] ?? "";
    }
    out.push(value);
  }
  return out;
}

describe("linear thread-link scanners", () => {
  it("matches THREAD_LINK and THREAD_LINK_OUTSIDE_CODE exactly", () => {
    for (const value of vectors()) {
      for (const outsideCode of [false, true]) {
        expect(actualMatches(value, outsideCode), `${outsideCode}: ${JSON.stringify(value)}`).toEqual(
          expectedMatches(value, outsideCode),
        );
      }
    }
  });

  it("bounds hostile link and fence scans by a constant number of steps per character", () => {
    const inputs = [
      "[".repeat(65_000),
      `[x](t3-thread://v1/${"!".repeat(65_000)}`,
      "[x](".repeat(6_500) + "x".repeat(45_500),
      "```\r" + "\n\r".repeat(32_400),
    ];
    for (const value of inputs) {
      for (const outsideCode of [false, true]) {
        const meter = { steps: 0 };
        actualMatches(value, outsideCode, meter);
        expect(meter.steps).toBeLessThanOrEqual(12 * value.length + 16);
      }
    }
  });

  it("matches the original footnote-reference test exactly", () => {
    for (const value of vectors()) {
      expect(hasThreadLinkFootnote(value), JSON.stringify(value)).toBe(FOOTNOTE.test(value));
    }
    const hostile = `[^${"x".repeat(65_000)}`;
    const meter = { steps: 0 };
    expect(hasThreadLinkFootnote(hostile, meter)).toBe(false);
    expect(meter.steps).toBeLessThanOrEqual(2 * hostile.length + 2);
  });

  it("matches the original code-line CR/LF trim with bounded scanning", () => {
    const original = /[\r\n]+$/u;
    for (const value of vectors()) {
      const meter = { steps: 0 };
      expect(trimEndChars(value, "\r\n", meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 1);
    }
    const hostile = "\n".repeat(65_000);
    const meter = { steps: 0 };
    expect(trimEndChars(hostile, "\r\n", meter)).toBe("");
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
  });
});
