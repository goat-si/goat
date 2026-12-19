// One forward pass over CommonMark fence openers (3+ backticks or tildes). The regexes these replace
// retried every shorter run before failing, which took O(n^2) steps on one long line.

export type FenceMarker = "`" | "~";

/** Counts characters visited, so tests can bound the work without timing. */
export interface FenceScanMeter {
  steps: number;
}

export interface FenceRun {
  readonly marker: FenceMarker;
  readonly fence: string;
  readonly start: number;
  readonly end: number;
}

/** What JavaScript's "." refuses: a line ending (\n, \r, U+2028, U+2029). */
export const DOT_LINE_TERMINATORS = "\n\r\u2028\u2029";

function visit(meter: FenceScanMeter | undefined): void {
  if (meter) meter.steps += 1;
}

/** The longest run of 3 or more identical backticks or tildes starting at text[start], else null. */
export function scanFenceRun(text: string, start: number, meter?: FenceScanMeter): FenceRun | null {
  const marker = text[start];
  if (marker !== "`" && marker !== "~") return null;
  let end = start;
  while (end < text.length && text[end] === marker) {
    visit(meter);
    end += 1;
  }
  return end - start >= 3 ? { marker, fence: text.slice(start, end), start, end } : null;
}

/** The first index in text[from..] holding one of chars, else -1. */
export function indexOfAnyChar(text: string, chars: string, from: number, meter?: FenceScanMeter): number {
  for (let i = from; i < text.length; i += 1) {
    visit(meter);
    if (chars.includes(text.charAt(i))) return i;
  }
  return -1;
}

/**
 * The prefix allowed before the run:
 * - up-to-3-spaces: "^ {0,3}" (CommonMark; 4 spaces is indented code)
 * - none: the run starts the text
 * - whitespace: "^\s*"
 * - quote-indent: "^[ \t>]*"
 */
export type FenceIndent = "up-to-3-spaces" | "none" | "whitespace" | "quote-indent";

const JS_WHITESPACE = /\s/;

function indentEnd(line: string, indent: FenceIndent, meter: FenceScanMeter | undefined): number {
  let i = 0;
  switch (indent) {
    case "none":
      return 0;
    case "up-to-3-spaces":
      while (i < line.length && line[i] === " ") {
        visit(meter);
        i += 1;
        if (i > 3) return -1;
      }
      return i;
    case "whitespace":
      while (i < line.length && JS_WHITESPACE.test(line.charAt(i))) {
        visit(meter);
        i += 1;
      }
      return i;
    case "quote-indent":
      while (i < line.length && (line[i] === " " || line[i] === "\t" || line[i] === ">")) {
        visit(meter);
        i += 1;
      }
      return i;
  }
}

export interface FenceOpenerLine {
  readonly marker: FenceMarker;
  readonly fence: string;
  /** The text before the run. */
  readonly indent: string;
  /** The rest of the line after the run. */
  readonly info: string;
}

export interface FenceOpenerOptions {
  readonly indent?: FenceIndent;
  /** Characters the info may not contain (the regex's "[^...]*$" or ".*$"), per marker. */
  readonly forbiddenInInfo?: string | ((marker: FenceMarker) => string);
  readonly meter?: FenceScanMeter;
}

/**
 * The regex "^INDENT(`{3,}|~{3,})(info)$" in one pass. A shorter run only moves marker characters
 * into the info, so the regex matches exactly when the longest run does, and captures that run.
 */
export function parseFenceOpenerLine(line: string, options: FenceOpenerOptions = {}): FenceOpenerLine | null {
  const meter = options.meter;
  const start = indentEnd(line, options.indent ?? "up-to-3-spaces", meter);
  if (start < 0) return null;
  const run = scanFenceRun(line, start, meter);
  if (!run) return null;
  const forbidden =
    typeof options.forbiddenInInfo === "function" ? options.forbiddenInInfo(run.marker) : options.forbiddenInInfo;
  if (forbidden && indexOfAnyChar(line, forbidden, run.end, meter) !== -1) return null;
  return { marker: run.marker, fence: run.fence, indent: line.slice(0, start), info: line.slice(run.end) };
}

/** "^ {0,3}(`{3,}|~{3,})[^\n]*\n" in one pass: the opening run when a newline follows it, else null. */
export function fenceOpenerBeforeNewline(value: string, meter?: FenceScanMeter): FenceRun | null {
  const start = indentEnd(value, "up-to-3-spaces", meter);
  if (start < 0) return null;
  const run = scanFenceRun(value, start, meter);
  if (!run) return null;
  return indexOfAnyChar(value, "\n", run.end, meter) === -1 ? null : run;
}

function isWordChar(c: string | undefined): boolean {
  return c !== undefined && /[A-Za-z0-9_]/.test(c);
}

/** "/(?:`{3,}|~{3,})[ \t]*math\b/.test(text)" in one pass (only run starts can begin a match). */
export function hasMathFence(text: string, meter?: FenceScanMeter): boolean {
  let i = 0;
  while (i < text.length) {
    visit(meter);
    const run = scanFenceRun(text, i, meter);
    if (!run) {
      const c = text[i];
      // Skip a short marker run as a whole so its characters are visited once.
      if (c === "`" || c === "~") {
        while (i < text.length && text[i] === c) i += 1;
      } else {
        i += 1;
      }
      continue;
    }
    let j = run.end;
    while (j < text.length && (text[j] === " " || text[j] === "\t")) {
      visit(meter);
      j += 1;
    }
    if (text.startsWith("math", j) && !isWordChar(text[j + 4])) return true;
    i = run.end;
  }
  return false;
}

export interface ReviewFenceMatch {
  /** Where the match starts (RegExp match index). */
  readonly index: number;
  readonly fence: string;
  /** Group 2: the info word right after the fence. */
  readonly language: string;
  /** Group 3: the lines between the opening line and the closing fence. */
  readonly contents: string;
  /** The index after the closing fence. */
  readonly end: number;
}

/**
 * Every match of "/(`{3,})([^\s `]*)[^\n]*\n([\s\S]*?)\n\1/g" in O(n), same matches in the same order.
 * For a start i: the opening line ends at the first newline after i; the closing fence is the first
 * later newline followed by at least r backticks, where r is the longest run at i that some later
 * newline can close (the regex tries runs from longest to 3).
 */
export function matchReviewCommentFences(text: string, meter?: FenceScanMeter): ReviewFenceMatch[] {
  const n = text.length;
  const runLength = new Int32Array(n + 1);
  const nextNewline = new Int32Array(n + 1);
  const laterCloseRun = new Int32Array(n + 2);
  nextNewline[n] = -1;
  for (let i = n - 1; i >= 0; i -= 1) {
    visit(meter);
    const c = text[i];
    runLength[i] = c === "`" ? (runLength[i + 1] ?? 0) + 1 : 0;
    nextNewline[i] = c === "\n" ? i : (nextNewline[i + 1] ?? -1);
    const closeRun = c === "\n" ? (runLength[i + 1] ?? 0) : 0;
    laterCloseRun[i] = Math.max(closeRun, laterCloseRun[i + 1] ?? 0);
  }
  const matches: ReviewFenceMatch[] = [];
  let i = 0;
  while (i < n) {
    visit(meter);
    const longest = runLength[i] ?? 0;
    const lineEnd = longest >= 3 ? (nextNewline[i] ?? -1) : -1;
    const run = lineEnd === -1 ? 0 : Math.min(longest, laterCloseRun[lineEnd + 1] ?? 0);
    if (run < 3) {
      i += 1;
      continue;
    }
    let close = lineEnd + 1;
    while (text[close] !== "\n" || (runLength[close + 1] ?? 0) < run) {
      visit(meter);
      close += 1;
    }
    let languageEnd = i + run;
    while (languageEnd < n && text[languageEnd] !== "`" && !JS_WHITESPACE.test(text.charAt(languageEnd))) {
      visit(meter);
      languageEnd += 1;
    }
    const end = close + 1 + run;
    matches.push({
      index: i,
      fence: text.slice(i, i + run),
      language: text.slice(i + run, languageEnd),
      contents: text.slice(lineEnd + 1, close),
      end,
    });
    i = end;
  }
  return matches;
}
