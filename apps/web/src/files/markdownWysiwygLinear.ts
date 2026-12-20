import {
  isJsWhitespace,
  leadingRunEnd,
  NextCharIndex,
  trailingRunStart,
  type LinearScanMeter,
} from "@goat2/client/linear-text";

export interface LinearMarkdownMatch {
  readonly full: string;
  readonly captures: ReadonlyArray<string | undefined>;
  readonly index: number;
}

export type LinearMarkdownReplacer = (match: LinearMarkdownMatch) => string;

type MatchAt = (start: number) => number | null;

function visit(meter: LinearScanMeter | undefined): void {
  if (meter) meter.steps += 1;
}

function isLineTerminator(ch: string): boolean {
  return ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";
}

interface TrailingContent {
  readonly value: string;
  readonly fullEnd: number;
}

// Replaces the trailing \s+(.*)$ shared by the task, list and heading matchers. The whitespace
// run is greedy, so content starts at its first non-whitespace character. Without the m flag,
// JavaScript's $ is the absolute end here, so a line terminator in the dot capture rejects it.
function matchTrailingContent(
  text: string,
  whitespaceStart: number,
  meter: LinearScanMeter | undefined,
): TrailingContent | null {
  const contentStart = leadingRunEnd(text, isJsWhitespace, whitespaceStart, meter);
  if (contentStart === whitespaceStart) return null;
  if (contentStart === text.length) return { value: "", fullEnd: text.length };
  for (let i = contentStart; i < text.length; i += 1) {
    visit(meter);
    if (isLineTerminator(text.charAt(i))) return null;
  }
  return { value: text.slice(contentStart), fullEnd: text.length };
}

function anchoredMatch(
  text: string,
  fullEnd: number,
  captures: ReadonlyArray<string | undefined>,
): LinearMarkdownMatch {
  return { full: text.slice(0, fullEnd), captures, index: 0 };
}

/** Linear replacement for /^(\s*)[-*+]\s+\[([ xX])\]\s+(.*)$/. */
export function matchTaskItemLine(
  text: string,
  meter?: LinearScanMeter,
): LinearMarkdownMatch | null {
  const indentEnd = leadingRunEnd(text, isJsWhitespace, 0, meter);
  if (!"-*+".includes(text.charAt(indentEnd))) return null;
  const bracket = leadingRunEnd(text, isJsWhitespace, indentEnd + 1, meter);
  if (bracket === indentEnd + 1 || text.charAt(bracket) !== "[") return null;
  const check = text.charAt(bracket + 1);
  if (!" xX".includes(check) || text.charAt(bracket + 2) !== "]") return null;
  const content = matchTrailingContent(text, bracket + 3, meter);
  if (!content) return null;
  return anchoredMatch(text, content.fullEnd, [text.slice(0, indentEnd), check, content.value]);
}

/** Linear replacement for /^(\s*)(?:([-*+])|(\d+)\.)\s+(.*)$/. */
export function matchListItemLine(
  text: string,
  meter?: LinearScanMeter,
): LinearMarkdownMatch | null {
  const indentEnd = leadingRunEnd(text, isJsWhitespace, 0, meter);
  const marker = text.charAt(indentEnd);
  let afterMarker = indentEnd + 1;
  let unordered: string | undefined;
  let ordered: string | undefined;
  if ("-*+".includes(marker)) {
    unordered = marker;
  } else {
    let digitEnd = indentEnd;
    while (digitEnd < text.length) {
      visit(meter);
      const ch = text.charAt(digitEnd);
      if (ch < "0" || ch > "9") break;
      digitEnd += 1;
    }
    if (digitEnd === indentEnd || text.charAt(digitEnd) !== ".") return null;
    ordered = text.slice(indentEnd, digitEnd);
    afterMarker = digitEnd + 1;
  }
  const content = matchTrailingContent(text, afterMarker, meter);
  if (!content) return null;
  return anchoredMatch(text, content.fullEnd, [
    text.slice(0, indentEnd),
    unordered,
    ordered,
    content.value,
  ]);
}

/** Linear replacement for /^(#{1,6})\s+(.*)$/. */
export function matchHeadingLine(
  text: string,
  meter?: LinearScanMeter,
): LinearMarkdownMatch | null {
  let hashEnd = 0;
  while (hashEnd < text.length && hashEnd < 6) {
    visit(meter);
    if (text.charAt(hashEnd) !== "#") break;
    hashEnd += 1;
  }
  if (hashEnd === 0 || text.charAt(hashEnd) === "#") return null;
  const content = matchTrailingContent(text, hashEnd, meter);
  if (!content) return null;
  return anchoredMatch(text, content.fullEnd, [text.slice(0, hashEnd), content.value]);
}

function isTableCell(text: string, from: number, to: number, meter: LinearScanMeter | undefined): boolean {
  let start = from;
  let end = to;
  while (start < end && isJsWhitespace(text.charAt(start))) {
    visit(meter);
    start += 1;
  }
  while (end > start && isJsWhitespace(text.charAt(end - 1))) {
    visit(meter);
    end -= 1;
  }
  if (text.charAt(start) === ":") start += 1;
  let hyphenEnd = start;
  while (hyphenEnd < end && text.charAt(hyphenEnd) === "-") {
    visit(meter);
    hyphenEnd += 1;
  }
  if (hyphenEnd - start < 3) return false;
  if (text.charAt(hyphenEnd) === ":") hyphenEnd += 1;
  return hyphenEnd === end;
}

/** Linear replacement for /^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)*\|?\s*$/. */
export function isTableSeparatorLine(text: string, meter?: LinearScanMeter): boolean {
  const start = leadingRunEnd(text, isJsWhitespace, 0, meter);
  const end = trailingRunStart(text, isJsWhitespace, meter);
  if (start >= end) return false;
  let cellsStart = start;
  let cellsEnd = end;
  if (text.charAt(cellsStart) === "|") cellsStart += 1;
  if (text.charAt(cellsEnd - 1) === "|") cellsEnd -= 1;
  if (cellsStart >= cellsEnd) return false;
  let cellStart = cellsStart;
  for (let i = cellsStart; i <= cellsEnd; i += 1) {
    visit(meter);
    if (i !== cellsEnd && text.charAt(i) !== "|") continue;
    if (!isTableCell(text, cellStart, i, meter)) return false;
    cellStart = i + 1;
  }
  return true;
}

class NextWhitespaceIndex {
  private readonly text: string;
  private readonly meter: LinearScanMeter | undefined;
  private table: Int32Array | undefined;

  constructor(text: string, meter: LinearScanMeter | undefined) {
    this.text = text;
    this.meter = meter;
  }

  next(from: number): number {
    if (from >= this.text.length) return -1;
    if (!this.table) {
      this.table = new Int32Array(this.text.length + 1);
      this.table[this.text.length] = -1;
      for (let i = this.text.length - 1; i >= 0; i -= 1) {
        visit(this.meter);
        this.table[i] = isJsWhitespace(this.text.charAt(i)) ? i : (this.table[i + 1] ?? -1);
      }
    }
    return this.table[Math.max(0, from)] ?? -1;
  }
}

interface Delimiters {
  readonly closeBracket: NextCharIndex;
  readonly closeParen: NextCharIndex;
  readonly newline: NextCharIndex;
  readonly whitespace: NextWhitespaceIndex;
}

function delimiters(text: string, meter: LinearScanMeter | undefined): Delimiters {
  return {
    closeBracket: new NextCharIndex(text, meter),
    closeParen: new NextCharIndex(text, meter),
    newline: new NextCharIndex(text, meter),
    whitespace: new NextWhitespaceIndex(text, meter),
  };
}

function hasBefore(found: number, end: number): boolean {
  return found !== -1 && found < end;
}

function replaceMatches(
  text: string,
  findFrom: (from: number) => LinearMarkdownMatch | null,
  replacer: LinearMarkdownReplacer,
): string {
  let cursor = 0;
  let from = 0;
  const output: string[] = [];
  while (from < text.length) {
    const match = findFrom(from);
    if (!match) break;
    output.push(text.slice(cursor, match.index) + replacer(match));
    const end = match.index + match.full.length;
    cursor = end;
    from = end;
  }
  return cursor === 0 ? text : output.join("") + text.slice(cursor);
}

function foundMatch(
  text: string,
  index: number,
  end: number,
  captures: ReadonlyArray<string | undefined> = [],
): LinearMarkdownMatch {
  return { full: text.slice(index, end), captures, index };
}

/** Linear replacement for global /\[!\[[^\]]*\]\([^)\n]+\)\]\([^)\s\n]+\)/g. */
export function replaceLinkedImages(
  text: string,
  replacer: LinearMarkdownReplacer,
  meter?: LinearScanMeter,
): string {
  const next = delimiters(text, meter);
  const at: MatchAt = (start) => {
    const altEnd = next.closeBracket.next("]", start + 3);
    if (altEnd === -1 || text.charAt(altEnd + 1) !== "(") return null;
    const imageHrefStart = altEnd + 2;
    const imageHrefEnd = next.closeParen.next(")", imageHrefStart);
    if (imageHrefEnd === -1) return null;
    if (
      imageHrefEnd === imageHrefStart ||
      hasBefore(next.newline.next("\n", imageHrefStart), imageHrefEnd) ||
      text.charAt(imageHrefEnd + 1) !== "]" ||
      text.charAt(imageHrefEnd + 2) !== "("
    ) {
      return null;
    }
    const hrefStart = imageHrefEnd + 3;
    const hrefEnd = next.closeParen.next(")", hrefStart);
    if (hrefEnd === -1) return null;
    if (hrefEnd === hrefStart || hasBefore(next.whitespace.next(hrefStart), hrefEnd)) return null;
    return hrefEnd + 1;
  };
  return replaceMatches(
    text,
    (from) => {
      for (let start = from; start < text.length; start += 1) {
        visit(meter);
        if (text.startsWith("[![", start)) {
          const end = at(start);
          if (end !== null) return foundMatch(text, start, end);
          if (next.closeBracket.next("]", start + 3) === -1 || next.closeParen.next(")", start + 3) === -1) {
            return null;
          }
        }
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for global /!\[[^\]]*\]\([^)\n]+\)/g. */
export function replaceImages(
  text: string,
  replacer: LinearMarkdownReplacer,
  meter?: LinearScanMeter,
): string {
  const next = delimiters(text, meter);
  return replaceMatches(
    text,
    (from) => {
      for (let start = from; start < text.length; start += 1) {
        visit(meter);
        if (!text.startsWith("![", start)) continue;
        const altEnd = next.closeBracket.next("]", start + 2);
        if (altEnd === -1) return null;
        if (text.charAt(altEnd + 1) !== "(") continue;
        const hrefStart = altEnd + 2;
        const hrefEnd = next.closeParen.next(")", hrefStart);
        if (hrefEnd === -1) return null;
        if (hrefEnd === hrefStart || hasBefore(next.newline.next("\n", hrefStart), hrefEnd)) continue;
        return foundMatch(text, start, hrefEnd + 1);
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for global /\[\^[^\]\s]+\]/g. */
export function replaceFootnotes(
  text: string,
  replacer: LinearMarkdownReplacer,
  meter?: LinearScanMeter,
): string {
  const next = delimiters(text, meter);
  return replaceMatches(
    text,
    (from) => {
      for (let start = from; start < text.length; start += 1) {
        visit(meter);
        if (!text.startsWith("[^", start)) continue;
        const end = next.closeBracket.next("]", start + 2);
        if (end === -1) return null;
        if (end === start + 2 || hasBefore(next.whitespace.next(start + 2), end)) continue;
        return foundMatch(text, start, end + 1);
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for global /\[([^\]\n]+)\]\(([^)\s\n]+)\)/g. */
export function replaceMarkdownLinks(
  text: string,
  replacer: LinearMarkdownReplacer,
  meter?: LinearScanMeter,
): string {
  const next = delimiters(text, meter);
  return replaceMatches(
    text,
    (from) => {
      for (let start = from; start < text.length; start += 1) {
        visit(meter);
        if (text.charAt(start) !== "[") continue;
        const labelEnd = next.closeBracket.next("]", start + 1);
        if (labelEnd === -1) return null;
        if (
          labelEnd === start + 1 ||
          hasBefore(next.newline.next("\n", start + 1), labelEnd) ||
          text.charAt(labelEnd + 1) !== "("
        ) {
          continue;
        }
        const hrefStart = labelEnd + 2;
        const hrefEnd = next.closeParen.next(")", hrefStart);
        if (hrefEnd === -1) return null;
        if (hrefEnd === hrefStart || hasBefore(next.whitespace.next(hrefStart), hrefEnd)) continue;
        return foundMatch(text, start, hrefEnd + 1, [
          text.slice(start + 1, labelEnd),
          text.slice(hrefStart, hrefEnd),
        ]);
      }
      return null;
    },
    replacer,
  );
}

function isAsciiLetter(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z");
}

function isTagNameChar(ch: string): boolean {
  return isAsciiLetter(ch) || (ch >= "0" && ch <= "9") || ch === "_" || ch === "-";
}

function tagNameEnd(text: string, start: number, meter: LinearScanMeter | undefined): number {
  if (!isAsciiLetter(text.charAt(start + 1))) return -1;
  let end = start + 2;
  while (end < text.length) {
    visit(meter);
    if (!isTagNameChar(text.charAt(end))) break;
    end += 1;
  }
  return end;
}

/**
 * Linear replacement for the global raw-inline-HTML expression. Delimiter tables and the
 * closing-tag cache ensure that nested '<' candidates never rescan a shared tag or body.
 */
export function replaceRawInlineHtml(
  text: string,
  replacer: LinearMarkdownReplacer,
  meter?: LinearScanMeter,
): string {
  const greaterThan = new NextCharIndex(text, meter);
  const lessThan = new NextCharIndex(text, meter);
  const newline = new NextCharIndex(text, meter);
  const closingEnds = new Map<number, number | null>();
  const closingEnd = (start: number): number | null => {
    const cached = closingEnds.get(start);
    if (cached !== undefined) return cached;
    let result: number | null = null;
    if (text.charAt(start + 1) === "/") {
      const nameEnd = tagNameEnd(text, start + 1, meter);
      if (nameEnd !== -1 && text.charAt(nameEnd) === ">") result = nameEnd + 1;
    }
    closingEnds.set(start, result);
    return result;
  };
  const at: MatchAt = (start) => {
    const nameEnd = tagNameEnd(text, start, meter);
    if (nameEnd === -1) return null;
    const afterName = text.charAt(nameEnd);
    let openingEnd = -1;
    let canSelfClose = false;
    if (afterName === ">") {
      openingEnd = nameEnd;
    } else if (afterName === "/" && text.charAt(nameEnd + 1) === ">") {
      openingEnd = nameEnd + 1;
      canSelfClose = true;
    } else if (isJsWhitespace(afterName)) {
      openingEnd = greaterThan.next(">", nameEnd + 1);
      if (openingEnd === -1 || hasBefore(newline.next("\n", nameEnd + 1), openingEnd)) return null;
      canSelfClose = text.charAt(openingEnd - 1) === "/";
    } else {
      return null;
    }

    // The paired-element alternative has priority over the self-closing alternative.
    if (afterName !== "/") {
      const bodyStart = openingEnd + 1;
      const closeStart = lessThan.next("<", bodyStart);
      const bodyNewline = newline.next("\n", bodyStart);
      if (closeStart !== -1 && !hasBefore(bodyNewline, closeStart)) {
        const end = closingEnd(closeStart);
        if (end !== null) return end;
      }
    }
    return canSelfClose ? openingEnd + 1 : null;
  };
  return replaceMatches(
    text,
    (from) => {
      for (let start = from; start < text.length; start += 1) {
        visit(meter);
        if (text.charAt(start) !== "<") continue;
        const end = at(start);
        if (end !== null) return foundMatch(text, start, end);
      }
      return null;
    },
    replacer,
  );
}
