import { isJsWhitespace, type LinearScanMeter } from "@goat2/client/linear-text";

export interface ThreadLinkScanMatch {
  readonly index: number;
  readonly end: number;
  readonly href?: string;
  readonly angleHref?: string;
  readonly spanTicks?: string;
}

const LINE_TERMINATORS = "\n\r\u2028\u2029";
const NOT_COMPUTED = -2;

/** A lazily built next-match table. Each answer is constant-time after one backward pass. */
class NextMatchIndex {
  private readonly text: string;
  private readonly matches: (ch: string) => boolean;
  private readonly meter: LinearScanMeter | undefined;
  private table: Int32Array | undefined;

  constructor(
    text: string,
    matches: (ch: string) => boolean,
    meter: LinearScanMeter | undefined,
  ) {
    this.text = text;
    this.matches = matches;
    this.meter = meter;
  }

  next(from: number): number {
    if (from >= this.text.length) return -1;
    if (this.table === undefined) {
      this.table = new Int32Array(this.text.length + 1);
      this.table[this.text.length] = -1;
      for (let index = this.text.length - 1; index >= 0; index -= 1) {
        if (this.meter) this.meter.steps += 1;
        this.table[index] = this.matches(this.text.charAt(index))
          ? index
          : (this.table[index + 1] ?? -1);
      }
    }
    return this.table[Math.max(0, from)] ?? -1;
  }
}

function isLineStart(text: string, index: number): boolean {
  return index === 0 || LINE_TERMINATORS.includes(text.charAt(index - 1));
}

function isEscapedPunctuation(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return (
    (code >= 33 && code <= 47) ||
    (code >= 58 && code <= 64) ||
    (code >= 91 && code <= 96) ||
    (code >= 123 && code <= 126)
  );
}

interface FenceOpener {
  readonly quote: string;
  readonly marker: "`" | "~";
  readonly fence: string;
  readonly end: number;
}

/** The list-marker run used by the old fence expression, including its one-to-four-space limit. */
function scanListMarkers(
  text: string,
  from: number,
  meter: LinearScanMeter | undefined,
): number {
  let cursor = from;
  for (;;) {
    let markerEnd = cursor;
    if (text.charAt(cursor) === "-" || text.charAt(cursor) === "*" || text.charAt(cursor) === "+") {
      markerEnd += 1;
    } else {
      while (markerEnd < text.length && markerEnd - cursor < 9) {
        const ch = text.charAt(markerEnd);
        if (ch < "0" || ch > "9") break;
        markerEnd += 1;
      }
      if (
        markerEnd === cursor ||
        (text.charAt(markerEnd) !== "." && text.charAt(markerEnd) !== ")")
      ) {
        return cursor;
      }
      markerEnd += 1;
    }
    let spaceEnd = markerEnd;
    while (text.charAt(spaceEnd) === " " || text.charAt(spaceEnd) === "\t") spaceEnd += 1;
    if (spaceEnd === markerEnd || spaceEnd - markerEnd > 4) return cursor;
    if (meter) meter.steps += spaceEnd - cursor;
    cursor = spaceEnd;
  }
}

function scanFenceOpener(
  text: string,
  start: number,
  meter: LinearScanMeter | undefined,
): FenceOpener | null {
  let cursor = start;
  while (text.charAt(cursor) === " " || text.charAt(cursor) === "\t") cursor += 1;
  cursor = scanListMarkers(text, cursor, meter);
  const quoteStart = cursor;
  if (text.charAt(cursor) === ">") {
    cursor += 1;
    for (;;) {
      let next = cursor;
      while (text.charAt(next) === " " || text.charAt(next) === "\t") next += 1;
      if (text.charAt(next) !== ">") break;
      cursor = next + 1;
    }
  }
  const quote = text.slice(quoteStart, cursor);
  if (quote.length > 0) {
    let spacingEnd = cursor;
    while (text.charAt(spacingEnd) === " " || text.charAt(spacingEnd) === "\t") spacingEnd += 1;
    if (spacingEnd - cursor > 4) return null;
    cursor = scanListMarkers(text, spacingEnd, meter);
  }
  const marker = text.charAt(cursor);
  if (marker !== "`" && marker !== "~") return null;
  let fenceEnd = cursor + 1;
  while (text.charAt(fenceEnd) === marker) fenceEnd += 1;
  if (fenceEnd - cursor < 3) return null;
  let lineEnd = fenceEnd;
  while (lineEnd < text.length && !LINE_TERMINATORS.includes(text.charAt(lineEnd))) {
    if (marker === "`" && text.charAt(lineEnd) === "`") return null;
    lineEnd += 1;
    if (meter) meter.steps += 1;
  }
  return {
    quote,
    marker,
    fence: text.slice(cursor, fenceEnd),
    end: lineEnd,
  };
}

function lineEndingEnd(text: string, index: number): number {
  if (text.charAt(index) === "\r") return text.charAt(index + 1) === "\n" ? index + 2 : index + 1;
  return text.charAt(index) === "\n" ? index + 1 : -1;
}

/** The old closing-fence assertion, including multiline '$' before every JavaScript line terminator. */
function scanFenceCloser(
  text: string,
  start: number,
  opener: FenceOpener,
): number | null {
  let cursor = start;
  while (text.charAt(cursor) === " " || text.charAt(cursor) === "\t") cursor += 1;
  if (!text.startsWith(opener.quote, cursor)) return null;
  cursor += opener.quote.length;
  if (opener.quote.endsWith(">")) {
    while (text.charAt(cursor) === " " || text.charAt(cursor) === "\t") cursor += 1;
  }
  if (!text.startsWith(opener.fence, cursor)) return null;
  cursor += opener.fence.length;
  while (text.charAt(cursor) === opener.marker) cursor += 1;
  while (text.charAt(cursor) === " " || text.charAt(cursor) === "\t") cursor += 1;
  if (text.charAt(cursor) === "\r") {
    const after = cursor + 1;
    if (after === text.length || LINE_TERMINATORS.includes(text.charAt(after))) cursor = after;
  }
  return cursor === text.length || LINE_TERMINATORS.includes(text.charAt(cursor)) ? cursor : null;
}

/** The two fencedCode(name) alternatives, scanning each opening and body line once. */
export function scanFencedThreadCode(
  text: string,
  start: number,
  meter?: LinearScanMeter,
): number {
  const opener = scanFenceOpener(text, start, meter);
  if (opener === null) return -1;
  let end = opener.end;
  for (;;) {
    const nextLine = lineEndingEnd(text, end);
    if (nextLine < 0) return end;
    const closeEnd = scanFenceCloser(text, nextLine, opener);
    if (closeEnd !== null) return closeEnd;
    let content = nextLine;
    while (text.charAt(content) === " " || text.charAt(content) === "\t") content += 1;
    if (!text.startsWith(opener.quote, content)) return end;
    content += opener.quote.length;
    while (
      content < text.length &&
      text.charAt(content) !== "\r" &&
      text.charAt(content) !== "\n"
    ) {
      content += 1;
      if (meter) meter.steps += 1;
    }
    end = content;
  }
}

/**
 * Replaces THREAD_LINK and THREAD_LINK_OUTSIDE_CODE. Only possible atom starts are inspected. Next-match
 * tables and memoized bare destinations keep malformed or nested link attempts from rescanning a suffix.
 */
export class ThreadLinkScanner {
  private readonly text: string;
  private readonly outsideCode: boolean;
  private readonly protocols: readonly string[];
  private readonly meter: LinearScanMeter | undefined;
  private readonly labelStop: NextMatchIndex;
  private readonly angleStop: NextMatchIndex;
  private readonly threadAngleStop: NextMatchIndex;
  private readonly threadBareStop: NextMatchIndex;
  private readonly bareStop: NextMatchIndex;
  private readonly doubleQuoteStop: NextMatchIndex;
  private readonly singleQuoteStop: NextMatchIndex;
  private bareEnds: Int32Array | undefined;

  constructor(
    text: string,
    outsideCode: boolean,
    protocols: readonly string[],
    meter?: LinearScanMeter,
  ) {
    this.text = text;
    this.outsideCode = outsideCode;
    this.protocols = protocols;
    this.meter = meter;
    this.labelStop = new NextMatchIndex(text, (ch) => ch === "[" || ch === "]" || ch === "\n", meter);
    this.angleStop = new NextMatchIndex(text, (ch) => ch === "<" || ch === ">" || ch === "\n", meter);
    this.threadAngleStop = new NextMatchIndex(
      text,
      (ch) => isJsWhitespace(ch) || ch === "<" || ch === ">",
      meter,
    );
    this.threadBareStop = new NextMatchIndex(
      text,
      (ch) => isJsWhitespace(ch) || ch === ">" || ch === ")",
      meter,
    );
    this.bareStop = new NextMatchIndex(
      text,
      (ch) => isJsWhitespace(ch) || ch === "(" || ch === ")",
      meter,
    );
    this.doubleQuoteStop = new NextMatchIndex(text, (ch) => ch === '"' || ch === "\n", meter);
    this.singleQuoteStop = new NextMatchIndex(text, (ch) => ch === "'" || ch === "\n", meter);
  }

  private protocolAt(index: number): string | undefined {
    return this.protocols.find((protocol) => this.text.startsWith(`${protocol}://v1/`, index));
  }

  private bareDestinationEnd(start: number): number {
    this.bareEnds ??= new Int32Array(this.text.length + 1).fill(NOT_COMPUTED);
    const cached = this.bareEnds[start] ?? NOT_COMPUTED;
    if (cached !== NOT_COMPUTED) return cached;
    const visited: number[] = [];
    let cursor = start;
    let result = NOT_COMPUTED;
    while (result === NOT_COMPUTED) {
      const known = this.bareEnds[cursor] ?? NOT_COMPUTED;
      if (known !== NOT_COMPUTED) {
        result = known;
        break;
      }
      visited.push(cursor);
      const stop = this.bareStop.next(cursor);
      if (stop < 0) {
        result = this.text.length;
        break;
      }
      if (this.text.charAt(stop) !== "(") {
        result = stop;
        break;
      }
      const innerStop = this.bareStop.next(stop + 1);
      if (innerStop < 0 || this.text.charAt(innerStop) !== ")") {
        result = -1;
        break;
      }
      cursor = innerStop + 1;
    }
    for (const position of visited) this.bareEnds[position] = result;
    return result;
  }

  private linkEnd(destinationEnd: number): number {
    let cursor = destinationEnd;
    while (this.text.charAt(cursor) === " " || this.text.charAt(cursor) === "\t") cursor += 1;
    const quote = this.text.charAt(cursor);
    if (cursor > destinationEnd) {
      if (quote !== '"' && quote !== "'") return -1;
      const stop = (quote === '"' ? this.doubleQuoteStop : this.singleQuoteStop).next(cursor + 1);
      if (stop < 0 || this.text.charAt(stop) !== quote) return -1;
      cursor = stop + 1;
    }
    return this.text.charAt(cursor) === ")" ? cursor + 1 : -1;
  }

  private linkAt(index: number): ThreadLinkScanMatch | null {
    const labelEnd = this.labelStop.next(index + 1);
    if (
      labelEnd < 0 ||
      this.text.charAt(labelEnd) !== "]" ||
      this.text.charAt(labelEnd + 1) !== "("
    ) {
      return null;
    }
    const destination = labelEnd + 2;
    const angle = this.text.charAt(destination) === "<";
    const hrefStart = destination + (angle ? 1 : 0);
    const protocol = this.protocolAt(hrefStart);
    if (protocol !== undefined) {
      const contentStart = hrefStart + protocol.length + "://v1/".length;
      const stop = (angle ? this.threadAngleStop : this.threadBareStop).next(contentStart);
      const delimiter = angle ? ">" : ")";
      if (stop > contentStart && this.text.charAt(stop) === delimiter) {
        const href = this.text.slice(hrefStart, stop);
        const end = stop + (angle ? 2 : 1);
        if (!angle || this.text.charAt(stop + 1) === ")") {
          return angle
            ? { index, end, angleHref: href }
            : { index, end, href };
        }
      }
    }

    let destinationEnd: number;
    if (angle) {
      const stop = this.angleStop.next(destination + 1);
      if (stop < 0 || this.text.charAt(stop) !== ">") return null;
      destinationEnd = stop + 1;
    } else {
      destinationEnd = this.bareDestinationEnd(destination);
      if (destinationEnd < 0) return null;
    }
    const end = this.linkEnd(destinationEnd);
    return end < 0 ? null : { index, end };
  }

  next(from: number): ThreadLinkScanMatch | null {
    let cursor = Math.max(0, from);
    while (cursor < this.text.length) {
      if (this.meter) this.meter.steps += 1;
      const ch = this.text.charAt(cursor);
      if (ch === "\\" && isEscapedPunctuation(this.text.charAt(cursor + 1))) {
        return { index: cursor, end: cursor + 2 };
      }
      if (this.outsideCode && isLineStart(this.text, cursor)) {
        const fenceEnd = scanFencedThreadCode(this.text, cursor, this.meter);
        if (fenceEnd >= 0) return { index: cursor, end: fenceEnd };
      }
      if (this.outsideCode && ch === "`") {
        let end = cursor + 1;
        while (this.text.charAt(end) === "`") end += 1;
        return { index: cursor, end, spanTicks: this.text.slice(cursor, end) };
      }
      if (ch === "[") {
        const link = this.linkAt(cursor);
        if (link !== null) return link;
      }
      cursor += 1;
    }
    return null;
  }
}

/** /\[\^[^\]\r\n]+\]/, with constant-time closing-bracket lookups after two backward tables. */
export function hasThreadLinkFootnote(text: string, meter?: LinearScanMeter): boolean {
  const openings = new NextMatchIndex(text, (ch) => ch === "[", meter);
  const stops = new NextMatchIndex(text, (ch) => ch === "]" || ch === "\r" || ch === "\n", meter);
  let from = 0;
  while (from < text.length) {
    const index = openings.next(from);
    if (index < 0) return false;
    if (text.charAt(index + 1) === "^") {
      const stop = stops.next(index + 2);
      if (stop > index + 2 && text.charAt(stop) === "]") return true;
    }
    from = index + 1;
  }
  return false;
}
