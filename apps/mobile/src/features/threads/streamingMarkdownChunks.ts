/**
 * Splits a streaming assistant reply into settled chunks and a live tail, so each streaming tick re-renders only the
 * tail instead of re-parsing, re-scanning and re-laying out the whole reply (O(N) per tick, O(N^2) over a reply).
 *
 * A chunk boundary is a blank line outside any fence, math block, raw HTML block, `<details>` fold, container
 * directive or `★ Insight` block, followed by a line at column 0 that is not a list item: CommonMark renders the text
 * before and after such a line as separate top-level blocks, so rendering the parts apart gives the same blocks.
 * Chunks are append-only: once settled, a chunk's text never changes. Reference definitions are resolved across
 * chunks by the caller; replies with footnotes are not split (their notes collect at the end of the document).
 */

export interface StreamingMarkdownChunks {
  /** Settled chunks, in order; joined they equal `markdown.slice(0, settledLength)`. */
  readonly settled: ReadonlyArray<string>;
  readonly settledLength: number;
  /** Everything after the last settled chunk: the block still streaming plus up to one chunk's worth before it. */
  readonly tail: string;
}

/** A chunk is cut only once this much settled text has gathered, so a long reply is a handful of native views. */
export const MIN_STREAMING_CHUNK_CHARS = 1_500;

const RECENT_RESULTS = 8;
const NO_CHUNKS: ReadonlyArray<string> = Object.freeze([]);
const recent: Array<{ readonly prefix: string; readonly result: StreamingMarkdownChunks }> = [];
let scannedChars = 0;

const FENCE = /^ {0,3}(`{3,}|~{3,})/;
const MATH_FENCE = /^ {0,3}(\$\$|\\\[)/;
const LIST_ITEM = /^(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$)/;
const RAW_HTML_OPEN = /^ {0,3}<(?:(pre|script|style|textarea)\b|(!--))/i;
const DETAILS_OPEN = /<details\b/gi;
const DETAILS_CLOSE = /<\/details\s*>/gi;
const CONTAINER_DIRECTIVE = /^ {0,3}(:{3,})/;
const INSIGHT_OPEN = /^ {0,3}(`?)★ Insight[ \t]+─{3,}\1[ \t]*$/u;
const INSIGHT_CLOSE = /^ {0,3}(`?)─{3,}\1[ \t]*$/u;

function countMatches(pattern: RegExp, line: string): number {
  pattern.lastIndex = 0;
  let count = 0;
  while (pattern.exec(line) !== null) count += 1;
  return count;
}

function isBlank(line: string): boolean {
  return line.trim().length === 0;
}

/** Pure scan of `markdown` from `start` (a settled boundary, so every block before it is closed). */
function scan(markdown: string, start: number, settled: string[]): number {
  scannedChars += markdown.length - start;
  let fence: { readonly char: string; readonly length: number } | null = null;
  let math: string | null = null;
  let rawHtmlEnd: string | null = null;
  let detailsDepth = 0;
  let directiveDepth = 0;
  let insight = false;
  let chunkStart = start;
  let previousBlank = false;
  let position = start;
  while (position < markdown.length) {
    const newline = markdown.indexOf("\n", position);
    // The last line may still be streaming; it can never start a settled block.
    if (newline === -1) break;
    const line = markdown.slice(position, newline).replace(/\r$/, "");
    const lineStart = position;
    position = newline + 1;
    const neutral =
      fence === null &&
      !math &&
      rawHtmlEnd === null &&
      detailsDepth === 0 &&
      directiveDepth === 0 &&
      !insight;
    if (
      neutral &&
      previousBlank &&
      !isBlank(line) &&
      !/^[ \t]/.test(line) &&
      !LIST_ITEM.test(line) &&
      lineStart - chunkStart >= MIN_STREAMING_CHUNK_CHARS
    ) {
      settled.push(markdown.slice(chunkStart, lineStart));
      chunkStart = lineStart;
    }
    previousBlank = isBlank(line);
    if (fence !== null) {
      const close = FENCE.exec(line);
      if (
        close !== null &&
        close[1]![0] === fence.char &&
        close[1]!.length >= fence.length &&
        line.slice(close[0].length).trim() === ""
      ) {
        fence = null;
      }
      continue;
    }
    if (math) {
      if (line.includes(math)) math = null;
      continue;
    }
    if (rawHtmlEnd !== null) {
      if (line.toLowerCase().includes(rawHtmlEnd)) rawHtmlEnd = null;
      continue;
    }
    const open = FENCE.exec(line);
    if (open !== null) {
      fence = { char: open[1]![0]!, length: open[1]!.length };
      continue;
    }
    const display = MATH_FENCE.exec(line);
    if (display) {
      const close = display[1] === "$$" ? "$$" : "\\]";
      if (!line.includes(close, display[0].length)) math = close;
      continue;
    }
    const html = RAW_HTML_OPEN.exec(line);
    if (html !== null) {
      const end = html[2] !== undefined ? "-->" : `</${html[1]!.toLowerCase()}>`;
      if (!line.toLowerCase().includes(end, html[0].length)) rawHtmlEnd = end;
    }
    detailsDepth = Math.max(
      0,
      detailsDepth + countMatches(DETAILS_OPEN, line) - countMatches(DETAILS_CLOSE, line),
    );
    const directive = CONTAINER_DIRECTIVE.exec(line);
    if (directive !== null) {
      const rest = line.slice(directive[0].length).trim();
      if (rest.length > 0) directiveDepth += 1;
      else if (directiveDepth > 0) directiveDepth -= 1;
    }
    if (insight) {
      if (INSIGHT_CLOSE.test(line)) insight = false;
    } else if (INSIGHT_OPEN.test(line)) {
      insight = true;
    }
  }
  return chunkStart;
}

export function splitStreamingMarkdown(markdown: string): StreamingMarkdownChunks {
  if (markdown.includes("[^")) return { settled: NO_CHUNKS, settledLength: 0, tail: markdown };
  // Resume from the longest earlier result this text extends: only the text after its last chunk is scanned again,
  // and the earlier chunks are reused as they are.
  let base: StreamingMarkdownChunks | null = null;
  for (const entry of recent) {
    if (
      entry.result.settledLength > (base?.settledLength ?? -1) &&
      markdown.length >= entry.prefix.length &&
      markdown.startsWith(entry.prefix)
    ) {
      base = entry.result;
    }
  }
  const settled = base === null ? [] : [...base.settled];
  const settledLength = scan(markdown, base?.settledLength ?? 0, settled);
  if (settledLength === 0) return { settled: NO_CHUNKS, settledLength, tail: markdown };
  if (base !== null && settledLength === base.settledLength) {
    return { settled: base.settled, settledLength, tail: markdown.slice(settledLength) };
  }
  const result: StreamingMarkdownChunks = {
    settled,
    settledLength,
    tail: markdown.slice(settledLength),
  };
  if (settledLength > 0) {
    recent.unshift({ prefix: markdown.slice(0, settledLength), result });
    if (recent.length > RECENT_RESULTS) recent.length = RECENT_RESULTS;
  }
  return result;
}

export function clearStreamingMarkdownChunksForTests(): void {
  recent.length = 0;
  scannedChars = 0;
}

/** Characters scanned for chunk boundaries since the last clear (tests measure the per-tick work with it). */
export function streamingMarkdownScannedCharsForTests(): number {
  return scannedChars;
}
