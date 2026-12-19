import {
  ForwardFinder,
  isJsWhitespace,
  leadingRunEnd,
  NextCharIndex,
  trailingRunStart,
  type LinearScanMeter,
} from "@goat2/client/linear-text";

export interface LinearSpeechMatch {
  readonly full: string;
  readonly captures: ReadonlyArray<string | undefined>;
  readonly index: number;
}

export type LinearSpeechReplacer = (match: LinearSpeechMatch) => string;

function visit(meter: LinearScanMeter | undefined): void {
  if (meter) meter.steps += 1;
}

function isAsciiLetter(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z");
}

function isAsciiWord(ch: string): boolean {
  return isAsciiLetter(ch) || (ch >= "0" && ch <= "9") || ch === "_";
}

function isLineTerminator(ch: string): boolean {
  return ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";
}

function asciiTokenAt(text: string, start: number, token: string, meter?: LinearScanMeter): boolean {
  for (let i = 0; i < token.length; i += 1) {
    visit(meter);
    const actual = text.charCodeAt(start + i);
    const expected = token.charCodeAt(i);
    const folded = actual >= 65 && actual <= 90 ? actual + 32 : actual;
    if (folded !== expected) return false;
  }
  return true;
}

/** Cached answers prevent each failed unanchored candidate from searching the same suffix again. */
class NextTokenIndex {
  private readonly text: string;
  private readonly token: string;
  private readonly meter: LinearScanMeter | undefined;
  private readonly asciiInsensitive: boolean;
  private table: Int32Array | undefined;

  constructor(
    text: string,
    token: string,
    meter: LinearScanMeter | undefined,
    asciiInsensitive = false,
  ) {
    this.text = text;
    this.token = token;
    this.meter = meter;
    this.asciiInsensitive = asciiInsensitive;
  }

  next(from: number): number {
    if (from >= this.text.length) return -1;
    if (!this.table) {
      this.table = new Int32Array(this.text.length + 1);
      this.table[this.text.length] = -1;
      for (let i = this.text.length - 1; i >= 0; i -= 1) {
        visit(this.meter);
        const found = this.asciiInsensitive
          ? asciiTokenAt(this.text, i, this.token, this.meter)
          : this.text.startsWith(this.token, i);
        this.table[i] = found ? i : (this.table[i + 1] ?? -1);
      }
    }
    return this.table[Math.max(0, from)] ?? -1;
  }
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

class NextLineTerminatorIndex {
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
        this.table[i] = isLineTerminator(this.text.charAt(i)) ? i : (this.table[i + 1] ?? -1);
      }
    }
    return this.table[Math.max(0, from)] ?? -1;
  }
}

function foundMatch(
  text: string,
  index: number,
  end: number,
  captures: ReadonlyArray<string | undefined> = [],
): LinearSpeechMatch {
  return { full: text.slice(index, end), captures, index };
}

function replaceMatches(
  text: string,
  findFrom: (from: number) => LinearSpeechMatch | null,
  replacer: LinearSpeechReplacer,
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

function isTableCell(text: string, from: number, to: number, meter?: LinearScanMeter): boolean {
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

/** Linear replacement for /^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/. */
export function isSpeechTableSeparator(text: string, meter?: LinearScanMeter): boolean {
  const start = leadingRunEnd(text, isJsWhitespace, 0, meter);
  const end = trailingRunStart(text, isJsWhitespace, meter);
  if (start >= end) return false;
  let cellsStart = start;
  let cellsEnd = end;
  if (text.charAt(cellsStart) === "|") cellsStart += 1;
  if (text.charAt(cellsEnd - 1) === "|") cellsEnd -= 1;
  if (cellsStart >= cellsEnd) return false;
  let cellStart = cellsStart;
  let cells = 0;
  for (let i = cellsStart; i <= cellsEnd; i += 1) {
    visit(meter);
    if (i !== cellsEnd && text.charAt(i) !== "|") continue;
    if (!isTableCell(text, cellStart, i, meter)) return false;
    cells += 1;
    cellStart = i + 1;
  }
  return cells >= 2;
}

interface BacktickRun {
  readonly start: number;
  readonly end: number;
}

/** Linear replacement for /(`+)([^`]+?)\1/g, including matches starting inside an opening run. */
export function replaceSpeechCodeSpans(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const runs: BacktickRun[] = [];
  let i = 0;
  while (i < text.length) {
    visit(meter);
    if (text.charAt(i) !== "`") {
      i += 1;
      continue;
    }
    const start = i;
    while (i < text.length && text.charAt(i) === "`") {
      visit(meter);
      i += 1;
    }
    runs.push({ start, end: i });
  }

  let cursor = 0;
  const output: string[] = [];
  let runIndex = 0;
  let openingFrom = runs[0]?.start ?? 0;
  while (runIndex + 1 < runs.length) {
    const opening = runs[runIndex];
    const closing = runs[runIndex + 1];
    if (!opening || !closing) break;
    const openingLength = opening.end - openingFrom;
    const closingLength = closing.end - closing.start;
    // The backreference may consume only a prefix of the closing run. If the opening run is longer,
    // the regex retries inside it until its suffix has the closing run's length.
    const markerLength = Math.min(openingLength, closingLength);
    const start = opening.end - markerLength;
    const marker = text.slice(start, opening.end);
    const inner = text.slice(opening.end, closing.start);
    const matchEnd = closing.start + markerLength;
    const match = foundMatch(text, start, matchEnd, [marker, inner]);
    output.push(text.slice(cursor, start) + replacer(match));
    cursor = matchEnd;
    if (matchEnd < closing.end) {
      runIndex += 1;
      openingFrom = matchEnd;
    } else {
      runIndex += 2;
      openingFrom = runs[runIndex]?.start ?? 0;
    }
  }
  return cursor === 0 ? text : output.join("") + text.slice(cursor);
}

/** Both searches move forward, so a missing delimiter never causes a suffix to be searched repeatedly. */
function replaceDelimited(
  text: string,
  openingToken: string,
  closingToken: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const opening = new ForwardFinder(text, openingToken, meter);
  const closing = new ForwardFinder(text, closingToken, meter);
  return replaceMatches(
    text,
    (from) => {
      const start = opening.find(from);
      if (start === -1) return null;
      const end = closing.find(start + openingToken.length);
      return end === -1 ? null : foundMatch(text, start, end + closingToken.length);
    },
    replacer,
  );
}

/** Linear replacement for /<!--[\s\S]*?-->/g. */
export function replaceSpeechComments(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  return replaceDelimited(text, "<!--", "-->", replacer, meter);
}

/** Linear replacement for /\$\$[\s\S]*?\$\$/g. */
export function replaceSpeechDisplayMath(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  return replaceDelimited(text, "$$", "$$", replacer, meter);
}

/** Linear replacement for /<(script|style)\b[^>]*>[\s\S]*?<\/\1>/gi. */
export function replaceSpeechScriptStyles(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const lessThan = new NextCharIndex(text, meter);
  const greaterThan = new NextCharIndex(text, meter);
  const scriptClose = new NextTokenIndex(text, "</script>", meter, true);
  const styleClose = new NextTokenIndex(text, "</style>", meter, true);
  return replaceMatches(
    text,
    (from) => {
      let start = lessThan.next("<", from);
      while (start !== -1) {
        visit(meter);
        const tag = asciiTokenAt(text, start + 1, "script", meter)
          ? "script"
          : asciiTokenAt(text, start + 1, "style", meter)
            ? "style"
            : null;
        if (!tag) {
          start = lessThan.next("<", start + 1);
          continue;
        }
        const nameEnd = start + 1 + tag.length;
        if (isAsciiWord(text.charAt(nameEnd))) {
          start = lessThan.next("<", start + 1);
          continue;
        }
        const openingEnd = greaterThan.next(">", nameEnd);
        if (openingEnd === -1) return null;
        const closeStart = tag === "script"
          ? scriptClose.next(openingEnd + 1)
          : styleClose.next(openingEnd + 1);
        if (closeStart !== -1) {
          return foundMatch(text, start, closeStart + tag.length + 3, [text.slice(start + 1, nameEnd)]);
        }
        start = lessThan.next("<", start + 1);
      }
      return null;
    },
    replacer,
  );
}

interface BracketOptions {
  readonly image: boolean;
  readonly reference: boolean;
  readonly emptyLabel: boolean;
}

/** Delimiter tables make each '[...]' candidate constant-time after one preprocessing pass. */
function replaceBracketConstruct(
  text: string,
  options: BracketOptions,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const opening = new NextCharIndex(text, meter);
  const closeBracket = new NextCharIndex(text, meter);
  const closing = new NextCharIndex(text, meter);
  const opener = options.image ? "!" : "[";
  const labelStartOffset = options.image ? 2 : 1;
  const secondOpener = options.reference ? "[" : "(";
  const secondCloser = options.reference ? "]" : ")";
  return replaceMatches(
    text,
    (from) => {
      let start = opening.next(opener, from);
      while (start !== -1) {
        visit(meter);
        if (options.image && text.charAt(start + 1) !== "[") {
          start = opening.next(opener, start + 1);
          continue;
        }
        const labelStart = start + labelStartOffset;
        const labelEnd = closeBracket.next("]", labelStart);
        if (labelEnd === -1) return null;
        if ((!options.emptyLabel && labelEnd === labelStart) || text.charAt(labelEnd + 1) !== secondOpener) {
          start = opening.next(opener, start + 1);
          continue;
        }
        const bodyStart = labelEnd + 2;
        const bodyEnd = closing.next(secondCloser, bodyStart);
        if (bodyEnd === -1) return null;
        return foundMatch(text, start, bodyEnd + 1, [text.slice(labelStart, labelEnd)]);
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for /!\[([^\]]*)\]\([^)]*\)/g. */
export function replaceSpeechImages(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  return replaceBracketConstruct(text, { image: true, reference: false, emptyLabel: true }, replacer, meter);
}

/** Linear replacement for /\[([^\]]+)\]\([^)]*\)/g. */
export function replaceSpeechLinks(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  return replaceBracketConstruct(text, { image: false, reference: false, emptyLabel: false }, replacer, meter);
}

/** Linear replacement for /\[([^\]]+)\]\[[^\]]*\]/g. */
export function replaceSpeechReferenceLinks(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  return replaceBracketConstruct(text, { image: false, reference: true, emptyLabel: false }, replacer, meter);
}

/** Linear replacement for /<https?:\/\/[^>\s]+>/gi. */
export function replaceSpeechAutolinks(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const lessThan = new NextCharIndex(text, meter);
  const greaterThan = new NextCharIndex(text, meter);
  const whitespace = new NextWhitespaceIndex(text, meter);
  return replaceMatches(
    text,
    (from) => {
      let start = lessThan.next("<", from);
      while (start !== -1) {
        visit(meter);
        if (!asciiTokenAt(text, start + 1, "http", meter)) {
          start = lessThan.next("<", start + 1);
          continue;
        }
        let schemeEnd = start + 5;
        const s = text.charAt(schemeEnd);
        if (s === "s" || s === "S") schemeEnd += 1;
        if (!text.startsWith("://", schemeEnd)) {
          start = lessThan.next("<", start + 1);
          continue;
        }
        const bodyStart = schemeEnd + 3;
        const bodyEnd = greaterThan.next(">", bodyStart);
        if (bodyEnd === -1) return null;
        const space = whitespace.next(bodyStart);
        if (bodyEnd !== bodyStart && (space === -1 || space > bodyEnd)) {
          return foundMatch(text, start, bodyEnd + 1);
        }
        start = lessThan.next("<", start + 1);
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for /\[\^[^\]]+\]/g. */
export function replaceSpeechFootnotes(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const opening = new NextCharIndex(text, meter);
  const closing = new NextCharIndex(text, meter);
  return replaceMatches(
    text,
    (from) => {
      let start = opening.next("[", from);
      while (start !== -1) {
        visit(meter);
        if (text.charAt(start + 1) !== "^") {
          start = opening.next("[", start + 1);
          continue;
        }
        const end = closing.next("]", start + 2);
        if (end === -1) return null;
        if (end !== start + 2) return foundMatch(text, start, end + 1);
        start = opening.next("[", start + 1);
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for /<\/?[A-Za-z][^>]*>/g. */
export function replaceSpeechHtmlTags(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const lessThan = new NextCharIndex(text, meter);
  const greaterThan = new NextCharIndex(text, meter);
  return replaceMatches(
    text,
    (from) => {
      let start = lessThan.next("<", from);
      while (start !== -1) {
        visit(meter);
        const slash = text.charAt(start + 1) === "/" ? 1 : 0;
        if (!isAsciiLetter(text.charAt(start + 1 + slash))) {
          start = lessThan.next("<", start + 1);
          continue;
        }
        const end = greaterThan.next(">", start + 2 + slash);
        if (end === -1) return null;
        return foundMatch(text, start, end + 1);
      }
      return null;
    },
    replacer,
  );
}

/** Linear replacement for /(\*\*|__|~~)(.*?)\1/g. Dot remains bounded by JavaScript line terminators. */
export function replaceSpeechEmphasis(
  text: string,
  replacer: LinearSpeechReplacer,
  meter?: LinearScanMeter,
): string {
  const markers = ["**", "__", "~~"] as const;
  const nextMarkers = markers.map((marker) => new NextTokenIndex(text, marker, meter));
  const lineTerminator = new NextLineTerminatorIndex(text, meter);
  return replaceMatches(
    text,
    (from) => {
      let searchFrom = from;
      while (searchFrom < text.length) {
        let start = -1;
        let markerIndex = -1;
        for (let i = 0; i < markers.length; i += 1) {
          const candidate = nextMarkers[i]?.next(searchFrom) ?? -1;
          if (candidate !== -1 && (start === -1 || candidate < start)) {
            start = candidate;
            markerIndex = i;
          }
        }
        if (start === -1 || markerIndex === -1) return null;
        visit(meter);
        const marker = markers[markerIndex] ?? "**";
        const close = nextMarkers[markerIndex]?.next(start + marker.length) ?? -1;
        const lineEnd = lineTerminator.next(start + marker.length);
        if (close !== -1 && (lineEnd === -1 || close < lineEnd)) {
          return foundMatch(text, start, close + marker.length, [
            marker,
            text.slice(start + marker.length, close),
          ]);
        }
        searchFrom = start + 1;
      }
      return null;
    },
    replacer,
  );
}
