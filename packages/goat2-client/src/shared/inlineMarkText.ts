// Inline marks: `:mark[text]{rank=1 tone=good}` in an assistant's Markdown. This is the scanner of goat2-contracts
// (crates/goat2-contracts/src/inline_marks/parse.rs) line by line, so every client reads the same marks:
// inline_marks_vectors.json holds the cases both have to pass. One forward scan per block, and none without a mark.
//
// - `:mark[` after another `:` or a backslash is text. Nothing is a mark in fenced, indented or inline code.
// - A mark stays in its block (paragraph, list item, heading, table cell). One never closed there only loses its opener.
// - Marks do not nest: the outer one counts.
// - Braces that hold prose stay in the text. They lose only a valid rank and tone they start with.

export const MARK_RANKS = [1, 2, 3] as const;
export const MARK_TONES = ["neutral", "good", "warn", "danger"] as const;
export type MarkRank = (typeof MARK_RANKS)[number];
export type MarkTone = (typeof MARK_TONES)[number];

const OPENER = ":mark[";
/** Code spans with longer backtick runs are read as text. */
const MAX_BACKTICKS = 32;
const PUNCTUATION = /[!-/:-@[-`{-~]/;

export type SourceRange = readonly [start: number, end: number];

export interface InlineMark {
  /** The label, in the text without mark syntax. */
  readonly start: number;
  readonly end: number;
  /** The label, in the source. */
  readonly source: SourceRange;
  readonly rank: MarkRank;
  readonly tone: MarkTone;
}

export interface InlineMarkScan {
  /** Mark syntax in the source, in order. */
  readonly cuts: ReadonlyArray<SourceRange>;
  /** In order, never empty and never overlapping. */
  readonly marks: ReadonlyArray<InlineMark>;
  /** While streaming: source that is not certain yet, and what stands for it until more arrives. */
  readonly pending: ReadonlyArray<readonly [start: number, end: number, shown: string]>;
}

interface Attributes {
  readonly end: number;
  readonly rank: MarkRank;
  readonly tone: MarkTone;
  /** They set a rank or a tone, or try to. */
  readonly recognized: boolean;
  /** The end of a streamed text cuts them off. */
  readonly cutOff: boolean;
}

interface OpenMark {
  readonly at: number;
  readonly start: number;
  brackets: number;
}

const DEFAULTS = { rank: 2, tone: "neutral", recognized: false, cutOff: false } as const;
const isSeparator = (character: string) => " \t\r\n,".includes(character);
const endsWord = (character: string) => " \t\r\n,{}[]".includes(character);

function runLength(text: string, from: number, end = text.length): number {
  let at = from;
  while (at < end && text[at] === text[from]) at += 1;
  return at - from;
}

class Scanner {
  readonly cuts: SourceRange[] = [];
  readonly marks: InlineMark[] = [];
  readonly pending: Array<readonly [number, number, string]> = [];
  private removed = 0;
  private readonly text: string;
  private readonly streaming: boolean;

  constructor(text: string, streaming: boolean) {
    this.text = text;
    this.streaming = streaming;
  }

  /** Splits the text into the blocks a mark cannot leave, and skips code. */
  blocks(lastOpener: number): void {
    const { text } = this;
    let at = 0;
    let block = -1;
    let fence: Line | null = null;
    // The column a line of the innermost list item starts at, 0 outside lists.
    let column = 0;
    while (at < text.length && (block >= 0 || at <= lastOpener)) {
      const newline = text.indexOf("\n", at);
      const start = at;
      at = newline < 0 ? text.length : newline + 1;
      const line = readLine(text.slice(start, at));
      if (fence) {
        if (line.quotes >= fence.quotes) {
          if (closesFence(line, fence)) fence = null;
          continue;
        }
        fence = null;
      }
      if (line.kind !== "blank" && !line.item && line.indent >= column + 4) {
        // Without a paragraph to continue this is indented code.
        if (block < 0) continue;
        line.kind = "text";
      }
      const continues = block >= 0 && line.kind === "text";
      if (line.kind !== "blank" && !line.item && !continues) column = Math.min(column, line.indent);
      if (line.item) column = line.indent;
      if (line.item || line.kind !== "text") {
        this.block(block, start, false);
        block = -1;
      }
      if (line.kind === "text") {
        if (block < 0) block = start;
      } else if (line.kind === "heading" || line.kind === "tableRow") this.block(start, at, line.kind === "tableRow");
      else if (line.kind === "fence") fence = line;
    }
    this.block(block, text.length, false);
  }

  /** Reads the marks of one block. */
  private block(start: number, end: number, tableRow: boolean): void {
    if (start < 0) return;
    const { text } = this;
    const atTextEnd = this.streaming && end === text.length;
    if (!atTextEnd && !text.slice(start, end).includes(OPENER)) return;
    let open: OpenMark[] = [];
    let lastRuns: Map<number, number> | null = null;
    // Backticks came that later text may close, so what follows may turn out to be code.
    let maybeCode = false;
    let at = start;
    while (at < end) {
      const character = text.charAt(at);
      if (character === "\\" && at + 1 < end && PUNCTUATION.test(text.charAt(at + 1))) at += 2;
      else if (character === "`") {
        const ticks = runLength(text, at, end);
        lastRuns ??= lastBacktickRuns(text, at, end);
        if (ticks <= MAX_BACKTICKS && (lastRuns.get(ticks) ?? 0) > at) at = afterBacktickRun(text, at + ticks, end, ticks);
        else {
          maybeCode ||= atTextEnd;
          at += ticks;
        }
      } else if (character === ":" && text[at - 1] !== ":") {
        const opens = text.startsWith(OPENER, at) && at + OPENER.length <= end;
        if ((opens && maybeCode) || (atTextEnd && OPENER.startsWith(text.slice(at, end)))) {
          this.hold(at, end);
          at = end;
        } else if (opens) {
          this.cut(at, at + OPENER.length);
          open.push({ at, start: at + OPENER.length - this.removed, brackets: 0 });
          at += OPENER.length;
        } else at += 1;
      } else if (character === "[") {
        const mark = open.at(-1);
        if (mark) mark.brackets += 1;
        at += 1;
      } else if (character === "]" && open.length > 0) {
        if (maybeCode) {
          this.hold(at, end);
          at = end;
        } else at = this.closeBracket(open, at, end);
      } else {
        if (character === "|" && tableRow) open = [];
        at += 1;
      }
    }
    if (atTextEnd) for (const mark of open) this.pending.push([mark.at, mark.at + OPENER.length, ""]);
  }

  /** Holds back the rest of a streamed text: what it means depends on what comes next. */
  private hold(at: number, end: number): void {
    this.pending.push([at, end, ""]);
    this.cut(at, end);
  }

  private cut(start: number, end: number): void {
    this.removed += end - start;
    this.cuts.push([start, end]);
  }

  /** The `]` at `at` inside a mark: where to go on. */
  private closeBracket(open: OpenMark[], at: number, end: number): number {
    const attributes = this.attributes(at + 1, end);
    const mark = open.at(-1);
    if (!mark) return at + 1;
    // `]{rank=1}` ends the mark even when the label left a bracket open.
    if (mark.brackets > 0 && !attributes.recognized) {
      if (attributes.cutOff) {
        this.hold(at, end);
        return end;
      }
      mark.brackets -= 1;
      return at + 1;
    }
    const { rank, tone } = attributes;
    const labelEnd = at - this.removed;
    while ((this.marks.at(-1)?.start ?? -1) >= mark.start) this.marks.pop();
    if (mark.start < labelEnd)
      this.marks.push({ start: mark.start, end: labelEnd, source: [mark.at + OPENER.length, at], rank, tone });
    if (attributes.cutOff) this.pending.push([at + 1, end, attributes.recognized ? `{rank=${rank} tone=${tone}}` : ""]);
    open.pop();
    this.cut(at, attributes.end);
    return attributes.end;
  }

  /** The attributes right after a label, up to `end`. */
  private attributes(at: number, end: number): Attributes {
    const { text } = this;
    const streaming = this.streaming && end === text.length;
    const nothing: Attributes = { end: at, ...DEFAULTS };
    const until = (from: number, stops: (character: string) => boolean) => {
      let next = from;
      while (next < end && !stops(text.charAt(next))) next += 1;
      return next;
    };
    const spaced = at < end && text[at] === " ";
    const brace = at + (spaced ? 1 : 0);
    if (brace >= end) return streaming ? { ...nothing, end, cutOff: true } : nothing;
    if (text[brace] !== "{") return nothing;
    // All of the braces, and the valid rank and tone they start with.
    let all: Attributes = nothing;
    let lead: Attributes = nothing;
    let names = 0;
    let words = 0;
    let next = brace + 1;
    let closed = false;
    for (;;) {
      next = until(next, (character) => !isSeparator(character));
      const character = next < end ? text.charAt(next) : "";
      if (character === "}") {
        closed = true;
        break;
      }
      if (character === "" || "{[]".includes(character)) break;
      if (character === "=" || character === ":") {
        next += 1;
        continue;
      }
      const nameEnd = until(next, (part) => endsWord(part) || part === "=" || part === ":");
      const name = text.slice(next, nameEnd).toLowerCase();
      next = until(nameEnd, (part) => part !== " ");
      if (next >= end || (text[next] !== "=" && text[next] !== ":")) {
        // `.class` and `#id` are attributes too.
        if (!/^[.#]/.test(name)) words += 1;
        // A word at the very end may still turn into a name.
        if (words > 1 && next < end) break;
        continue;
      }
      names += 1;
      let valueStart = until(next + 1, (part) => part !== " ");
      let valueEnd = until(valueStart, endsWord);
      next = valueEnd;
      const quote = valueStart < end ? text.charAt(valueStart) : "";
      if (quote === '"' || quote === "'") {
        valueStart += 1;
        const close = until(valueStart, (part) => part === quote || "{}\n".includes(part));
        if (close < end && text[close] === quote) {
          valueEnd = close;
          next = close + 1;
        }
      }
      const value = text.slice(valueStart, Math.max(valueStart, valueEnd)).trim();
      let valid: boolean;
      if (name === "rank") {
        const rank = /^\+?0*[123]$/.test(value) ? MARK_RANKS.find((known) => known === Number(value)) : undefined;
        all = { ...all, rank: rank ?? all.rank };
        valid = rank !== undefined;
      } else if (name === "tone") {
        const tone = MARK_TONES.find((known) => known === value.toLowerCase());
        all = { ...all, tone: tone ?? all.tone };
        valid = tone !== undefined;
      } else continue;
      all = { ...all, recognized: true };
      if (valid && words === 0) lead = { ...all, end: next };
    }
    if (closed) {
      if (spaced ? all.recognized && words === 0 : words === 0 || names === 0 || lead.recognized) return { ...all, end: next + 1 };
    } else if (streaming && next === end) {
      const begun = text.slice(brace + 1, end).trimStart();
      const mayName = (name: string) => name.startsWith(begun) || begun.startsWith(name);
      if (!spaced || mayName("rank") || mayName("tone")) return { ...all, end, cutOff: true };
    }
    return spaced ? nothing : lead;
  }
}

/** Where the last run of each number of backticks starts, so that a run nothing closes costs no search. */
function lastBacktickRuns(text: string, from: number, end: number): Map<number, number> {
  const last = new Map<number, number>();
  for (let at = text.indexOf("`", from); at >= 0 && at < end; ) {
    const ticks = runLength(text, at, end);
    last.set(ticks, at);
    at = text.indexOf("`", at + ticks);
  }
  return last;
}

function afterBacktickRun(text: string, from: number, end: number, ticks: number): number {
  for (let at = text.indexOf("`", from); at >= 0 && at < end; ) {
    const run = runLength(text, at, end);
    if (run === ticks) return at + run;
    at = text.indexOf("`", at + run);
  }
  return end;
}

/** What a line is, as far as marks need to know. */
interface Line {
  /** Block quote markers in front. */
  quotes: number;
  /** Columns in front of the content, after the quote markers. */
  indent: number;
  /** It starts a list item. */
  item: boolean;
  kind: "blank" | "text" | "heading" | "tableRow" | "rule" | "fence";
  /** The run of backticks or tildes of a fence, and whether nothing follows it, so it can close one. */
  run: string;
  bare: boolean;
}

function readLine(source: string): Line {
  let end = source.length;
  while (end > 0 && " \t\n\r\f".includes(source.charAt(end - 1))) end -= 1;
  const text = source.slice(0, end);
  const line: Line = { quotes: 0, indent: 0, item: false, kind: "blank", run: "", bare: false };
  const last = text.at(-1) ?? "";
  // How much of the end of the line is one rule character and blanks.
  let ruleStart = text.length;
  if (last !== "" && "-=*_".includes(last)) while (ruleStart > 0 && (last + " \t").includes(text.charAt(ruleStart - 1))) ruleStart -= 1;
  let at = 0;
  for (;;) {
    while (text[at] === " " || text[at] === "\t") {
      line.indent += text[at] === "\t" ? 4 : 1;
      at += 1;
    }
    if (text[at] === ">" && (line.indent < 4 || line.item)) {
      line.quotes += 1;
      line.indent = 0;
      at += text[at + 1] === " " ? 2 : 1;
      continue;
    }
    if (at >= ruleStart && at < text.length && text.slice(at).replace(/[ \t]/g, "").length >= 3) {
      line.kind = "rule";
      return line;
    }
    const marker = /^(?:[-*+]|\d{1,9}[.)])(?=[ \t\n\f\r]|$)/.exec(text.slice(at, at + 11))?.[0].length ?? 0;
    // The slice may end right behind a marker the line goes on after.
    if (marker === 0 || (at + marker < text.length && !/\s/.test(text.charAt(at + marker)))) break;
    line.item = true;
    line.indent += marker;
    at += marker;
  }
  const rest = text.slice(at);
  const first = rest.charAt(0);
  if (first === "") return line;
  line.kind = first === "|" ? "tableRow" : /^#{1,6}(?:\s|$)/.test(rest) ? "heading" : "text";
  if (first === "`" || first === "~") {
    const length = runLength(rest, 0);
    if (length >= 3 && (first === "~" || !rest.includes("`", length))) {
      line.kind = "fence";
      line.run = rest.slice(0, length);
      line.bare = length === rest.length;
    }
  }
  return line;
}

function closesFence(line: Line, open: Line): boolean {
  return (
    line.kind === "fence" &&
    line.bare &&
    !line.item &&
    line.run.startsWith(open.run) &&
    line.quotes === open.quotes &&
    line.indent <= open.indent + 3
  );
}

/** Finds the marks of a message, or null when it cannot hold one. */
export function scanInlineMarks(text: string, streaming = false): InlineMarkScan | null {
  let lastOpener = text.lastIndexOf(OPENER);
  if (streaming) for (let length = 1; length < OPENER.length; length += 1) {
    if (!text.endsWith(OPENER.slice(0, length))) continue;
    lastOpener = text.length - length;
    break;
  }
  if (lastOpener < 0) return null;
  const scanner = new Scanner(text, streaming);
  scanner.blocks(lastOpener);
  return scanner;
}

function replaceRanges(text: string, ranges: ReadonlyArray<readonly [start: number, end: number, shown?: string]>): string {
  if (ranges.length === 0) return text;
  const kept: string[] = [];
  let at = 0;
  for (const [start, end, shown = ""] of ranges) {
    kept.push(text.slice(at, start), shown);
    at = end;
  }
  kept.push(text.slice(at));
  return kept.join("");
}

/** A message without mark syntax. The Markdown inside the marks stays. */
export function stripInlineMarks(text: string, streaming = false): string {
  return replaceRanges(text, scanInlineMarks(text, streaming)?.cuts ?? []);
}

/**
 * What a message still being written shows, as the source of a finished one: an open mark is its text until it closes, and
 * syntax cut off at the end is not there yet. Text without anything open is returned as it is.
 */
export function holdBackIncompleteMark(text: string): string {
  const pending = scanInlineMarks(text, true)?.pending ?? [];
  return replaceRanges(text, pending.toSorted((left, right) => left[0] - right[0]));
}
