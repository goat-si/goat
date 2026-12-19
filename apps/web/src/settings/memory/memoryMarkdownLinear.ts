import {
  isJsWhitespace,
  leadingRunEnd,
  NextCharIndex,
  type LinearScanMeter,
} from "@goat2/client/linear-text";

export interface LinearMemoryMatch {
  readonly full: string;
  readonly captures: ReadonlyArray<string | undefined>;
  readonly index: number;
}

export type LinearMemoryReplacer = (match: LinearMemoryMatch) => string;

function visit(meter: LinearScanMeter | undefined): void {
  if (meter) meter.steps += 1;
}

function isLineTerminator(ch: string): boolean {
  return ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";
}

interface TrailingContent {
  readonly value: string;
}

/** Replaces the greedy \s+(.*)$ suffix shared by the original list and heading expressions. */
function matchTrailingContent(
  text: string,
  whitespaceStart: number,
  meter: LinearScanMeter | undefined,
): TrailingContent | null {
  const contentStart = leadingRunEnd(text, isJsWhitespace, whitespaceStart, meter);
  if (contentStart === whitespaceStart) return null;
  if (contentStart === text.length) return { value: "" };
  for (let i = contentStart; i < text.length; i += 1) {
    visit(meter);
    if (isLineTerminator(text.charAt(i))) return null;
  }
  return { value: text.slice(contentStart) };
}

function anchoredMatch(
  text: string,
  captures: ReadonlyArray<string | undefined>,
): LinearMemoryMatch {
  return { full: text, captures, index: 0 };
}

/** Linear replacement for /^(\s*)(?:([-*+])|(\d+)\.)\s+(.*)$/. */
export function matchMemoryListItem(text: string, meter?: LinearScanMeter): LinearMemoryMatch | null {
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
  return anchoredMatch(text, [text.slice(0, indentEnd), unordered, ordered, content.value]);
}

/** Linear replacement for /^(#{1,6})\s+(.*)$/. */
export function matchMemoryHeading(text: string, meter?: LinearScanMeter): LinearMemoryMatch | null {
  let hashEnd = 0;
  while (hashEnd < text.length && hashEnd < 6) {
    visit(meter);
    if (text.charAt(hashEnd) !== "#") break;
    hashEnd += 1;
  }
  if (hashEnd === 0 || text.charAt(hashEnd) === "#") return null;
  const content = matchTrailingContent(text, hashEnd, meter);
  return content ? anchoredMatch(text, [text.slice(0, hashEnd), content.value]) : null;
}

function hasBefore(found: number, end: number): boolean {
  return found !== -1 && found < end;
}

/**
 * Linear replacement for /!\[[^\]\n]*\]\([^)\n]*\)/g. Cached delimiter answers keep repeated '!['
 * candidates from searching the same closing bracket, parenthesis, or newline suffix again.
 */
export function replaceMemoryImages(
  text: string,
  replacer: LinearMemoryReplacer,
  meter?: LinearScanMeter,
): string {
  const opening = new NextCharIndex(text, meter);
  const closeBracket = new NextCharIndex(text, meter);
  const closeParen = new NextCharIndex(text, meter);
  const newline = new NextCharIndex(text, meter);
  let cursor = 0;
  let from = 0;
  const output: string[] = [];
  while (from < text.length) {
    let start = opening.next("!", from);
    let matchEnd = -1;
    while (start !== -1) {
      visit(meter);
      if (text.charAt(start + 1) !== "[") {
        start = opening.next("!", start + 1);
        continue;
      }
      const altEnd = closeBracket.next("]", start + 2);
      if (altEnd === -1) break;
      if (hasBefore(newline.next("\n", start + 2), altEnd) || text.charAt(altEnd + 1) !== "(") {
        start = opening.next("!", start + 1);
        continue;
      }
      const hrefStart = altEnd + 2;
      const hrefEnd = closeParen.next(")", hrefStart);
      if (hrefEnd === -1) break;
      if (hasBefore(newline.next("\n", hrefStart), hrefEnd)) {
        start = opening.next("!", start + 1);
        continue;
      }
      matchEnd = hrefEnd + 1;
      break;
    }
    if (start === -1 || matchEnd === -1) break;
    output.push(text.slice(cursor, start));
    output.push(replacer({ full: text.slice(start, matchEnd), captures: [], index: start }));
    cursor = matchEnd;
    from = matchEnd;
  }
  return cursor === 0 ? text : output.join("") + text.slice(cursor);
}
