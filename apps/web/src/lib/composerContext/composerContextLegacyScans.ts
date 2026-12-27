import {
  ForwardFinder,
  JS_WHITESPACE,
  type LinearScanMeter,
  trailingRunStart,
} from "@goat2/client/linear-text";

export type LegacyContextTag = "terminal_context" | "element_context" | "preview_annotation";

export interface ContextBlockMatch {
  readonly index: number;
  readonly end: number;
  readonly body: string;
}

export interface ReviewOrContextMatch extends ContextBlockMatch {
  readonly attributes?: string;
  readonly tag?: LegacyContextTag;
}

const TAGS: readonly LegacyContextTag[] = [
  "terminal_context",
  "element_context",
  "preview_annotation",
];
const LINE_STARTS = "\n\r\u2028\u2029";
const WORD = /[A-Za-z0-9_]/;

function findLiteral(
  text: string,
  literal: string,
  from: number,
  meter: LinearScanMeter | undefined,
): number {
  const found = text.indexOf(literal, from);
  if (meter) meter.steps += Math.max(0, (found < 0 ? text.length : found + literal.length) - from);
  return found;
}

function openingFor(tag: LegacyContextTag): string {
  return `<${tag}>\n`;
}

function closingFor(tag: LegacyContextTag): string {
  return `\n</${tag}>`;
}

/**
 * The trailing tempered envelope formerly matched by
 * /\n*<tag>\n((?:(?!\n<\/tag>)[\s\S])*)\n<\/tag>\s*$/. The final closing tag fixes the body end;
 * the first opener after the preceding closing tag is the only possible match start.
 */
export function findTrailingContext(
  text: string,
  tag: LegacyContextTag,
  meter?: LinearScanMeter,
): ContextBlockMatch | null {
  const contentEnd = trailingRunStart(text, JS_WHITESPACE, meter);
  const closing = closingFor(tag);
  const closeStart = contentEnd - closing.length;
  if (closeStart < 0 || !text.startsWith(closing, closeStart)) return null;
  const previousClose = text.lastIndexOf(closing, closeStart - 1);
  if (meter) meter.steps += closeStart - Math.max(0, previousClose);
  const opening = openingFor(tag);
  const searchFrom = previousClose < 0 ? 0 : previousClose + closing.length;
  const openStart = findLiteral(text, opening, searchFrom, meter);
  if (openStart < 0 || openStart + opening.length > closeStart) return null;
  let index = openStart;
  while (index > 0 && text.charAt(index - 1) === "\n") {
    index -= 1;
    if (meter) meter.steps += 1;
  }
  return { index, end: text.length, body: text.slice(openStart + opening.length, closeStart) };
}

/** Global non-greedy <tag> envelopes. ForwardFinder makes failed nested openers share closing-tag searches. */
export function* findContextBlocks(
  text: string,
  tag: LegacyContextTag,
  requireLineStart = false,
  meter?: LinearScanMeter,
): Generator<ContextBlockMatch> {
  const opening = openingFor(tag);
  const closing = closingFor(tag);
  const closingFinder = new ForwardFinder(text, closing, meter);
  let from = 0;
  while (from < text.length) {
    const index = findLiteral(text, opening, from, meter);
    if (index < 0) return;
    if (
      requireLineStart &&
      index > 0 &&
      !LINE_STARTS.includes(text.charAt(index - 1))
    ) {
      from = index + 1;
      continue;
    }
    const bodyStart = index + opening.length;
    const closeStart = closingFinder.find(bodyStart);
    if (closeStart < 0) return;
    const end = closeStart + closing.length;
    yield { index, end, body: text.slice(bodyStart, closeStart) };
    from = end;
  }
}

/**
 * /<review_comment\b([^>]*)>|^<(terminal_context|element_context|preview_annotation)>\n[\s\S]*?\n<\/\2>/gm.
 * One scan finds every '<'; closing searches move forward monotonically even when openers are malformed.
 */
export class ReviewOrContextScanner {
  private readonly text: string;
  private readonly meter: LinearScanMeter | undefined;
  private readonly closingFinders: ReadonlyMap<LegacyContextTag, ForwardFinder>;

  constructor(text: string, meter?: LinearScanMeter) {
    this.text = text;
    this.meter = meter;
    this.closingFinders = new Map(
      TAGS.map((tag) => [tag, new ForwardFinder(text, closingFor(tag), meter)]),
    );
  }

  next(from: number): ReviewOrContextMatch | null {
    let cursor = from;
    let reviewCanMatch = true;
    while (cursor < this.text.length) {
      const index = findLiteral(this.text, "<", cursor, this.meter);
      if (index < 0) return null;
      cursor = index + 1;
      if (reviewCanMatch && this.text.startsWith("<review_comment", index)) {
        const attributesStart = index + "<review_comment".length;
        if (!WORD.test(this.text.charAt(attributesStart))) {
          const end = findLiteral(this.text, ">", attributesStart, this.meter);
          if (end < 0) reviewCanMatch = false;
          else return { index, end: end + 1, body: "", attributes: this.text.slice(attributesStart, end) };
        }
      }
      for (const tag of TAGS) {
        const opening = openingFor(tag);
        if (!this.text.startsWith(opening, index)) continue;
        if (index > 0 && !LINE_STARTS.includes(this.text.charAt(index - 1))) continue;
        const bodyStart = index + opening.length;
        const closeStart = this.closingFinders.get(tag)?.find(bodyStart) ?? -1;
        if (closeStart >= 0) {
          return {
            index,
            end: closeStart + closingFor(tag).length,
            body: this.text.slice(bodyStart, closeStart),
            tag,
          };
        }
      }
    }
    return null;
  }
}

export interface ReviewAttributeMatch {
  readonly index: number;
  readonly end: number;
  readonly name: string;
  readonly value: string;
}

function asciiLetter(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z");
}

function attributeNameChar(ch: string): boolean {
  return asciiLetter(ch) || (ch >= "0" && ch <= "9") || ch === "_" || ch === "-";
}

/** /([a-zA-Z][a-zA-Z0-9_-]*)="([^"]*)"/g, consuming each invalid name run once. */
export function* findReviewAttributes(
  text: string,
  meter?: LinearScanMeter,
): Generator<ReviewAttributeMatch> {
  let from = 0;
  while (from < text.length) {
    let index = from;
    while (index < text.length && !asciiLetter(text.charAt(index))) {
      index += 1;
      if (meter) meter.steps += 1;
    }
    if (index >= text.length) return;
    let nameEnd = index + 1;
    while (nameEnd < text.length && attributeNameChar(text.charAt(nameEnd))) {
      nameEnd += 1;
      if (meter) meter.steps += 1;
    }
    if (!text.startsWith('="', nameEnd)) {
      from = nameEnd;
      continue;
    }
    const valueStart = nameEnd + 2;
    const valueEnd = findLiteral(text, '"', valueStart, meter);
    if (valueEnd < 0) return;
    yield {
      index,
      end: valueEnd + 1,
      name: text.slice(index, nameEnd),
      value: text.slice(valueStart, valueEnd),
    };
    from = valueEnd + 1;
  }
}
