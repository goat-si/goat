// Linear-time text scans for rich-content code (Rule 3 of the rich-content regex audit, scripts/check-regex-linear.ts).
// Each helper makes one forward or one backward pass, so tests bound the characters visited with a LinearScanMeter
// instead of measuring time. They work on UTF-16 code units, like a regex without the u flag.

/** Counts characters visited, so tests can bound the work without timing. */
export interface LinearScanMeter {
  steps: number;
}

function visit(meter: LinearScanMeter | undefined, count = 1): void {
  if (meter) meter.steps += count;
}

/** The characters JavaScript's \s matches. */
export const JS_WHITESPACE =
  "\t\n\u000b\f\r \u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000\ufeff";

/** A character class: the characters as a string, or a test on one character. */
export type CharClass = string | ((ch: string) => boolean);

function inClass(set: CharClass, ch: string): boolean {
  return typeof set === "string" ? set.includes(ch) : set(ch);
}

export function isJsWhitespace(ch: string): boolean {
  return ch.length === 1 && JS_WHITESPACE.includes(ch);
}

/** The index where the trailing run of set characters starts (text.length when the text does not end in one). */
export function trailingRunStart(text: string, set: CharClass, meter?: LinearScanMeter): number {
  let start = text.length;
  while (start > 0) {
    visit(meter);
    if (!inClass(set, text.charAt(start - 1))) break;
    start -= 1;
  }
  return start;
}

/**
 * The next index of one character at or after a position, for scanners that ask again from many starts (a regex
 * that retries at every "[" asks "where is the next ]" from each). One backward pass per character asked for, then
 * each answer costs nothing.
 */
export class NextCharIndex {
  private readonly text: string;
  private readonly meter: LinearScanMeter | undefined;
  private readonly tables = new Map<string, Int32Array>();

  constructor(text: string, meter?: LinearScanMeter) {
    this.text = text;
    this.meter = meter;
  }

  /** The first index >= from holding ch, else -1. */
  next(ch: string, from: number): number {
    if (from >= this.text.length) return -1;
    let table = this.tables.get(ch);
    if (!table) {
      table = new Int32Array(this.text.length + 1);
      table[this.text.length] = -1;
      for (let i = this.text.length - 1; i >= 0; i -= 1) {
        visit(this.meter);
        table[i] = this.text.charAt(i) === ch ? i : (table[i + 1] ?? -1);
      }
      this.tables.set(ch, table);
    }
    return table[Math.max(0, from)] ?? -1;
  }
}
