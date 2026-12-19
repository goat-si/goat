import {
  isJsWhitespace,
  NextCharIndex,
  type LinearScanMeter,
} from "@goat2/client/linear-text";

export interface InlineChipMatch {
  readonly full: string;
  readonly captures: ReadonlyArray<string | undefined>;
  readonly index: number;
}

const EMPTY_CAPTURES: ReadonlyArray<string | undefined> = [undefined, undefined, undefined, undefined, undefined, undefined, undefined];

function isLineTerminator(ch: string): boolean {
  return ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";
}

function canPairBackslash(text: string, position: number): boolean {
  return (
    text.charAt(position) === "\\" &&
    position + 1 < text.length &&
    !isLineTerminator(text.charAt(position + 1))
  );
}

function canReadSingleLabelChar(text: string, position: number): boolean {
  const ch = text.charAt(position);
  return position < text.length && ch !== "]" && ch !== "\n";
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
        if (this.meter) this.meter.steps += 1;
        this.table[i] = isJsWhitespace(this.text.charAt(i)) ? i : (this.table[i + 1] ?? -1);
      }
    }
    return this.table[Math.max(0, from)] ?? -1;
  }
}

/**
 * Prioritized parsing table for the link label's (?:\\.|[^\]\n])+? loop. At each position the
 * original tries a closing bracket, then the two-character escape, then the one-character path.
 * Computing those answers backwards preserves that order and shares every suffix decision.
 */
class LinkTable {
  private readonly closeAfterLabel: Int32Array;
  private readonly closeParen: NextCharIndex;
  private readonly whitespace: NextWhitespaceIndex;
  private readonly text: string;

  constructor(text: string, meter: LinearScanMeter | undefined) {
    this.text = text;
    this.closeParen = new NextCharIndex(text, meter);
    this.whitespace = new NextWhitespaceIndex(text, meter);
    this.closeAfterLabel = new Int32Array(text.length + 1);
    this.closeAfterLabel[text.length] = -1;
    for (let position = text.length - 1; position >= 0; position -= 1) {
      if (meter) meter.steps += 1;
      let result = -1;
      if (text.charAt(position) === "]" && this.hrefEnd(position) !== -1) {
        result = position;
      } else if (canPairBackslash(text, position)) {
        result = this.closeAfterLabel[position + 2] ?? -1;
        if (result === -1) result = this.closeAfterLabel[position + 1] ?? -1;
      } else if (canReadSingleLabelChar(text, position)) {
        result = this.closeAfterLabel[position + 1] ?? -1;
      }
      this.closeAfterLabel[position] = result;
    }
  }

  private hrefEnd(closeBracket: number): number {
    if (this.text.charAt(closeBracket + 1) !== "(") return -1;
    const hrefStart = closeBracket + 2;
    const hrefEnd = this.closeParen.next(")", hrefStart);
    if (hrefEnd === -1 || hrefEnd === hrefStart) return -1;
    const whitespace = this.whitespace.next(hrefStart);
    return whitespace !== -1 && whitespace < hrefEnd ? -1 : hrefEnd;
  }

  match(start: number): InlineChipMatch | null {
    const labelStart = start + 1;
    let closeBracket = -1;
    if (canPairBackslash(this.text, labelStart)) {
      closeBracket = this.closeAfterLabel[labelStart + 2] ?? -1;
      if (closeBracket === -1) closeBracket = this.closeAfterLabel[labelStart + 1] ?? -1;
    } else if (canReadSingleLabelChar(this.text, labelStart)) {
      closeBracket = this.closeAfterLabel[labelStart + 1] ?? -1;
    }
    if (closeBracket === -1) return null;
    const hrefEnd = this.hrefEnd(closeBracket);
    if (hrefEnd === -1) return null;
    const hrefStart = closeBracket + 2;
    return {
      full: this.text.slice(start, hrefEnd + 1),
      captures: [
        this.text.slice(labelStart, closeBracket),
        this.text.slice(hrefStart, hrefEnd),
        ...EMPTY_CAPTURES.slice(2),
      ],
      index: start,
    };
  }
}

function isPrefix(ch: string): boolean {
  return ch === "(" || ch === "[" || ch === '"' || ch === "'" || isJsWhitespace(ch);
}

function isLookahead(ch: string): boolean {
  return ch === "" || isJsWhitespace(ch) || ".,;:!?)}]\"'".includes(ch);
}

function isInstanceChar(ch: string): boolean {
  return (
    (ch >= "a" && ch <= "z") ||
    (ch >= "A" && ch <= "Z") ||
    (ch >= "0" && ch <= "9") ||
    ch === "." ||
    ch === "_" ||
    ch === "-"
  );
}

function isModelSlugChar(ch: string): boolean {
  return isInstanceChar(ch) || ch === ":" || ch === "@";
}

function isSkillStart(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || (ch >= "0" && ch <= "9");
}

function isSkillChar(ch: string): boolean {
  return isSkillStart(ch) || ch === "." || ch === "_" || ch === ":" || ch === "-";
}

function readRun(text: string, start: number, accepts: (ch: string) => boolean): number {
  let end = start;
  while (end < text.length && accepts(text.charAt(end))) end += 1;
  return end;
}

function tokenEndWithLookahead(text: string, start: number, maximalEnd: number): number {
  if (maximalEnd === start) return -1;
  if (isLookahead(text.charAt(maximalEnd))) return maximalEnd;
  // A final '.' or ':' can leave the greedy class and satisfy the lookahead instead.
  const previous = text.charAt(maximalEnd - 1);
  return maximalEnd - 1 > start && (previous === "." || previous === ":") ? maximalEnd - 1 : -1;
}

function modelAt(text: string, start: number, matchStart: number): InlineChipMatch | null {
  if (!text.startsWith("model:", start)) return null;
  const instanceStart = start + 6;
  const instanceEnd = readRun(text, instanceStart, isInstanceChar);
  if (instanceEnd === instanceStart || text.charAt(instanceEnd) !== "/") return null;
  const slugStart = instanceEnd + 1;
  const maximalEnd = readRun(text, slugStart, isModelSlugChar);
  const end = tokenEndWithLookahead(text, slugStart, maximalEnd);
  if (end === -1) return null;
  const source = text.slice(start, end);
  return {
    full: text.slice(matchStart, end),
    captures: [undefined, undefined, source, text.slice(instanceStart, instanceEnd), text.slice(slugStart, end), undefined, undefined],
    index: matchStart,
  };
}

function skillAt(text: string, start: number, matchStart: number): InlineChipMatch | null {
  if (text.charAt(start) !== "$" || !isSkillStart(text.charAt(start + 1))) return null;
  const nameStart = start + 1;
  const maximalEnd = readRun(text, nameStart, isSkillChar);
  const end = tokenEndWithLookahead(text, nameStart, maximalEnd);
  if (end === -1) return null;
  const source = text.slice(start, end);
  return {
    full: text.slice(matchStart, end),
    captures: [undefined, undefined, undefined, undefined, undefined, source, text.slice(nameStart, end)],
    index: matchStart,
  };
}

function mentionAt(
  text: string,
  position: number,
  matcher: (text: string, start: number, matchStart: number) => InlineChipMatch | null,
): InlineChipMatch | null {
  if (position === 0) {
    const atStart = matcher(text, 0, 0);
    if (atStart) return atStart;
  }
  return isPrefix(text.charAt(position)) ? matcher(text, position + 1, position) : null;
}

/** Linear replacement for the global INLINE_CHIP_PATTERN, including all seven capture slots. */
export function* scanInlineChips(text: string, meter?: LinearScanMeter): Generator<InlineChipMatch> {
  let links: LinkTable | undefined;
  let position = 0;
  while (position < text.length) {
    if (meter) meter.steps += 1;
    let match: InlineChipMatch | null = null;
    if (text.charAt(position) === "[" && text.charAt(position - 1) !== "!") {
      links ??= new LinkTable(text, meter);
      match = links.match(position);
    }
    match ??= mentionAt(text, position, modelAt);
    match ??= mentionAt(text, position, skillAt);
    if (match) {
      yield match;
      position = match.index + match.full.length;
    } else {
      position += 1;
    }
  }
}
