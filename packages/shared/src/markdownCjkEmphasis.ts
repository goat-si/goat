import type { Root, RootContent } from "mdast";
import { unicodePunctuation } from "micromark-util-character";
import type { Code, Construct, TokenizeContext } from "micromark-util-types";
import remarkCjkFriendly from "remark-cjk-friendly/parseOnly";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import { unified, type Processor } from "unified";

const CJK = /[\p{Script=Hangul}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Han}]/u;
const PUNCTUATION = /[\p{P}\p{S}]/u;
const WORD_JOINER = "\u2060";

// Micromark exposes a UTF-16 unit at either edge. Reassemble a supplementary
// ideograph only when the adjacent unit is a surrogate.
function neighbour(context: TokenizeContext, code: Code, previous: boolean): Code {
  if (code === null || code < 0xd800 || code > 0xdfff) return code;
  const here = context.now();
  const index = here._bufferIndex;
  if (index < (previous ? 2 : 0)) return code;
  const start = previous ? { ...here, _bufferIndex: index - 2 } : here;
  const end = previous ? here : { ...here, _bufferIndex: index + 2 };
  const pair = context.sliceSerialize({ start, end }).codePointAt(0);
  return pair !== undefined && pair >= 0x10000 ? pair : code;
}

function cjk(code: Code): boolean {
  return code !== null && code > 127 && CJK.test(String.fromCodePoint(code));
}

// Keep micromark's escapes, pairing, rule of three, GFM options and source positions.
// Only its inline tokenizer sees these runs, never a code span or link destination.
function withCjkFlanking(construct: Construct): Construct {
  return {
    ...construct,
    tokenize(effects, ok, nok) {
      const before = neighbour(this, this.previous, true);
      return construct.tokenize.call(
        this,
        effects,
        (after) => {
          const token = this.events.at(-1)?.[1];
          if (
            token &&
            (construct.name === "attention" || token.end.offset - token.start.offset === 2)
          ) {
            const next = neighbour(this, after, false);
            if (cjk(before) && unicodePunctuation(next)) token._open = true;
            if (cjk(next) && unicodePunctuation(before)) token._close = true;
          }
          return ok(after);
        },
        nok,
      );
    },
  };
}

/** Install after GFM. The existing CJK plugin handles stars, but excludes intraword
 * underscores and does not participate in the GFM strikethrough tokenizer. */
export function remarkCjkEmphasis(this: Processor) {
  remarkCjkFriendly.call(this);
  for (const extension of this.data().micromarkExtensions ?? []) {
    const text = extension.text;
    if (!text) continue;
    for (const [code, name] of [
      [95, "attention"],
      [126, "strikethrough"],
    ] as const) {
      const entry = text[code];
      if (!entry) continue;
      const wrap = (construct: Construct) =>
        construct.name === name ? withCjkFlanking(construct) : construct;
      text[code] = Array.isArray(entry) ? entry.map(wrap) : wrap(entry);
    }
  }
}

const emphasisParser = unified().use(remarkParse).use(remarkCjkEmphasis).freeze();
const extendedParser = unified()
  .use(remarkParse)
  .use(remarkGfm, { singleTilde: false })
  .use(remarkCjkEmphasis)
  .use(remarkMath)
  .freeze();
// A caller that names its formulas and text dollars has already decided all math. Its masked
// copy is parsed without math syntax, which MD4C would read differently (\[ blocks, $$ flows).
const maskedParser = unified()
  .use(remarkParse)
  .use(remarkGfm, { singleTilde: false })
  .use(remarkCjkEmphasis)
  .freeze();

type Node = Root | RootContent;
type Mark = {
  start: number;
  end: number;
  size: number;
  left: boolean;
  right: boolean;
  mixed: boolean;
};
type Edit = { start: number; end: number; text: string };
// Each whitespace run follows a pipe or a cell, so no run can be split two ways (linear time).
const TABLE_DELIMITER = /^\|?[ \t]*:?-+:?[ \t]*(?:\|[ \t]*:?-+:?[ \t]*)*(?:\|[ \t]*)?$/;

// A pipe after an even run of backslashes (none, or an escaped backslash) splits a cell.
function hasUnescapedPipe(text: string): boolean {
  for (let at = text.indexOf("|"); at >= 0; at = text.indexOf("|", at + 1)) {
    let slashes = 0;
    while (text[at - 1 - slashes] === "\\") slashes++;
    if (slashes % 2 === 0) return true;
  }
  return false;
}

/**
 * Whether a line is a GFM delimiter row with at least one pipe. MD4C and remark can still
 * disagree about which lines above it form a table (a pipe in a code span), so pipes beside it
 * stay cautious. One pass per line, so a long run of spaces costs linear time.
 */
export function hasTableDelimiterRow(text: string): boolean {
  if (!text.includes("|") || !text.includes("-")) return false;
  for (const line of text.split(/\r\n?|\n/)) {
    if (!line.includes("|") || !line.includes("-")) continue;
    let start = 0;
    while (start < line.length && (line[start] === " " || line[start] === "\t" || line[start] === ">")) start++;
    if (TABLE_DELIMITER.test(line.slice(start))) return true;
  }
  return false;
}
/** A closed formula that a math-enabled display parser typesets verbatim, with its delimiter widths. */
export type MarkdownFormula = { start: number; end: number; open: number; close: number };
/**
 * What a display parser typesets: its closed formulas, and the dollars it reads as text
 * (offsets into markdown). Any other dollar may still start a formula.
 */
export type MarkdownMath = {
  formulas: ReadonlyArray<MarkdownFormula>;
  textDollars: ReadonlySet<number>;
};

function charBefore(text: string, index: number): string {
  const low = text.charCodeAt(index - 1);
  const high = text.charCodeAt(index - 2);
  const pair = low >= 0xdc00 && low <= 0xdfff && high >= 0xd800 && high <= 0xdbff;
  return text.slice(pair ? index - 2 : index - 1, index);
}

function charAt(text: string, index: number): string {
  const codePoint = text.codePointAt(index);
  return codePoint === undefined ? "" : String.fromCodePoint(codePoint);
}

// Only symmetric, complete delimiter runs can be passed to MD4C safely. Coalesce
// the two nested nodes of ***x*** and reject partially consumed runs.
function nativeMarks(source: string, block: Node) {
  const marks = new Map<number, Mark>();
  const codeEnds = new Map<number, number>();
  const collect = (node: Node, parent?: Mark): boolean => {
    const start = node.position?.start.offset;
    const end = node.position?.end.offset;
    if (start === undefined || end === undefined) return false;
    if (node.type === "inlineCode") codeEnds.set(start, end);
    if (node.type === "text" && AUTOLINK.test(node.value)) return false;
    if (node.type === "link" || node.type === "linkReference" || node.type === "html") return false;
    if (node.type === "emphasis" || node.type === "strong" || node.type === "delete") {
      const marker = source[start];
      let size = node.type === "emphasis" ? 1 : 2;
      let mixed = false;
      let children = node.children;
      const inner = children[0];
      if (
        children.length === 1 &&
        (inner?.type === "strong" || inner?.type === "emphasis") &&
        node.type !== inner.type &&
        node.type !== "delete" &&
        (source[start + size] === marker ||
          CJK.test(charBefore(source, start)) ||
          CJK.test(charAt(source, end)))
      ) {
        mixed = source[start + size] !== marker;
        size = 3;
        children = inner.children;
      }
      if (
        source[start - 1] === marker ||
        source[start + size] === marker ||
        source[end - size - 1] === marker ||
        source[end] === marker
      )
        return false;
      // When a joiner separates adjacent runs, the inner one now has a
      // word neighbour too. Propagate eligibility inward through the stack.
      const left =
        parent && parent.start + parent.size === start
          ? parent.left
          : CJK.test(charBefore(source, start));
      const right =
        parent && parent.end - parent.size === end ? parent.right : CJK.test(charAt(source, end));
      const mark = { start, end, size, left, right, mixed };
      marks.set(start, mark);
      marks.set(end - size, mark);
      return children.every((child) => collect(child, mark));
    }
    return !("children" in node) || node.children.every((child) => collect(child));
  };
  return collect(block) && marks.size ? { marks, codeEnds } : undefined;
}

const AUTOLINK = /:\/\/|www\.|@/i;
const ESCAPABLE = /[!-\/:-@\[-`{-~]/;

// Walk the block once in source order. A rejected block never publishes partial
// edits. Skip over code even when it contains native marks (e.g. `IMG_3390~3392`).
function blockEdits(source: string, block: Node, formulaEnds?: ReadonlyMap<number, number>): Edit[] {
  const start = block.position?.start.offset;
  const end = block.position?.end.offset;
  if (start === undefined || end === undefined) return [];
  const ranges = nativeMarks(source, block);
  if (!ranges) return [];
  const pending: Edit[] = [];
  let depth = 0;
  let dollar = 0;
  let beforeFormula = 0;
  const syntax = /[\\`$*|~=^_%]/g;
  const text = source.slice(start, end);
  let match: RegExpExecArray | null;
  while ((match = syntax.exec(text))) {
    const i = start + match.index;
    const codeEnd = ranges.codeEnds.get(i);
    if (codeEnd !== undefined) {
      syntax.lastIndex = codeEnd - start;
      continue;
    }
    // A typeset formula is one atom. Its pipes stay visible to the table parser only.
    const formulaEnd = formulaEnds?.get(i);
    if (formulaEnd !== undefined) {
      syntax.lastIndex = formulaEnd - start;
      continue;
    }
    const ch = source[i];
    if (ch === "\\" && ESCAPABLE.test(source[i + 1] ?? "")) {
      syntax.lastIndex++;
      continue;
    }
    // MD4C and remark can disagree on math boundaries. Never edit inside a
    // potential formula or change the pairing of an overlapping delimiter.
    if (ch === "$") {
      if (depth) return [];
      let j = i + 1;
      while (source[j] === "$") j++;
      const width = j - i;
      // A price can precede code containing a dollar. Keep edits provisional
      // until a matching run *outside* code proves this was a formula. MD4C
      // can recognize that pair even when remark exposes its contents.
      // Protect a formula before a CJK particle even when MD4C falls
      // back to text. A price followed by a new opener ("$5, $한 ...")
      // must still let that second run open the actual formula.
      const before = charBefore(source, i);
      const after = charAt(source, j);
      const canOpen = !before || /[\s\p{P}\p{S}]/u.test(before);
      const canClose = !after || /[\s\p{P}\p{S}]/u.test(after);
      if (width === dollar && canClose) {
        pending.length = beforeFormula;
        dollar = 0;
      } else {
        if (width === dollar && CJK.test(after) && !/\s/.test(before)) {
          pending.length = beforeFormula;
          dollar = 0;
        }
        if (width <= 2 && canOpen) {
          dollar = width;
          beforeFormula = pending.length;
        }
      }
      syntax.lastIndex = j - start;
      continue;
    }
    const mark = ranges.marks.get(i);
    if (!mark) {
      if (depth && /[*|=^]/.test(ch ?? "")) return [];
      if (depth && (ch === "~" || ch === "_") && source[i + 1] === ch) return [];
      if (ch === "*") {
        // A new opener after a space cannot consume an earlier completed pair.
        if (!pending.length || !/\s/.test(source[i - 1] ?? "")) return [];
        while (text[syntax.lastIndex] === "*") syntax.lastIndex++;
      }
      continue;
    }
    const opening = i === mark.start;
    const j = i + mark.size;
    const left = mark.left && PUNCTUATION.test(charAt(source, mark.start + mark.size));
    const right = mark.right && PUNCTUATION.test(charBefore(source, mark.end - mark.size));
    const repair = opening ? left : right;
    if (mark.mixed || (ch === "_" && (left || right))) {
      // Joiners alone leave underscores intraword. Translate both ends of
      // the proven pair in MD4C's display copy only.
      pending.push({
        start: i,
        end: j,
        text:
          (repair && !opening ? WORD_JOINER : "") +
          "*".repeat(mark.size) +
          (repair && opening ? WORD_JOINER : ""),
      });
    } else if (repair) {
      const offset = opening ? j : i;
      pending.push({ start: offset, end: offset, text: WORD_JOINER });
    }
    depth += opening ? 1 : -1;
    syntax.lastIndex = j - start;
  }
  return pending;
}

// Only maximal runs qualify. In particular, **한국어** and very long runs
// of unmatched stars must not trigger a second Markdown parse.
function needsRepair(source: string): boolean {
  if (!/[*_~]/.test(source) || !CJK.test(source)) return false;
  for (const { 0: run, index } of source.matchAll(/\*+|_+|~+/g)) {
    if (run.length > 3 || (run[0] === "~" && run.length !== 2)) continue;
    const before = charBefore(source, index);
    const after = charAt(source, index + run.length);
    if (
      (CJK.test(before) && PUNCTUATION.test(after)) ||
      (CJK.test(after) && PUNCTUATION.test(before))
    )
      return true;
  }
  return false;
}

// The caller's scan pairs dollars without parsing Markdown. Trust a one-line pair only
// when it lies inside one run of prose text, so no emphasis, link, code span or table
// cell boundary falls between its dollars (a "$10 … 20$" price pair never does). MD4C may
// still typeset an untrusted pair, so blocks touching one, like blocks holding a formula
// over several lines, stay as authored.
function trustedFormulas(source: string, offset: number, formulas: ReadonlyArray<MarkdownFormula>) {
  const runs: Array<[number, number]> = [];
  const collect = (node: Node, prose: boolean) => {
    const inProse = prose || node.type === "paragraph" || node.type === "heading" || node.type === "tableCell";
    const start = node.position?.start.offset;
    const end = node.position?.end.offset;
    if (inProse && node.type === "text" && start !== undefined && end !== undefined) runs.push([start, end]);
    else if ("children" in node) for (const child of node.children) collect(child, inProse);
  };
  collect(maskedParser.parse(source), false);
  const trusted: MarkdownFormula[] = [];
  const skip: Array<[number, number]> = [];
  let run = 0;
  for (const formula of formulas) {
    const start = formula.start - offset;
    const end = formula.end - offset;
    const body = source.slice(start + formula.open, end - formula.close);
    if (/[\r\n]/.test(body)) {
      skip.push([start, end]);
      continue;
    }
    while (run < runs.length && runs[run]![1] <= start) run++;
    const span = runs[run];
    if (!hasUnescapedPipe(body) && span && span[0] <= start && end <= span[1]) trusted.push(formula);
    else skip.push([start, end]);
  }
  return { trusted, skip };
}

// MD4C reads a typeset formula as one punctuation-bounded atom and a known text
// dollar as text. Give remark the same view at the same offsets; a dollar of
// neither kind stays, so the paragraph keeps the cautious formula rules. Pipes
// and backslashes stay, so table cells split where MD4C splits them.
function maskFormulas(source: string, offset: number, math: MarkdownMath) {
  const parts: string[] = [];
  const ends = new Map<number, number>();
  const text = (from: number, to: number) =>
    source
      .slice(from, to)
      .replace(/\$/g, (dollar, at: number) =>
        math.textDollars.has(from + at + offset) ? "%" : dollar,
      );
  let cursor = 0;
  for (const formula of math.formulas) {
    const start = formula.start - offset;
    const end = formula.end - offset;
    if (start < cursor || end > source.length || start + formula.open > end - formula.close) continue;
    ends.set(start, end);
    parts.push(
      text(cursor, start),
      "%".repeat(formula.open),
      source.slice(start + formula.open, end - formula.close).replace(/[^\s|\\]/g, "x"),
      "%".repeat(formula.close),
    );
    cursor = end;
  }
  parts.push(text(cursor, source.length));
  return { masked: parts.join(""), ends };
}

/**
 * Edits that adapt only parsed CJK boundaries in MD4C's display copy, at offsets into markdown.
 * Without formulas a dollar may start a formula, so paragraphs where one could overlap emphasis
 * stay as authored. A display copy that knows what MD4C typesets passes it: the sorted formulas
 * become opaque and its text dollars are text. Edits never fall inside a formula.
 */
export function commonMarkCjkEmphasisEdits(
  markdown: string,
  math?: MarkdownMath,
): Edit[] {
  const offset = markdown.startsWith("\uFEFF") ? 1 : 0;
  const authored = markdown.slice(offset);
  if (math && !needsRepair(authored)) return [];
  const known = math ? trustedFormulas(authored, offset, math.formulas) : undefined;
  const mask = math && known
    ? maskFormulas(authored, offset, { formulas: known.trusted, textDollars: math.textDollars })
    : undefined;
  const source = mask ? mask.masked : authored;
  if (!needsRepair(source)) return [];
  const edits: Edit[] = [];
  let skipped = 0;
  const tables = mask !== undefined && hasTableDelimiterRow(authored);
  const visit = (node: Node) => {
    if (node.type === "paragraph" || node.type === "heading" || node.type === "tableCell") {
      const start = node.position?.start.offset ?? 0;
      const end = node.position?.end.offset ?? source.length;
      if (tables && node.type !== "tableCell" && hasUnescapedPipe(authored.slice(start, end))) return;
      // Blocks arrive in source order, so one forward cursor finds an overlapping pair.
      const spans = known?.skip ?? [];
      while (skipped < spans.length && spans[skipped]![1] <= start) skipped++;
      if (skipped < spans.length && spans[skipped]![0] < end) return;
      for (const edit of blockEdits(source, node, mask?.ends)) {
        edits.push({ start: edit.start + offset, end: edit.end + offset, text: edit.text });
      }
    } else if ("children" in node) node.children.forEach(visit);
  };
  // Most replies only need the attention tokenizer. Avoid the GFM autolink and
  // table scanners on that hot path.
  const parser = mask
    ? maskedParser
    : /[|$]|~~|\\[(\[]/.test(source)
      ? extendedParser
      : emphasisParser;
  visit(parser.parse(source));
  return edits;
}

/** Adapt only parsed CJK boundaries in MD4C's display copy. Keep source offsets
 * untouched in remark and avoid a parse entirely on ordinary streaming chunks. */
export function markdownWithCommonMarkCjkEmphasis(markdown: string): string {
  const edits = commonMarkCjkEmphasisEdits(markdown);
  if (edits.length === 0) return markdown;
  const parts: string[] = [];
  let offset = 0;
  for (const edit of edits) {
    parts.push(markdown.slice(offset, edit.start), edit.text);
    offset = edit.end;
  }
  parts.push(markdown.slice(offset));
  return parts.join("");
}
