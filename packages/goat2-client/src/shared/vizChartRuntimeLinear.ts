import { isJsWhitespace, type LinearScanMeter } from "./linearText.ts";

const CDN_NEEDLES = [
  "cdn.jsdelivr.net/npm/chart.js",
  "cdnjs.cloudflare.com/ajax/libs/Chart.js",
  "unpkg.com/chart.js",
  "chart.js",
  "chart.umd.js",
  "chart.min.js",
  "chart.umd.min.js",
];

function asciiCaseEqualAt(text: string, literal: string, index: number): boolean {
  if (index < 0 || index + literal.length > text.length) return false;
  for (let offset = 0; offset < literal.length; offset += 1) {
    const ch = text.charAt(index + offset);
    const folded = ch >= "A" && ch <= "Z" ? ch.toLowerCase() : ch;
    const expected = literal.charAt(offset);
    const foldedExpected = expected >= "A" && expected <= "Z" ? expected.toLowerCase() : expected;
    if (folded !== foldedExpected) return false;
  }
  return true;
}

function word(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || (ch >= "0" && ch <= "9") || ch === "_";
}

/** One precomputed next-answer table per delimiter or literal family. */
class NextMatch {
  private readonly table: Int32Array;

  constructor(text: string, matches: (index: number) => boolean, meter: LinearScanMeter | undefined) {
    this.table = new Int32Array(text.length + 1);
    this.table[text.length] = -1;
    for (let index = text.length - 1; index >= 0; index -= 1) {
      if (meter) meter.steps += 1;
      this.table[index] = matches(index) ? index : (this.table[index + 1] ?? -1);
    }
  }

  next(from: number): number {
    return from < 0 || from >= this.table.length ? -1 : (this.table[from] ?? -1);
  }
}

export interface ExternalChartScriptRange {
  readonly start: number;
  readonly end: number;
}

/**
 * The original global external-script expression. Delimiters, CDN positions and valid src attributes are
 * precomputed once, so every nested '<script' retry costs a bounded number of table reads.
 */
export class ExternalChartScriptScanner {
  private readonly text: string;
  private readonly meter: LinearScanMeter | undefined;
  private readonly scriptStarts: NextMatch;
  private readonly tagEnds: NextMatch;
  private readonly doubleQuotes: NextMatch;
  private readonly singleQuotes: NextMatch;
  private readonly cdnStarts: NextMatch;
  private readonly validSrcEnd: Int32Array;
  private readonly nextValidSrc: Int32Array;

  constructor(text: string, meter?: LinearScanMeter) {
    this.text = text;
    this.meter = meter;
    this.scriptStarts = new NextMatch(
      text,
      (index) =>
        text.charAt(index) === "<" &&
        asciiCaseEqualAt(text, "<script", index) &&
        !word(text.charAt(index + 7)),
      meter,
    );
    this.tagEnds = new NextMatch(text, (index) => text.charAt(index) === ">", meter);
    this.doubleQuotes = new NextMatch(text, (index) => text.charAt(index) === '"', meter);
    this.singleQuotes = new NextMatch(text, (index) => text.charAt(index) === "'", meter);
    this.cdnStarts = new NextMatch(
      text,
      (index) => CDN_NEEDLES.some((needle) => asciiCaseEqualAt(text, needle, index)),
      meter,
    );
    this.validSrcEnd = new Int32Array(text.length + 1);
    for (let index = 0; index < text.length; index += 1) {
      if (meter) meter.steps += 1;
      if (
        !asciiCaseEqualAt(text, "src", index) ||
        word(text.charAt(index - 1))
      ) {
        continue;
      }
      let cursor = index + 3;
      while (isJsWhitespace(text.charAt(cursor))) cursor += 1;
      if (text.charAt(cursor) !== "=") continue;
      cursor += 1;
      while (isJsWhitespace(text.charAt(cursor))) cursor += 1;
      const quote = text.charAt(cursor);
      if (quote !== '"' && quote !== "'") continue;
      const quoteEnd = (quote === '"' ? this.doubleQuotes : this.singleQuotes).next(cursor + 1);
      if (quoteEnd < 0) continue;
      const cdn = this.cdnStarts.next(cursor + 1);
      if (cdn >= 0 && cdn < quoteEnd) this.validSrcEnd[index] = quoteEnd + 1;
    }
    this.nextValidSrc = new Int32Array(text.length + 1);
    this.nextValidSrc[text.length] = -1;
    for (let index = text.length - 1; index >= 0; index -= 1) {
      if (meter) meter.steps += 1;
      this.nextValidSrc[index] =
        (this.validSrcEnd[index] ?? 0) > 0 ? index : (this.nextValidSrc[index + 1] ?? -1);
    }
  }

  next(from: number): ExternalChartScriptRange | null {
    let cursor = Math.max(0, from);
    while (cursor < this.text.length) {
      if (this.meter) this.meter.steps += 1;
      const start = this.scriptStarts.next(cursor);
      if (start < 0) return null;
      const firstTagEnd = this.tagEnds.next(start + 7);
      if (firstTagEnd < 0) return null;
      const src = this.nextValidSrc[start + 7] ?? -1;
      if (src >= 0 && src < firstTagEnd) {
        const tagEnd = this.tagEnds.next(this.validSrcEnd[src] ?? firstTagEnd);
        if (tagEnd >= 0) {
          let closing = tagEnd + 1;
          while (isJsWhitespace(this.text.charAt(closing))) closing += 1;
          if (asciiCaseEqualAt(this.text, "</script>", closing)) {
            return { start, end: closing + "</script>".length };
          }
        }
      }
      cursor = start + 1;
    }
    return null;
  }
}

/** Replace every original external-script match with the empty string, preserving all other text. */
export function removeExternalChartScripts(html: string, meter?: LinearScanMeter): string {
  const scanner = new ExternalChartScriptScanner(html, meter);
  const parts: string[] = [];
  let consumed = 0;
  let from = 0;
  for (let match = scanner.next(from); match; match = scanner.next(from)) {
    parts.push(html.slice(consumed, match.start));
    consumed = match.end;
    from = match.end;
  }
  if (consumed === 0) return html;
  parts.push(html.slice(consumed));
  return parts.join("");
}
