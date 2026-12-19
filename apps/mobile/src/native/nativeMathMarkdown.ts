import {
  commonMarkCjkEmphasisEdits,
  type MarkdownFormula,
} from "@goat2/shared/markdownCjkEmphasis";
import { DOT_LINE_TERMINATORS, parseFenceOpenerLine } from "@goat2/client/fence-opener";

// Feed the installed MD4C fork a display copy. Source, link targets and code remain authored.
// Pair one candidate at a time so failed openers cannot trigger repeated suffix searches.
// Match container prefixes before treating indentation as code. Keep autolinks and
// destinations opaque because MD4C preserves backslashes in those URLs.
const tokens = /^[ \t]*(?:>[ \t]*|(?:[-+*]|\d{1,9}[.)])[ \t]+)*(`{3,}|~{3,})([^\n]*)|^(?: {4}|\t)[^\n]*|\n[ \t]*\n|<[^\s<>`]+[:@][^\s<>`]*>|(?:https?:\/\/|www\.)[^\s<>`]+|\]\((?:\\.|[^()\\\n]|\([^()\\\n]*\))*\)|`+|\\.|\$+/gim;
// #6066's rule, one UTF-16 unit on each side: MD4C misses "$x$는", so such a formula takes brackets.
const adjacent = /[\p{L}\p{N}]/u;
const WORD_JOINER = "\u2060";

type Edit = { start: number; end: number; text: string };

// Container prefix (quotes, list markers) of a line, and a fence opener after it, as in tokens.
const CONTAINER = /^[ \t]*(?:>[ \t]*|(?:[-+*]|\d{1,9}[.)])[ \t]+)*/;

/**
 * A fence after container prefixes (the former "CONTAINER(`{3,}|~{3,})(.*)$" regex, which retried
 * every shorter run): a run can only follow the longest prefix, since no prefix piece ends before ` or ~.
 */
export function containerFenceLine(line: string): { readonly fence: string; readonly rest: string } | null {
  const prefix = CONTAINER.exec(line)?.[0].length ?? 0;
  const opener = parseFenceOpenerLine(line.slice(prefix), { indent: "none", forbiddenInInfo: DOT_LINE_TERMINATORS });
  return opener ? { fence: opener.fence, rest: opener.info } : null;
}
const MATH = /\$|\\[([]/;

// The scan reads every marker line as a fence. Indented four columns or by a tab, it can be a
// paragraph continuation or code to MD4C, and a backtick in a backtick fence's info string makes
// the line a code span; the parsers then read the lines the scan skips as prose.
function ambiguousFence(line: string, marker: string, info: string): boolean {
  const prefix = line.slice(0, line.length - marker.length - info.length);
  return /[ ]{4}|\t/.test(prefix) || (marker.startsWith("`") && info.includes("`"));
}

// Micromark pairs each emphasis run by searching back through its paragraph, so a run costs time
// in the paragraph's length. The repair parses the reply twice more than goat2 and reads formula
// bodies that remark-math hid, so a reply over this many runs times characters, summed over its
// blank-line chunks (no paragraph crosses one), keeps goat2's copy.
const PARSE_WORK_BUDGET = 1_000_000;

function withinParseBudget(source: string): boolean {
  let work = 0;
  for (const chunk of source.split(/\n[ \t\r]*\n/)) {
    work += (chunk.match(/[*_~]+/g)?.length ?? 0) * chunk.length;
    if (work > PARSE_WORK_BUDGET) return false;
  }
  return true;
}

// Remark and MD4C expand a tab in indentation differently (list prose or code), so a copy
// with one outside fences keeps #6066's display.
function tabIndented(source: string): boolean {
  if (!source.includes("\t")) return false;
  let fence = "";
  for (const line of source.split(/\r\n?|\n/)) {
    const marker = containerFenceLine(line);
    if (marker) {
      if (!fence) fence = marker.fence;
      else if (marker.fence.startsWith(fence) && !marker.rest.trim()) fence = "";
    } else if (!fence && CONTAINER.exec(line)![0].includes("\t")) return true;
  }
  return false;
}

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

function scan(source: string) {
  let fence = "";
  let fenceAmbiguous = false;
  let ticks = 0;
  let open: { at: number; mark: string; close: string } | undefined;
  const edits: Edit[] = [];
  const formulas: Array<MarkdownFormula & { mark: string }> = [];
  // Dollars escaped here reach MD4C as text. Ones the scan skips (an indented line, a link
  // destination) stay unclassified: MD4C may still typeset them.
  const textDollars = new Set<number>();
  // Text the scan skips may be prose to MD4C, which resolves bracket math before code spans,
  // links and images (a dollar there is consumed with them first). A bracket opener in a skipped
  // destination, autolink or code span, or any opener on a skipped indented line, could pair
  // with a closer this pass adds, so such a copy gets no repair.
  let skippedMath = false;
  const lastMath = Math.max(source.lastIndexOf("$"), source.lastIndexOf("\\("), source.lastIndexOf("\\["));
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
      const ambiguous = ambiguousFence(mark, marker, match[2]!);
      if (!fence) {
        fence = marker;
        fenceAmbiguous = ambiguous;
        if (ambiguous && MATH.test(match[2]!)) skippedMath = true;
      } else if (marker.startsWith(fence) && !match[2]!.trim()) {
        fence = "";
        // MD4C may keep the fence open, so text the scan reads next can be code to it.
        if (ambiguous && at < lastMath) skippedMath = true;
      }
      continue;
    }
    if (fence) {
      if (fenceAmbiguous && MATH.test(mark)) skippedMath = true;
      continue;
    }
    // Check a skipped indented line before any other skip (an open code span or display).
    if (/^(?: {4}|\t)/.test(mark) && /\$|\\[([]/.test(mark)) skippedMath = true;
    if (mark.startsWith("`")) {
      reject();
      if (!ticks || ticks === mark.length) ticks = ticks ? 0 : mark.length;
      continue;
    }
    if (ticks) {
      if (/\\[([]/.test(mark)) skippedMath = true;
      continue;
    }
    if ((open?.mark === "$$" || open?.mark === "\\[") && /^[ \t]/.test(mark)) continue;
    if (mark.startsWith("\\") && !/^\\[()[\]]$/.test(mark)) continue;
    if (!mark.startsWith("$") && !mark.startsWith("\\")) {
      if (/\\[([]/.test(mark)) skippedMath = true;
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
  return { edits, formulas, textDollars, skippedMath, settled: !fence && !ticks };
}

/** Whether the scan ends outside code, so text after it is scanned the same way on its own. */
export function nativeMathSettles(source: string): boolean {
  return scan(source).settled;
}

/** Whether the whole copy may get the emphasis repair: no ambiguous indent, within the budget. */
export function nativeMathRepairs(source: string): boolean {
  return !scan(source).skippedMath && !tabIndented(source) && withinParseBudget(source);
}

/**
 * The display copy for MD4C with math on. Emphasis around a formula in prose is repaired unless
 * the caller keeps its own display copy: notes match checkbox taps against theirs, so they get
 * #6066's copy unchanged. The repair never edits code, destinations or definitions.
 */
export function nativeMathMarkdown(source: string, repairEmphasis = true): string {
  if (!/\$|\\[()[\]]/.test(source)) return source;
  const { edits, formulas, textDollars, skippedMath } = scan(source);
  if (formulas.length === 0 && edits.length === 0) return source;
  // Emphasis around a formula before a CJK particle (**확률 $p$**로) needs a joiner beside
  // the formula. Only typeset formulas are opaque; every other dollar reaches MD4C as text.
  const repair = repairEmphasis && !skippedMath && !tabIndented(source) && withinParseBudget(source);
  const emphasis = repair ? commonMarkCjkEmphasisEdits(source, { formulas, textDollars }) : [];
  // A joiner beside a dollar formula would stop MD4C from closing it; bracket math has no
  // flanking rule (enrmrkd.c:3336), unless its body holds the closer.
  const joined = new Set<number>();
  for (const edit of emphasis) {
    if (edit.text.startsWith(WORD_JOINER)) joined.add(edit.start);
    if (edit.text.endsWith(WORD_JOINER)) joined.add(edit.end);
  }
  for (const formula of formulas) {
    if (!formula.mark.startsWith("$")) continue;
    const single = formula.mark === "$";
    const body = source.slice(formula.start + formula.open, formula.end - formula.close);
    const convert =
      adjacent.test(source[formula.end] ?? "") ||
      adjacent.test(source[formula.start - 1] ?? "") ||
      ((joined.has(formula.start) || joined.has(formula.end)) && bracketSafe(body, single ? ")" : "]"));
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
