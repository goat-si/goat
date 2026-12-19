import { isJsWhitespace, trailingRunStart, type LinearScanMeter } from "@goat2/client/linear-text";

function folded(ch: string): string {
  if (ch === "\u017f") return "s";
  if (ch === "\u212a") return "k";
  const code = ch.charCodeAt(0);
  return code >= 65 && code <= 90 ? String.fromCharCode(code + 32) : ch;
}

function literal(text: string, from: number, word: string, meter?: LinearScanMeter): number {
  for (let offset = 0; offset < word.length; offset += 1) {
    if (meter) meter.steps += 1;
    if (folded(text.charAt(from + offset)) !== word.charAt(offset)) return -1;
  }
  return from + word.length;
}

function asciiLetterOrDigit(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return (code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
}

function alphaNumeric(ch: string): boolean {
  return asciiLetterOrDigit(ch) || ch === "\u017f" || ch === "\u212a";
}

function regexWord(ch: string): boolean {
  return alphaNumeric(ch) || ch === "_";
}

function wordDash(ch: string): boolean {
  return regexWord(ch) || ch === "-";
}

function alphaNumericDash(ch: string): boolean {
  return alphaNumeric(ch) || ch === "-";
}

class RunEndIndex {
  private readonly text: string;
  private readonly inClass: (ch: string) => boolean;
  private readonly meter: LinearScanMeter | undefined;
  private table: Int32Array | undefined;

  constructor(text: string, inClass: (ch: string) => boolean, meter?: LinearScanMeter) {
    this.text = text;
    this.inClass = inClass;
    this.meter = meter;
  }

  end(from: number): number {
    if (!this.table) {
      const table = new Int32Array(this.text.length + 1);
      table[this.text.length] = this.text.length;
      for (let index = this.text.length - 1; index >= 0; index -= 1) {
        if (this.meter) this.meter.steps += 1;
        table[index] = this.inClass(this.text.charAt(index))
          ? (table[index + 1] ?? index + 1)
          : index;
      }
      this.table = table;
    }
    return this.table[from] ?? from;
  }
}

class LastBoundaryWordIndex {
  private readonly text: string;
  private readonly meter: LinearScanMeter | undefined;
  private table: Int32Array | undefined;

  constructor(text: string, meter?: LinearScanMeter) {
    this.text = text;
    this.meter = meter;
  }

  at(from: number): number {
    if (from < 0) return -1;
    if (!this.table) {
      const table = new Int32Array(this.text.length);
      let last = -1;
      for (let index = 0; index < this.text.length; index += 1) {
        if (this.meter) this.meter.steps += 1;
        if (regexWord(this.text.charAt(index)) && !regexWord(this.text.charAt(index + 1))) last = index;
        table[index] = last;
      }
      this.table = table;
    }
    return this.table[from] ?? -1;
  }
}

const SECRET_KEYS = [
  "password",
  "passwd",
  "secret",
  "token",
  "api_key",
  "authorization",
  "typed_text",
  "auth_token",
  "pty_auth_token",
  "trace_auth_token",
] as const;

function keyAt(text: string, from: number, key: string, meter?: LinearScanMeter): number {
  // Underscores in this canonical spelling stand for the original optional [_-] separators.
  let index = from;
  for (const expected of key) {
    if (expected === "_") {
      if (text.charAt(index) === "_" || text.charAt(index) === "-") index += 1;
      continue;
    }
    const end = literal(text, index, expected, meter);
    if (end < 0) return -1;
    index = end;
  }
  return index;
}

function keyedSecret(text: string, from: number, meter?: LinearScanMeter): boolean {
  for (const key of SECRET_KEYS) {
    let end = keyAt(text, from, key, meter);
    if (end < 0) continue;
    while (isJsWhitespace(text.charAt(end))) {
      if (meter) meter.steps += 1;
      end += 1;
    }
    if (text.charAt(end) !== ":" && text.charAt(end) !== "=") continue;
    end += 1;
    while (isJsWhitespace(text.charAt(end))) {
      if (meter) meter.steps += 1;
      end += 1;
    }
    if (end < text.length && !isJsWhitespace(text.charAt(end))) return true;
  }
  return false;
}

function hasLeadingBoundary(text: string, from: number): boolean {
  return from === 0 || !regexWord(text.charAt(from - 1));
}

function runToken(
  text: string,
  from: number,
  prefix: string,
  minimum: number,
  runs: RunEndIndex,
  boundaries: LastBoundaryWordIndex,
  meter?: LinearScanMeter,
): boolean {
  if (!hasLeadingBoundary(text, from)) return false;
  const content = literal(text, from, prefix, meter);
  if (content < 0) return false;
  const end = runs.end(content);
  if (end - content < minimum) return false;
  return boundaries.at(end - 1) >= content + minimum - 1;
}

/** Linear replacement for SECRET_VALUE_RE, including its Unicode case-folding word boundaries. */
export function hasSecretValue(text: string, meter?: LinearScanMeter): boolean {
  const wordDashRuns = new RunEndIndex(text, wordDash, meter);
  const alphaNumericRuns = new RunEndIndex(text, alphaNumeric, meter);
  const alphaNumericDashRuns = new RunEndIndex(text, alphaNumericDash, meter);
  const boundaries = new LastBoundaryWordIndex(text, meter);
  for (let index = 0; index < text.length; index += 1) {
    if (meter) meter.steps += 1;
    const first = folded(text.charAt(index));
    if (first === "b") {
      let end = literal(text, index, "bearer", meter);
      if (end >= 0) {
        const whitespaceStart = end;
        while (isJsWhitespace(text.charAt(end))) end += 1;
        if (end > whitespaceStart) {
          let count = 0;
          while (
            count < 8 &&
            text.charAt(end + count).length === 1 &&
            (alphaNumeric(text.charAt(end + count)) || "._~+/-".includes(text.charAt(end + count)))
          ) {
            count += 1;
          }
          if (count === 8) return true;
          if (meter) meter.steps += end - whitespaceStart + count;
        }
      }
    }
    if (keyedSecret(text, index, meter)) return true;
    if (first === "s" && runToken(text, index, "sk-", 10, wordDashRuns, boundaries, meter)) return true;
    if (first === "g" && runToken(text, index, "ghp_", 10, alphaNumericRuns, boundaries, meter)) return true;
    if (first === "x") {
      const prefixEnd = literal(text, index, "xox", meter);
      if (hasLeadingBoundary(text, index) && prefixEnd >= 0 &&
        "baprs".includes(folded(text.charAt(prefixEnd))) && text.charAt(prefixEnd + 1) === "-") {
        const content = prefixEnd + 2;
        const end = alphaNumericDashRuns.end(content);
        if (end - content >= 10 && boundaries.at(end - 1) >= content + 9) return true;
      }
    }
    if (first === "a" && runToken(text, index, "akia", 12, alphaNumericRuns, boundaries, meter)) return true;
    if (first === "e" && hasLeadingBoundary(text, index)) {
      const content = literal(text, index, "eyj", meter);
      if (content >= 0) {
        const firstEnd = wordDashRuns.end(content);
        if (firstEnd - content >= 12 && text.charAt(firstEnd) === ".") {
          const second = firstEnd + 1;
          const secondEnd = wordDashRuns.end(second);
          if (secondEnd - second >= 8 && boundaries.at(secondEnd - 1) >= second + 7) return true;
        }
      }
    }
  }
  return false;
}

function stackName(ch: string): boolean {
  return asciiLetterOrDigit(ch) || ch === "_" || ch === "$" || ch === "." || ch === "<" || ch === ">";
}

function whitespaceEnd(text: string, from: number, meter?: LinearScanMeter): number {
  let end = from;
  while (isJsWhitespace(text.charAt(end))) {
    if (meter) meter.steps += 1;
    end += 1;
  }
  return end;
}

/** Replaces STACK_FRAME_RE's first match. Each failed suffix is revisited at most once. */
export function removeStackFrame(text: string, meter?: LinearScanMeter): string {
  let index = 0;
  while (index < text.length) {
    if (meter) meter.steps += 1;
    if (!isJsWhitespace(text.charAt(index))) {
      index += 1;
      continue;
    }
    const start = index;
    const beforeAt = whitespaceEnd(text, index, meter);
    if (text.charAt(beforeAt) !== "a" || text.charAt(beforeAt + 1) !== "t") {
      index = beforeAt;
      continue;
    }
    const tail = whitespaceEnd(text, beforeAt + 2, meter);
    if (tail > beforeAt + 2) {
      let nameEnd = tail;
      while (stackName(text.charAt(nameEnd))) {
        if (meter) meter.steps += 1;
        nameEnd += 1;
      }
      const beforeParen = whitespaceEnd(text, nameEnd, meter);
      if (nameEnd > tail && beforeParen > nameEnd && text.charAt(beforeParen) === "(") {
        return text.slice(0, start) + text.slice(beforeParen + 1);
      }
      if (text.charAt(tail) === "/") return text.slice(0, start) + text.slice(tail + 1);
      if (
        ((text.charCodeAt(tail) >= 65 && text.charCodeAt(tail) <= 90) ||
          (text.charCodeAt(tail) >= 97 && text.charCodeAt(tail) <= 122)) &&
        text.charAt(tail + 1) === ":" &&
        text.charAt(tail + 2) === "\\"
      ) return text.slice(0, start) + text.slice(tail + 3);
    }
    index = beforeAt + 2;
  }
  return text;
}

/** Replaces /\s+(ms|s)$/u by locating the unit and its trailing whitespace run directly. */
export function compactDurationLabel(text: string, meter?: LinearScanMeter): string {
  const unit = text.endsWith("ms") ? "ms" : text.endsWith("s") ? "s" : "";
  if (!unit) return text;
  const beforeUnit = text.length - unit.length;
  const start = trailingRunStart(text.slice(0, beforeUnit), isJsWhitespace, meter);
  return start < beforeUnit ? text.slice(0, start) + unit : text;
}
