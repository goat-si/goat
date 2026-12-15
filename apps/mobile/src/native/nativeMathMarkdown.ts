import {
  commonMarkCjkEmphasisEdits,
  type MarkdownFormula,
} from "@goat2/shared/markdownCjkEmphasis";

// Feed the installed MD4C fork a display copy. Source, link targets and code remain authored.
// Pair one candidate at a time so failed openers cannot trigger repeated suffix searches.
// Match container prefixes before treating indentation as code. Keep autolinks and
// destinations opaque because MD4C preserves backslashes in those URLs.
const tokens = /^[ \t]*(?:>[ \t]*|(?:[-+*]|\d{1,9}[.)])[ \t]+)*(`{3,}|~{3,})([^\n]*)|^(?: {4}|\t)[^\n]*|\n[ \t]*\n|<[^\s<>`]+[:@][^\s<>`]*>|(?:https?:\/\/|www\.)[^\s<>`]+|\]\((?:\\.|[^()\\\n]|\([^()\\\n]*\))*\)|`+|\\.|\$+/gim;
// MD4C pairs a dollar only between Unicode whitespace or punctuation (enrmrkd.c:3700).
const boundary = /^(?:[\p{Zs}\t\n\v\f\r]|[\p{P}\p{S}])$/u;

type Edit = { start: number; end: number; text: string };

function accepts(body: string, single: boolean, after: string): boolean {
  if (!body.trim() || body.length > 4096 || /^(?:\*\*|__|~~)/.test(body)) return false;
  return !single || (!/^\s|\s$|[\r\n]/.test(body) && !/^[a-zA-Z0-9_]/.test(after)
    && !/^(?:loop|cxc-loop|goat:[\w-]+|[A-Z_][A-Z0-9_]+)(?:\s+[a-zA-Z]+)*$/.test(body));
}

// MD4C ends bracket math at the first backslash pair naming its closer (enrmrkd.c:3161). The
// scan skips indented lines inside a display formula, so such a body can hold that closer.
function bracketSafe(body: string, closer: string): boolean {
  for (let i = 0; i + 1 < body.length; i += body[i] === "\\" ? 2 : 1) {
    if (body[i] === "\\" && body[i + 1] === closer) return false;
  }
  return !/(?:^|[^\\])(?:\\\\)*\\$/.test(body);
}

function codePointBefore(text: string, index: number): string {
  const low = text.charCodeAt(index - 1);
  const pair = low >= 0xdc00 && low <= 0xdfff && /[\uD800-\uDBFF]/.test(text[index - 2] ?? "");
  return text.slice(pair ? index - 2 : Math.max(0, index - 1), index);
}

function codePointAt(text: string, index: number): string {
  const point = text.codePointAt(index);
  return point === undefined ? "" : String.fromCodePoint(point);
}

function applyEdits(source: string, edits: Edit[]): string {
  const parts: string[] = [];
  let start = 0;
  for (const edit of edits) {
    parts.push(source.slice(start, edit.start), edit.text);
    start = edit.end;
  }
  parts.push(source.slice(start));
  return parts.join("");
}

/** With math off MD4C reads every dollar as text, so emphasis beside one closes as on web. */
export function nativeDollarTextMarkdown(source: string): string {
  return source.includes("$") ? applyEdits(source, commonMarkCjkEmphasisEdits(source, [])) : source;
}

/**
 * The display copy for MD4C with math on. Emphasis around a formula is repaired unless the
 * caller keeps its own display copy (notes match checkbox taps against theirs).
 */
export function nativeMathMarkdown(source: string, repairEmphasis = true): string {
  if (!/\$|\\[()[\]]/.test(source)) return source;
  let fence = "";
  let ticks = 0;
  // Per run length, the paragraph end before which no closing run exists.
  const unclosedBefore = new Map<number, number>();
  let open: { at: number; mark: string; close: string } | undefined;
  const edits: Edit[] = [];
  const formulas: Array<MarkdownFormula & { mark: string }> = [];
  function literal(at: number, mark: string) {
    edits.push({ start: at, end: at + mark.length, text: mark.startsWith("$") ? "\\$".repeat(mark.length) : "\\" + mark });
  }
  function reject() {
    if (open) literal(open.at, open.mark);
    open = undefined;
  }
  for (const match of source.matchAll(tokens)) {
    const mark = match[0];
    const at = match.index;
    const marker = match[1];
    if (marker && !ticks) {
      reject();
      if (!fence) fence = marker;
      else if (marker.startsWith(fence) && !match[2]!.trim()) fence = "";
      continue;
    }
    if (fence) continue;
    if (mark.startsWith("`")) {
      reject();
      if (ticks) {
        if (ticks === mark.length) ticks = 0;
      } else if ((unclosedBefore.get(mark.length) ?? -1) <= at) {
        // As in MD4C, a run opens code only when a run of its length closes it in the paragraph.
        const blank = /\n[ \t]*\n/g;
        blank.lastIndex = at;
        const end = blank.exec(source)?.index ?? source.length;
        const run = /`+/g;
        run.lastIndex = at + mark.length;
        let closer: RegExpExecArray | null;
        while ((closer = run.exec(source)) && closer.index < end && closer[0].length !== mark.length);
        if (closer && closer.index < end) ticks = mark.length;
        else unclosedBefore.set(mark.length, end);
      }
      continue;
    }
    if (ticks) continue;
    if ((open?.mark === "$$" || open?.mark === "\\[") && /^[ \t]/.test(mark)) continue;
    if (mark.startsWith("\\") && !/^\\[()[\]]$/.test(mark)) continue;
    if (!mark.startsWith("$") && !mark.startsWith("\\")) {
      reject();
      continue;
    }
    if (open && mark === open.close) {
      const body = source.slice(open.at + open.mark.length, at);
      const after = source[at + mark.length] ?? "";
      // The scan pairs backslashes like MD4C, so a body cannot hold the bracket closer.
      if (accepts(body, mark === "$", after)) {
        const width = mark.length;
        formulas.push({ start: open.at, end: at + width, open: width, close: width, mark });
        open = undefined;
        continue;
      }
    }
    reject();
    if (mark === "$" || mark === "$$" || mark === "\\(" || mark === "\\[") {
      open = { at, mark, close: mark === "\\(" ? "\\)" : mark === "\\[" ? "\\]" : mark };
    } else literal(at, mark);
  }
  reject();
  if (formulas.length === 0 && edits.length === 0) return source;
  // Emphasis around a formula before a CJK particle (**확률 $p$**로) needs a joiner beside
  // the formula. Only typeset formulas are opaque; every other dollar reaches MD4C as text.
  const emphasis = repairEmphasis ? commonMarkCjkEmphasisEdits(source, formulas) : [];
  const startsAt = new Map(emphasis.map((edit) => [edit.start, edit.text]));
  const endsAt = new Map(emphasis.map((edit) => [edit.end, edit.text]));
  for (const formula of formulas) {
    if (!formula.mark.startsWith("$")) continue;
    const before = endsAt.get(formula.start)?.slice(-1) || codePointBefore(source, formula.start);
    const after = startsAt.get(formula.end)?.[0] ?? codePointAt(source, formula.end);
    const single = formula.mark === "$";
    const body = source.slice(formula.start + formula.open, formula.end - formula.close);
    // MD4C would miss "$x$는" or a dollar beside a joiner; bracket math has no flanking rule.
    if (
      ((before && !boundary.test(before)) || (after && !boundary.test(after))) &&
      bracketSafe(body, single ? ")" : "]")
    ) {
      edits.push(
        { start: formula.start, end: formula.start + formula.open, text: single ? "\\(" : "\\[" },
        { start: formula.end - formula.close, end: formula.end, text: single ? "\\)" : "\\]" },
      );
    }
  }
  edits.push(...emphasis);
  // Joiners at a formula edge sort before a replacement that starts there.
  edits.sort((a, b) => a.start - b.start || a.end - b.end);
  return applyEdits(source, edits);
}
