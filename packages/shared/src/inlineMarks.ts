// Inline marks: `:mark[text]{rank=1|2|3 tone=neutral|good|warn|danger}` in an assistant's Markdown. The parser is the
// directive pipeline (codexMarkdownDirectives.ts). This module holds the vocabulary, and what a message still streaming
// shows of a mark that is not finished yet.

export const MARK_DIRECTIVE_NAME = "mark";
export const MARK_RANKS = [1, 2, 3] as const;
export const MARK_TONES = ["neutral", "good", "warn", "danger"] as const;
export type MarkRank = (typeof MARK_RANKS)[number];
export type MarkTone = (typeof MARK_TONES)[number];

export const DEFAULT_MARK_RANK: MarkRank = 2;
export const DEFAULT_MARK_TONE: MarkTone = "neutral";

export function readMarkRank(value: unknown): MarkRank {
  const rank = Number(typeof value === "string" ? value.trim() || Number.NaN : (value ?? Number.NaN));
  return MARK_RANKS.find((known) => known === rank) ?? DEFAULT_MARK_RANK;
}

export function readMarkTone(value: unknown): MarkTone {
  const tone = typeof value === "string" ? value.trim().toLowerCase() : "";
  return MARK_TONES.find((known) => known === tone) ?? DEFAULT_MARK_TONE;
}

const NAME = `:${MARK_DIRECTIVE_NAME}`;
const OPENER = `${NAME}[`;
const UNFINISHED_ATTRIBUTES = /^\{[\w\s="'-]*$/;
const FENCE = /^ {0,3}(`{3,}(?![^`\n]*`)|~{3,})/;
// A line that starts a new block ends the paragraph a label could still be open in.
const BLOCK_START = /^[ \t]*(?:[-*+][ \t]|\d{1,9}[.)][ \t]|#{1,6}[ \t]|>|\|)/;

function lineEnd(text: string, from: number): number {
  const end = text.indexOf("\n", from);
  return end < 0 ? text.length : end;
}

/** The fence still open after `line`, given the one open before it. */
function fenceAfter(line: string, open: string | null): string | null {
  const marker = FENCE.exec(line)?.[1];
  if (open === null) return marker ?? null;
  return marker && marker[0] === open[0] && marker.length >= open.length && line.trim() === marker ? null : open;
}

function runLength(text: string, from: number, character: string): number {
  let end = from;
  while (text[end] === character) end += 1;
  return end - from;
}

/** Offset after the backtick run that closes the one at `from`, or -1 while it is open. */
function codeSpanEnd(text: string, from: number, length: number): number {
  for (let at = text.indexOf("`", from + length); at >= 0; ) {
    const run = runLength(text, at, "`");
    if (run === length) return at + run;
    at = text.indexOf("`", at + run);
  }
  return -1;
}

/** Offset of the `}` closing the attributes that start at `from`, or -1 when the text ends first. */
function attributesEnd(text: string, from: number): number {
  let quote = "";
  for (let at = from + 1; at < text.length; at += 1) {
    const character = text.charAt(at);
    if (quote) {
      if (character === quote) quote = "";
    } else if (character === '"' || character === "'") quote = character;
    else if (character === "}") return at;
  }
  return -1;
}

/**
 * What a message still streaming shows: a mark whose closing bracket or attributes have not arrived yet is its label
 * as plain text. Only the last paragraph can hold one, and text before the first unfinished mark keeps its offsets.
 * A finished message never goes through this: the parser drops what is left of an unfinished mark there.
 */
export function holdBackIncompleteMark(text: string): string {
  const lastBlank = text.lastIndexOf("\n\n");
  const start = lastBlank < 0 ? 0 : lastBlank + 2;
  if (text.indexOf(":m", start) < 0) return text;

  let fence: string | null = null;
  for (let line = 0; line < start; ) {
    const end = lineEnd(text, line);
    fence = fenceAfter(text.slice(line, end), fence);
    line = end + 1;
  }

  const cuts: Array<readonly [start: number, end: number]> = [];
  let open: Array<{ readonly at: number; depth: number }> = [];
  let at = start;
  let newLine = true;
  while (at < text.length) {
    if (newLine) {
      newLine = false;
      const end = lineEnd(text, at);
      const line = text.slice(at, end);
      const wasFenced = fence !== null;
      fence = fenceAfter(line, fence);
      if (wasFenced || fence !== null) {
        open = [];
        at = end + 1;
        newLine = true;
        continue;
      }
      if (line.trim() === "" || BLOCK_START.test(line)) open = [];
    }
    const character = text.charAt(at);
    if (character === "\n") newLine = true;
    if (character === "\\") {
      at += 2;
      continue;
    }
    if (character === "`") {
      const run = runLength(text, at, "`");
      const end = codeSpanEnd(text, at, run);
      // An open code span may still close around everything after it.
      if (end < 0) break;
      at = end;
      continue;
    }
    if (character === ":" && text.charAt(at - 1) !== ":") {
      if (text.startsWith(OPENER, at)) {
        open.push({ at, depth: 0 });
        at += OPENER.length;
        continue;
      }
      if (text.length - at >= 2 && NAME.startsWith(text.slice(at, at + OPENER.length))) {
        cuts.push([at, text.length]);
        break;
      }
    }
    const label = open.at(-1);
    if (label && character === "[") label.depth += 1;
    if (label && character === "]") {
      if (label.depth > 0) label.depth -= 1;
      else {
        open.pop();
        const next = at + 1;
        const end = text.charAt(next) === "{" ? attributesEnd(text, next) : next < text.length ? at : -1;
        if (end < 0) {
          cuts.push([label.at, label.at + OPENER.length], [at, text.length]);
          break;
        }
        at = end;
      }
    }
    at += 1;
  }
  for (const label of open) cuts.push([label.at, label.at + OPENER.length]);
  if (cuts.length === 0) return text;

  cuts.sort((left, right) => left[0] - right[0]);
  return applyCuts(text, cuts);
}

/** Whether text right after a mark is only attributes that never closed, as in `:mark[key]{rank=1`. */
export function isUnfinishedMarkAttributes(text: string): boolean {
  return UNFINISHED_ATTRIBUTES.test(text);
}

function applyCuts(text: string, cuts: ReadonlyArray<readonly [start: number, end: number]>): string {
  const kept: string[] = [];
  let cursor = 0;
  for (const [from, to] of cuts) {
    kept.push(text.slice(cursor, from));
    cursor = to;
  }
  kept.push(text.slice(cursor));
  return kept.join("");
}
