import { describe, expect, it } from "vite-plus/test";
import { matchShapes, seededTextCases } from "./linearRegexTestSupport";
import {
  escapeMarkdownLinkLabel,
  htmlAttributeValue,
  htmlTagMatches,
  tableContinuation,
  trailingImageGap,
} from "./markdownLinear";

const ORIGINAL_HTML = /<!--[\s\S]*?-->|<\/?[a-z](?:[^>"']|"[^"]*"|'[^']*')*>/gi;
const ORIGINAL_ATTRIBUTE = /([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/g;
const ORIGINAL_LABEL = /(`+)[\s\S]*?\1|\\*[[\]]/g;
const ORIGINAL_TRAILING_SLASHES = /\\+$/;
const ORIGINAL_CONTINUATION = /^([ \t>]*)([^\r\n]*)(\r\n|\r|\n)([ \t>]*)/;
const ORIGINAL_IMAGE_GAP = /[ \t]*(?:\\?(?:\r\n?|\n)[ \t]*)?$/;

function originalAttribute(tag: string, name: string): string | null {
  for (const match of tag.matchAll(ORIGINAL_ATTRIBUTE)) {
    if (match[1]?.toLowerCase() === name) return match[2] ?? match[3] ?? match[4] ?? "";
  }
  return null;
}

function originalEscape(text: string): string {
  return text
    .replace(ORIGINAL_LABEL, (match) =>
      match.startsWith("`") || match.length % 2 === 0
        ? match
        : `${match.slice(0, -1)}\\${match.slice(-1)}`,
    )
    .replace(ORIGINAL_TRAILING_SLASHES, (slashes) => (slashes.length % 2 ? `${slashes}\\` : slashes));
}

describe("linear Markdown scans", () => {
  it("preserves HTML matches and captures on fixed and seeded inputs", () => {
    const fixed = [
      "", "plain", "<a>", "</A>", "<a href='x'>text</a>", '<a title="x>y">',
      "<!-- comment --><br>", "<!-- a <!-- b --> <i>", "<!-- unclosed <b>",
      "<a\"unclosed <b>", "<a 'unclosed <b>", "<a <b>", "<1> <a", "<a\r\nattr=\"x\">",
      "<한글>", "<a 💡>", "<<a>>", "<!-->", "<!---->",
    ];
    const seeded = seededTextCases(0x4174a6c, "<>'\"/!?=-abcXYZ09 _\t\r\n💡", 600);
    for (const text of [...fixed, ...seeded]) {
      expect(matchShapes(htmlTagMatches(text)), JSON.stringify(text)).toEqual(
        matchShapes(text.matchAll(ORIGINAL_HTML)),
      );
    }
  });

  it("bounds HTML matching on nested opening tags and comments", () => {
    for (const text of ["<a".repeat(32_500), "<!--".repeat(16_250), "<a'".repeat(21_667)]) {
      const meter = { steps: 0 };
      htmlTagMatches(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(4 * text.length + 16);
    }
  });

  it("returns the original raw attribute value", () => {
    const fixed = [
      "", "<a>", '<a href="https://example.com">', "<a HREF='x'>", "<a href=x>",
      "<a href=>", "<a href = value>", "<a href\u00a0=\u2028value>", "<a href=''>",
      '<a href="unterminated>', "<a href='unterminated>", "<a nope=x href=y>",
      "<a data:x=1 href=z>", "<a href = 'a > b'>", "<a href=a&b>", "<a href=\"\">",
    ];
    const seeded = seededTextCases(0xa7731b, "<>= '\"hrefnopeABC09_:\t\r\n\u00a0", 500);
    for (const text of [...fixed, ...seeded]) {
      expect(htmlAttributeValue(text, "href"), JSON.stringify(text)).toBe(originalAttribute(text, "href"));
    }
    const meter = { steps: 0 };
    const hostile = "a".repeat(65_000);
    htmlAttributeValue(hostile, "href", meter);
    expect(meter.steps).toBeLessThanOrEqual(8 * hostile.length + 16);
  });

  it("preserves code spans and link-label backslash parity", () => {
    const fixed = [
      "", "plain", "[x]", "\\[x]", "\\\\[x]", "]\\[", "`[x]`", "`a` [b]",
      "``a` [b]``", "``a```[b]", "` [x]", "`` ` [x]", "``x` [y]", "```x`` [y] `",
      "`x`` [y]", "``x```y` [z]", "abc\\", "abc\\\\", "`x`\\", "`[x]",
      "````]`", "``]", "```]``", "` [x]`",
      "`a`[b]`c`[d]", "`` ` `` ` [x]", "\r\n`한글[𠮷]`\\[x]",
    ];
    const seeded = seededTextCases(0xc0de5, "`[]\\abc  \t\r\n한", 1_000, 80);
    for (const text of [...fixed, ...seeded]) {
      expect(escapeMarkdownLinkLabel(text), JSON.stringify(text)).toBe(originalEscape(text));
    }
  });

  it("bounds code-span and bracket scans on hostile runs", () => {
    const decreasing = Array.from({ length: 360 }, (_, index) => "`".repeat(360 - index) + "[").join("");
    for (const text of ["`".repeat(65_000), "`a".repeat(32_500), "[".repeat(65_000), decreasing, "\\".repeat(65_000)]) {
      const meter = { steps: 0 };
      escapeMarkdownLinkLabel(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(10 * text.length + 16);
    }
  });

  it("reads table continuation captures without a suffix slice", () => {
    const fixed = [
      "", "no newline", "header\n>> next", "> header\r\n >next", "\t>h\r>>x", ">>\n",
      "prefix >h\n\t> next", "한글\r다음", "a\n>>b\nc",
    ];
    const seeded = seededTextCases(0x7ab1e, "> \t\r\nabc|한", 500);
    for (const source of [...fixed, ...seeded]) {
      for (const start of [0, Math.floor(source.length / 2), source.length]) {
        const original = ORIGINAL_CONTINUATION.exec(source.slice(start));
        const expected = original
          ? [original[1] ?? "", original[2] ?? "", original[3] ?? "", original[4] ?? ""]
          : null;
        expect(tableContinuation(source, start), JSON.stringify([source, start])).toEqual(expected);
      }
    }
    const meter = { steps: 0 };
    const hostile = ">".repeat(65_000) + "x\n>";
    tableContinuation(hostile, 0, meter);
    expect(meter.steps).toBeLessThanOrEqual(4 * hostile.length + 16);
  });

  it("returns the original trailing image gap", () => {
    const fixed = [
      "", "x", "x  ", "x\n", "x\r", "x\r\n", "x\\\n  ", "x  \\\r\n\t", "x\n\n",
      "x \n y  ", "  \\\r", "\t\r\n  ", "한글\\\n",
    ];
    const seeded = seededTextCases(0x6a9, "x \\t\r\n", 500);
    for (const text of [...fixed, ...seeded]) {
      expect(trailingImageGap(text), JSON.stringify(text)).toBe(ORIGINAL_IMAGE_GAP.exec(text)?.[0] ?? "");
    }
    for (const hostile of ["x" + " ".repeat(65_000), " ".repeat(65_000) + "\\\n "]) {
      const meter = { steps: 0 };
      trailingImageGap(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(4 * hostile.length + 16);
    }
  });
});
