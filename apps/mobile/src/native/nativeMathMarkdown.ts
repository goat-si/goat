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
// #6066's rule for notes, one UTF-16 unit on each side: their checkbox guard matches this copy.
const adjacent = /[\p{L}\p{N}]/u;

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
  if (!source.includes("$")) return source;
  return applyEdits(source, commonMarkCjkEmphasisEdits(source, { formulas: [], textDollars: "all" }));
}

function scan(source: string) {
  let fence = "";
  let ticks = 0;
  let open: { at: number; mark: string; close: string } | undefined;
  const edits: Edit[] = [];
  const formulas: Array<MarkdownFormula & { mark: string }> = [];
  // Dollars escaped here reach MD4C as text. Ones the scan skips (an indented line, a link
  // destination) stay unclassified: MD4C may still typeset them.
  const textDollars = new Set<number>();
  function literal(at: number, mark: string) {
    if (mark.startsWith("$")) for (let i = 0; i < mark.length; i++) textDollars.add(at + i);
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
      if (!ticks || ticks === mark.length) ticks = ticks ? 0 : mark.length;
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
  return { edits, formulas, textDollars, settled: !fence && !ticks };
}

/** Whether the scan ends outside code, so text after it is scanned the same way on its own. */
export function nativeMathSettles(source: string): boolean {
  return scan(source).settled;
}

/**
 * The display copy for MD4C with math on. Emphasis around a formula is repaired unless the
 * caller keeps its own display copy: notes match checkbox taps against theirs, so they get
 * #6066's copy unchanged.
 */
export function nativeMathMarkdown(source: string, repairEmphasis = true): string {
  if (!/\$|\\[()[\]]/.test(source)) return source;
  const { edits, formulas, textDollars } = scan(source);
  if (formulas.length === 0 && edits.length === 0) return source;
  // Emphasis around a formula before a CJK particle (**확률 $p$**로) needs a joiner beside
  // the formula. Only typeset formulas are opaque; every other dollar reaches MD4C as text.
  const emphasis = repairEmphasis ? commonMarkCjkEmphasisEdits(source, { formulas, textDollars }) : [];
  const startsAt = new Map(emphasis.map((edit) => [edit.start, edit.text]));
  const endsAt = new Map(emphasis.map((edit) => [edit.end, edit.text]));
  for (const formula of formulas) {
    if (!formula.mark.startsWith("$")) continue;
    const single = formula.mark === "$";
    const convert = repairEmphasis
      ? needsBrackets(source, formula, startsAt, endsAt, single)
      : adjacent.test(source[formula.end] ?? "") || adjacent.test(source[formula.start - 1] ?? "");
    if (convert) {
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

function needsBrackets(
  source: string,
  formula: MarkdownFormula,
  startsAt: ReadonlyMap<number, string>,
  endsAt: ReadonlyMap<number, string>,
  single: boolean,
): boolean {
  const before = endsAt.get(formula.start)?.slice(-1) || codePointBefore(source, formula.start);
  const after = startsAt.get(formula.end)?.[0] ?? codePointAt(source, formula.end);
  const body = source.slice(formula.start + formula.open, formula.end - formula.close);
  // MD4C would miss "$x$는" or a dollar beside a joiner; bracket math has no flanking rule.
  return (
    ((before !== "" && !boundary.test(before)) || (after !== "" && !boundary.test(after))) &&
    bracketSafe(body, single ? ")" : "]")
  );
}
