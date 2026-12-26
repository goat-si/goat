// Parity-Pair: crates/goat2-client-core/src/quoted_reply.rs
// Quoted replies: the plain words of a quote block, messages saved before quotes were a field of their own, and the
// text an older host gets (docs/design/devlog/2026-12-25-quote-reply-ux.md). Both files work on code points and answer
// the same, held by crates/goat2-client-core/tests/fixtures/quoted-reply.json.
import { stripInlineMarks } from "./shared/inlineMarkText.ts";

const EXCERPT_MAX = 600;
/** Only this much of a message is read for its excerpt. */
const READ_MAX = 8_000;
const WORD_LOOKBACK = 40;
const LINK_MAX = 2_048;
const VISUAL_LANGS = new Set(["live-html", "chart-json", "genui", "interactive-card"]);

/** The longest part of a message a quote carries whole (goat2-contracts QUOTE_SELECTION_MAX_CHARS). */
export const QUOTE_SELECTION_MAX = 8_000;

/** A message saved with its quote written above the text. */
export interface LegacyQuote {
  /** The quoted Markdown, without its > marks. */
  readonly quoted: string;
  readonly excerpt: string;
  /** What the person wrote. */
  readonly body: string;
}

/** White space as Rust counts it too: the two languages' sets differ in U+0085 and U+FEFF, and neither is a space here
 * (goat2-contracts is_quote_space). */
const ONE_SPACE = /[\t-\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/;
const SPACES = /[\t-\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/;
const isSpace = (c: string | undefined): boolean => c !== undefined && ONE_SPACE.test(c);
function trim(text: string): string {
  let start = 0;
  let end = text.length;
  while (start < end && isSpace(text[start])) start++;
  while (end > start && isSpace(text[end - 1])) end--;
  return text.slice(start, end);
}
function trimEnd(text: string): string {
  let end = text.length;
  while (end > 0 && isSpace(text[end - 1])) end--;
  return text.slice(0, end);
}
/** Without the control characters the host refuses in a quote. */
export const withoutControls = (text: string): string => text.replace(/\p{Cc}/gu, (c) => (c === "\n" || c === "\t" ? c : ""));
const isWord = (c: string | undefined): boolean => c !== undefined && /^[A-Za-z0-9]$/.test(c);
const isPunctuation = (c: string | undefined): boolean => c !== undefined && /^[!-/:-@[-`{-~]$/.test(c);
const normal = (text: string): string => text.replaceAll("\r\n", "\n").replaceAll("\r", "\n");

/** The words of markdown for a quote block, at most 600 characters: no Markdown marks, a link as its label, a table as
 * its header cells, a code block as its first line. Never empty: a message without words reads "…". */
export function quoteExcerpt(markdown: string): string {
  const source = stripInlineMarks(normal(markdown));
  return plain(splitLines(source, false)?.body ?? source);
}

/** Splits a message that starts with a block quote, a blank line and then the person's words. The words may be missing
 * only when files were sent with it. Null for every other message. */
export function splitLegacyQuote(text: string, hasAttachments: boolean): LegacyQuote | null {
  if (!text.startsWith(">")) return null;
  const parts = splitLines(normal(text), hasAttachments);
  return parts && { ...parts, excerpt: plain(stripInlineMarks(parts.quoted)) };
}

/** A slash, a letter, then letters, digits, _, - or : up to a space: a command never carries a quote. */
export function isSlashCommand(text: string): boolean {
  const command = /^\/[A-Za-z][A-Za-z0-9_:-]*/.exec(trim(text));
  if (!command) return false;
  const next = trim(text)[command[0].length];
  return next === undefined || isSpace(next);
}

/** The text with the quote written above it: what a host without host_status.quotedReply receives. */
export function fallbackText(quote: { readonly excerpt: string; readonly selectedText?: string | undefined }, text: string): string {
  if (isSlashCommand(text)) return text;
  const lines = trim(normal(quote.selectedText ?? quote.excerpt)).split("\n");
  return lines.map((line) => (trim(line) === "" ? ">\n" : "> " + line + "\n")).join("") + "\n" + text;
}

function splitLines(text: string, hasAttachments: boolean): { quoted: string; body: string } | null {
  const lines = text.split("\n");
  const found = lines.findIndex((line) => !line.startsWith(">"));
  const end = found < 0 ? lines.length : found;
  if (end === 0 || trim(lines[end] ?? "") !== "") return null;
  const quoted = lines.slice(0, end).map((line) => line.slice(line[1] === " " ? 2 : 1)).join("\n");
  const skip = lines.slice(end).findIndex((line) => trim(line) !== "");
  const body = skip < 0 ? "" : lines.slice(end + skip).join("\n");
  return trim(quoted) === "" || (body === "" && !hasAttachments) ? null : { quoted, body };
}

function plain(source: string): string {
  // A code point is at most two units, so the slice bounds the spread.
  const lines = withoutControls([...source.slice(0, READ_MAX * 2)].slice(0, READ_MAX).join("")).split("\n");
  const out: string[] = [];
  for (let at = 0; at < lines.length;) {
    const line = lines[at++] ?? "";
    const open = fence(line);
    if (open) {
      let first = "";
      while (at < lines.length) {
        const inner = lines[at++] ?? "";
        const close = fence(inner);
        if (close && close.mark === open.mark && close.count >= open.count && close.lang === "") break;
        first ||= spaced(inner);
      }
      if (!VISUAL_LANGS.has(open.lang.toLowerCase())) out.push(first);
      continue;
    }
    if (line.includes("|") && isTableRule(lines[at])) {
      out.push(cells(line).map((cell) => spaced(inline([...cell]))).filter(Boolean).join(" · "));
      at++;
      while (lines[at]?.includes("|")) at++;
      continue;
    }
    if (!isRule(line)) out.push(spaced(inline([...blockText(line)])));
  }
  return clamp(out.filter(Boolean).join("\n")) || "…";
}

function fence(line: string): { mark: string; count: number; lang: string } | null {
  let indent = 0;
  while (line[indent] === " ") indent++;
  const mark = line[indent];
  if ((mark !== "`" && mark !== "~") || indent > 3) return null;
  let end = indent;
  while (line[end] === mark) end++;
  const info = trim(line.slice(end));
  if (end - indent < 3 || info.includes("`")) return null;
  return { mark, count: end - indent, lang: info.split(" ")[0] ?? "" };
}

const isTableRule = (line: string | undefined): boolean =>
  line !== undefined && line.includes("|") && line.includes("-") && /^[|\-: \t]+$/.test(trim(line));

function isRule(line: string): boolean {
  const marks = line.replace(/[ \t]/g, "");
  return marks.length >= 3 && "-*_".includes(marks.charAt(0)) && [...marks].every((c) => c === marks[0]);
}

function cells(line: string): string[] {
  const cells = [""];
  let escaped = false;
  for (const c of line) {
    if (c === "|" && !escaped) cells.push("");
    else cells.push((cells.pop() ?? "") + c);
    escaped = c === "\\" && !escaped;
  }
  return cells;
}

/** The line without its quote, heading, list and task marks. */
function blockText(line: string): string {
  let rest = trim(line);
  for (;;) {
    if (rest.startsWith(">")) {
      rest = trim(rest.slice(1));
      continue;
    }
    const marker = /^(?:(#{1,6})|[-*+]|\d{1,9}[.)])[ \t]/.exec(rest);
    if (!marker) return rest;
    let text = trim(rest.slice(marker[0].length));
    if (marker[1]) {
      let end = text.length;
      while (text[end - 1] === "#") end--;
      if (end === 0 || text[end - 1] === " " || text[end - 1] === "\t") text = text.slice(0, end);
    } else if (/^\[[ xX]\] /.test(text)) text = text.slice(4);
    rest = trim(text);
  }
}

const spaced = (line: string): string => trim(line).split(SPACES).join(" ");

function inline(text: readonly string[], depth = 0): string {
  const out: string[] = [];
  const closers = new Set<number>();
  // A mark whose closer was looked for in vain is not looked for again, so a line of openers stays linear.
  const missing = new Set<string>();
  for (let at = 0; at < text.length;) {
    const c = text[at] ?? "";
    if (closers.has(at)) {
      at++;
      continue;
    }
    if (c === "\\" && isPunctuation(text[at + 1])) {
      out.push(text[at + 1] ?? "");
      at += 2;
      continue;
    }
    if (c === "`") {
      const count = run(text, at);
      const start = at + count;
      const end = missing.has(c + count) ? -1 : closingTicks(text, start, count);
      if (end < 0) missing.add(c + count);
      out.push(text.slice(end < 0 ? at : start, end < 0 ? start : end).join(""));
      at = end < 0 ? start : end + count;
      continue;
    }
    const image = c === "!" && text[at + 1] === "[";
    if ((c === "[" || image) && depth < 4) {
      const open = image ? at + 1 : at;
      const found = link(text, open);
      if (found) {
        out.push(inline(text.slice(open + 1, found.label), depth + 1));
        at = found.end;
        continue;
      }
    }
    const close = c === "<" ? tag(text, at) : -1;
    if (close >= 0) {
      const inner = text.slice(at + 1, close).join("");
      if (inner.startsWith("http://") || inner.startsWith("https://")) out.push(inner);
      else if (inner.toLowerCase().startsWith("br")) out.push(" ");
      at = close + 1;
      continue;
    }
    if (c === "*" || c === "_" || c === "~") {
      const count = run(text, at);
      const start = at + count;
      if (!missing.has(c + count) && opens(text, at, count)) {
        const end = closingMark(text, start, c, count);
        if (end >= 0) {
          for (let i = end; i < end + count; i++) closers.add(i);
          at = start;
          continue;
        }
        missing.add(c + count);
      }
      out.push(text.slice(at, start).join(""));
      at = start;
      continue;
    }
    out.push(c);
    at++;
  }
  return out.join("");
}

function run(text: readonly string[], at: number): number {
  let end = at;
  while (end < text.length && text[end] === text[at]) end++;
  return end - at;
}

function closingTicks(text: readonly string[], from: number, count: number): number {
  for (let at = from; at < text.length;) {
    const found = text[at] === "`" ? run(text, at) : 0;
    if (found === count) return at;
    at += found || 1;
  }
  return -1;
}

/** Whether the marks touch a word on the inside and, for the marks that also occur inside words (2*3, snake_case), none
 * on the outside. */
function opens(text: readonly string[], at: number, count: number): boolean {
  const next = text[at + count];
  if (next === undefined || isSpace(next) || count > 3) return false;
  if (text[at] === "~") return count === 2;
  return (text[at] === "*" && count > 1) || !isWord(text[at - 1]);
}

function closingMark(text: readonly string[], from: number, mark: string, count: number): number {
  for (let at = from; at < text.length;) {
    if (text[at] !== mark) {
      at += text[at] === "\\" ? 2 : 1;
      continue;
    }
    const found = run(text, at);
    if (found === count && !isSpace(text[at - 1]) && !(mark === "_" && isWord(text[at + found]))) return at;
    at += found;
  }
  return -1;
}

/** [label](target) or [label][ref] at open: where the label and the link end. */
function link(text: readonly string[], open: number): { label: number; end: number } | null {
  const label = matching(text, open, "[", "]");
  if (label < 0) return null;
  const target = text[label + 1];
  if (target !== "(" && target !== "[") return null;
  const end = matching(text, label + 1, target, target === "(" ? ")" : "]");
  return end < 0 ? null : { label, end: end + 1 };
}

function matching(text: readonly string[], from: number, open: string, close: string): number {
  let depth = 0;
  for (let at = from; at < Math.min(text.length, from + LINK_MAX); at++) {
    if (text[at] === "\\") at++;
    else if (text[at] === open) depth++;
    else if (text[at] === close && --depth === 0) return at;
  }
  return -1;
}

/** The end of an HTML tag or an address in angle brackets at at, else -1. */
function tag(text: readonly string[], at: number): number {
  const name = text[at + 1] === "/" ? text[at + 2] : text[at + 1];
  if (name === undefined || !/^[A-Za-z]$/.test(name)) return -1;
  for (let end = at + 1; end < Math.min(text.length, at + LINK_MAX); end++) {
    if (text[end] === "<") return -1;
    if (text[end] === ">") return end;
  }
  return -1;
}

function clamp(text: string): string {
  if (text.length <= EXCERPT_MAX) return text;
  const chars = [...text];
  if (chars.length <= EXCERPT_MAX) return text;
  const limit = EXCERPT_MAX - 1;
  let cut = limit;
  while (cut >= limit - WORD_LOOKBACK && !isSpace(chars[cut])) cut--;
  if (cut < limit - WORD_LOOKBACK) cut = limit;
  while (cut > 0 && !mayCut(chars, cut)) cut--;
  return trimEnd(chars.slice(0, cut).join("")) + "…";
}

const isFlag = (c: string | undefined): boolean => {
  const code = c?.codePointAt(0) ?? 0;
  return code >= 0x1f1e6 && code <= 0x1f1ff;
};

/** Joiners, marks, variation selectors, skin tones, emoji tags and the vowels and finals of decomposed Korean: characters
 * that belong to the one before (quoted_reply.rs extends). */
const EXTENDS: ReadonlyArray<readonly [number, number]> = [
  [0x0300, 0x036f], [0x0591, 0x05bd], [0x064b, 0x065f], [0x093a, 0x094f], [0x0e31, 0x0e31], [0x0e34, 0x0e3a],
  [0x0e47, 0x0e4e], [0x1160, 0x11ff], [0x1ab0, 0x1aff], [0x1dc0, 0x1dff], [0x200d, 0x200d], [0x20d0, 0x20ff],
  [0x3099, 0x309a], [0xfe00, 0xfe0f], [0xfe20, 0xfe2f], [0x1f3fb, 0x1f3ff], [0xe0020, 0xe007f], [0xe0100, 0xe01ef],
];

/** Whether nothing the reader sees as one character spans the cut before at. */
function mayCut(chars: readonly string[], at: number): boolean {
  const next = chars[at]?.codePointAt(0) ?? 0;
  if (chars[at - 1] === "\u200d" || EXTENDS.some(([from, to]) => next >= from && next <= to)) return false;
  if (!isFlag(chars[at - 1]) || !isFlag(chars[at])) return true;
  let flags = 0;
  while (isFlag(chars[at - 1 - flags])) flags++;
  return flags % 2 === 0;
}
