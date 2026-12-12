// Line and row index, 64-row chunks, search and row edits over a pasted-text body, for the pasted-text viewer's worker
// (pastedText.worker.ts) and its first screen on the main thread. Pure: no DOM, no worker globals.
//
// Lines split on "\n" (chips hold LF text, composerPaste.ts sanitizePastedText). A single trailing "\n" ends the last
// line instead of opening an empty one, as countPastedTextLines counts them, so the viewer and the chip agree. A line
// longer than PASTED_TEXT_ROW_MAX_CHARS continues on the next rows (cut between code points), so every character of a
// 5 MB one-line body is on some fixed-height row and the list stays virtual.

export const PASTED_TEXT_CHUNK_LINES = 64;
/** The longest row: a longer line continues on the next rows. */
export const PASTED_TEXT_ROW_MAX_CHARS = 1_000;
/** Search stops counting here (the count reads "100,000+"); every found match stays reachable. */
export const PASTED_TEXT_SEARCH_MAX_MATCHES = 100_000;
export const PASTED_TEXT_ROW_HEIGHT = 20;
/** Chromium caps a scroll surface near 33.5M px: past this the track is scaled (VirtualTablePreview.tsx ScaledRows). */
export const PASTED_TEXT_MAX_TRACK_HEIGHT = 8_000_000;

export interface PastedTextIndex {
  readonly text: string;
  readonly lineCount: number;
  /** lineCount + 1 entries: line i spans [lineStarts[i], lineStarts[i + 1] - 1). */
  readonly lineStarts: Uint32Array;
  readonly rowCount: number;
  /** Where each row starts and its line, when some line needs more than one row (null: row i is line i). */
  readonly rows: { readonly starts: Uint32Array; readonly lines: Uint32Array } | null;
}

export interface PastedTextChunk {
  /** Each row's text (a whole line, or one part of a long line). */
  readonly texts: ReadonlyArray<string>;
  /** Each row's line (0-based). */
  readonly lines: ReadonlyArray<number>;
  /** Positions in \`texts\` that continue the line of the row before them. */
  readonly continued: ReadonlyArray<number>;
}

export interface PastedTextMatch {
  readonly row: number;
  readonly column: number;
  readonly length: number;
}

function isHighSurrogate(code: number): boolean {
  return code >= 0xd800 && code <= 0xdbff;
}

/** Where the row after one starting at \`start\` begins, within a line ending at \`end\` (\`end\`: none). */
function nextRowStart(text: string, start: number, end: number): number {
  if (end - start <= PASTED_TEXT_ROW_MAX_CHARS) return end;
  const cut = start + PASTED_TEXT_ROW_MAX_CHARS;
  return isHighSurrogate(text.charCodeAt(cut - 1)) ? cut - 1 : cut;
}

export function indexPastedText(text: string): PastedTextIndex {
  let newlines = 0;
  for (let at = text.indexOf("\n"); at !== -1; at = text.indexOf("\n", at + 1)) newlines += 1;
  const endsWithNewline = text.length > 0 && text.charCodeAt(text.length - 1) === 10;
  const lineCount = endsWithNewline ? newlines : newlines + 1;
  const lineStarts = new Uint32Array(lineCount + 1);
  let next = 1;
  for (let at = text.indexOf("\n"); at !== -1; at = text.indexOf("\n", at + 1)) {
    lineStarts[next] = at + 1;
    next += 1;
  }
  // A text ending in "\n" already wrote its sentinel (the start after the last "\n" is its length).
  if (!endsWithNewline) lineStarts[lineCount] = text.length + 1;
  // Rows: counted first, then filled, so a body of short lines (the usual paste) allocates nothing more.
  let rowCount = 0;
  for (let line = 0; line < lineCount; line += 1) {
    const end = (lineStarts[line + 1] ?? 0) - 1;
    for (let start = lineStarts[line] ?? 0; ; start = nextRowStart(text, start, end)) {
      rowCount += 1;
      if (nextRowStart(text, start, end) === end) break;
    }
  }
  if (rowCount === lineCount) return { text, lineCount, lineStarts, rowCount, rows: null };
  const starts = new Uint32Array(rowCount + 1);
  const lines = new Uint32Array(rowCount + 1);
  let row = 0;
  for (let line = 0; line < lineCount; line += 1) {
    const end = (lineStarts[line + 1] ?? 0) - 1;
    for (let start = lineStarts[line] ?? 0; ; start = nextRowStart(text, start, end)) {
      starts[row] = start;
      lines[row] = line;
      row += 1;
      if (nextRowStart(text, start, end) === end) break;
    }
  }
  starts[rowCount] = text.length + 1;
  lines[rowCount] = lineCount;
  return { text, lineCount, lineStarts, rowCount, rows: { starts, lines } };
}

function rowLine(index: PastedTextIndex, row: number): number {
  return index.rows ? (index.rows.lines[row] ?? index.lineCount) : row;
}

function rowStart(index: PastedTextIndex, row: number): number {
  return (index.rows ? index.rows.starts[row] : index.lineStarts[row]) ?? index.text.length;
}

function rowEnd(index: PastedTextIndex, row: number): number {
  const line = rowLine(index, row);
  const lineEnd = (index.lineStarts[line + 1] ?? index.text.length + 1) - 1;
  if (!index.rows || rowLine(index, row + 1) !== line) return lineEnd;
  return rowStart(index, row + 1);
}

export function pastedTextRow(index: PastedTextIndex, row: number): string {
  if (row < 0 || row >= index.rowCount) return "";
  return index.text.slice(rowStart(index, row), rowEnd(index, row));
}

export function pastedTextChunk(index: PastedTextIndex, chunk: number): PastedTextChunk {
  const texts: string[] = [];
  const lines: number[] = [];
  const continued: number[] = [];
  const first = chunk * PASTED_TEXT_CHUNK_LINES;
  const end = Math.min(index.rowCount, first + PASTED_TEXT_CHUNK_LINES);
  for (let row = first; row < end; row += 1) {
    const line = rowLine(index, row);
    if (rowStart(index, row) !== index.lineStarts[line]) continued.push(texts.length);
    texts.push(pastedTextRow(index, row));
    lines.push(line);
  }
  return { texts, lines, continued };
}

/**
 * The first chunks of a body without indexing all of it (the viewer's first screen, before the worker answers). Reads
 * only as far as those rows reach, so a 5 MB paste costs the same as a small one here.
 */
export function leadingPastedTextChunks(text: string, chunks: number): PastedTextChunk[] {
  const out: PastedTextChunk[] = [];
  let line = 0;
  let start = 0;
  // Each line's end is found once: a 5 MB line is scanned once, not once per row.
  let newline = text.indexOf("\n");
  let end = newline === -1 ? text.length : newline;
  let lineStart = 0;
  let done = false;
  for (let chunk = 0; chunk < chunks && !done; chunk += 1) {
    const texts: string[] = [];
    const lines: number[] = [];
    const continued: number[] = [];
    while (texts.length < PASTED_TEXT_CHUNK_LINES) {
      const next = nextRowStart(text, start, end);
      if (start !== lineStart) continued.push(texts.length);
      texts.push(text.slice(start, next));
      lines.push(line);
      if (next < end) {
        start = next;
        continue;
      }
      if (newline === -1 || newline + 1 === text.length) {
        done = true;
        break;
      }
      lineStart = newline + 1;
      start = lineStart;
      line += 1;
      newline = text.indexOf("\n", lineStart);
      end = newline === -1 ? text.length : newline;
    }
    out.push({ texts, lines, continued });
  }
  return out;
}

/** Row and column of a UTF-16 offset (binary search over the row starts). */
export function pastedTextPosition(index: PastedTextIndex, offset: number): { row: number; column: number } {
  let low = 0;
  let high = index.rowCount - 1;
  while (low < high) {
    const mid = (low + high + 1) >>> 1;
    if (rowStart(index, mid) <= offset) low = mid;
    else high = mid - 1;
  }
  return { row: low, column: offset - rowStart(index, low) };
}

const REGEXP_SYNTAX = /[.*+?^$\x7b}()|[\]\\/]/gu;

/** Case-insensitive literal search; matches never span lines because the query is one line. */
export function pastedTextSearchPattern(query: string): RegExp | null {
  if (query.length === 0 || query.includes("\n")) return null;
  return new RegExp(query.replace(REGEXP_SYNTAX, "\\$&"), "giu");
}

/**
 * Ranges to highlight in one row: the pattern's matches in the row's text, plus the active match's part on this row
 * (a match that crosses a row cut in a long line is found by the worker, not inside either row).
 */
export function pastedTextRowHighlights(
  row: string,
  pattern: RegExp | null,
  active: { readonly column: number; readonly length: number } | null,
): Array<{ start: number; end: number; active: boolean }> {
  const out: Array<{ start: number; end: number; active: boolean }> = [];
  if (pattern && row.length > 0) {
    for (const match of row.matchAll(pattern)) {
      if (match[0].length === 0) break;
      out.push({ start: match.index, end: match.index + match[0].length, active: match.index === active?.column });
    }
  }
  if (active && active.column < row.length && !out.some((range) => range.active)) {
    const end = Math.min(row.length, active.column + active.length);
    const kept = out.filter((range) => range.end <= active.column || range.start >= end);
    kept.push({ start: active.column, end, active: true });
    return kept.sort((a, b) => a.start - b.start);
  }
  return out;
}

/**
 * One search over a body, run in slices so a newer query can replace it between them (the worker drops a run whose
 * generation is old). \`step\` scans until the deadline and reports whether the run is done.
 */
export class PastedTextSearchRun {
  readonly generation: number;
  readonly #index: PastedTextIndex;
  readonly #pattern: RegExp | null;
  #offsets = new Uint32Array(256);
  #lengths = new Uint32Array(256);
  #count = 0;
  #done: boolean;
  #capped = false;

  constructor(index: PastedTextIndex, query: string, generation: number) {
    this.generation = generation;
    this.#index = index;
    this.#pattern = pastedTextSearchPattern(query);
    this.#done = this.#pattern === null;
  }

  get count(): number {
    return this.#count;
  }

  get done(): boolean {
    return this.#done;
  }

  get capped(): boolean {
    return this.#capped;
  }

  step(deadline: number, now: () => number): boolean {
    const pattern = this.#pattern;
    if (this.#done || !pattern) return true;
    const text = this.#index.text;
    for (let match = pattern.exec(text); match !== null; match = pattern.exec(text)) {
      if (match[0].length === 0) {
        pattern.lastIndex += 1;
        continue;
      }
      this.#push(match.index, match[0].length);
      if (this.#count >= PASTED_TEXT_SEARCH_MAX_MATCHES) {
        this.#capped = pattern.exec(text) !== null;
        this.#done = true;
        return true;
      }
      if (now() >= deadline) return false;
    }
    this.#done = true;
    return true;
  }

  match(at: number): PastedTextMatch | null {
    if (at < 0 || at >= this.#count) return null;
    const position = pastedTextPosition(this.#index, this.#offsets[at] ?? 0);
    return { row: position.row, column: position.column, length: this.#lengths[at] ?? 0 };
  }

  /** The first match found so far at or after a row, or -1 when none is (yet). */
  firstAtOrAfterRow(row: number): number {
    const offset = rowStart(this.#index, Math.max(0, Math.min(row, this.#index.rowCount - 1)));
    let low = 0;
    let high = this.#count;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if ((this.#offsets[mid] ?? 0) < offset) low = mid + 1;
      else high = mid;
    }
    return low < this.#count ? low : -1;
  }

  /** The first match at or after a row (where a search lands from the current view), or 0 when none is. */
  firstFromRow(row: number): number {
    const at = this.firstAtOrAfterRow(row);
    return at === -1 ? 0 : at;
  }

  #push(offset: number, length: number): void {
    if (this.#count === this.#offsets.length) {
      const offsets = new Uint32Array(this.#count * 2);
      offsets.set(this.#offsets);
      this.#offsets = offsets;
      const lengths = new Uint32Array(this.#count * 2);
      lengths.set(this.#lengths);
      this.#lengths = lengths;
    }
    this.#offsets[this.#count] = offset;
    this.#lengths[this.#count] = length;
    this.#count += 1;
  }
}

/** The body with one row's text replaced (a line keeps its line break); a replacement holding line breaks splits it. */
export function replacePastedTextRow(index: PastedTextIndex, row: number, replacement: string): string {
  const normalized = replacement.replace(/\r\n?/gu, "\n");
  return index.text.slice(0, rowStart(index, row)) + normalized + index.text.slice(rowEnd(index, row));
}

export interface PastedTextViewport {
  readonly trackHeight: number;
  /** First and one-past-last rendered row. */
  readonly first: number;
  readonly last: number;
  /** Where the first rendered row sits on the track. */
  readonly rowsTop: number;
  /** Virtual pixels per track pixel: 1 until the track is scaled. */
  readonly scale: number;
}

function trackOf(rowCount: number, viewportHeight: number) {
  const contentHeight = rowCount * PASTED_TEXT_ROW_HEIGHT;
  const trackHeight = Math.min(contentHeight, PASTED_TEXT_MAX_TRACK_HEIGHT);
  const maxScroll = Math.max(0, trackHeight - viewportHeight);
  const maxVirtual = Math.max(0, contentHeight - viewportHeight);
  return { trackHeight, maxScroll, maxVirtual, scale: maxScroll > 0 ? maxVirtual / maxScroll : 1 };
}

export function pastedTextViewport(rowCount: number, viewportHeight: number, scrollTop: number): PastedTextViewport {
  const { trackHeight, maxScroll, scale } = trackOf(rowCount, viewportHeight);
  const top = Math.max(0, Math.min(scrollTop, maxScroll));
  const virtualTop = top * scale;
  const first = Math.min(Math.max(0, rowCount - 1), Math.floor(virtualTop / PASTED_TEXT_ROW_HEIGHT));
  const hidden = virtualTop - first * PASTED_TEXT_ROW_HEIGHT;
  const visible = Math.ceil((viewportHeight + hidden) / PASTED_TEXT_ROW_HEIGHT) + 1;
  return { trackHeight, first, last: Math.min(rowCount, first + visible), rowsTop: top - hidden, scale };
}

/** The scroll position that puts a row in the middle of the viewport (clamped to the track). */
export function pastedTextScrollTopForRow(rowCount: number, viewportHeight: number, row: number): number {
  const { maxVirtual, scale } = trackOf(rowCount, viewportHeight);
  const virtual = Math.max(0, Math.min(maxVirtual, row * PASTED_TEXT_ROW_HEIGHT - (viewportHeight - PASTED_TEXT_ROW_HEIGHT) / 2));
  return virtual / scale;
}

/** The chunks a viewport needs, with one chunk of overscan on each side. */
export function pastedTextChunksFor(first: number, last: number, rowCount: number): number[] {
  const chunkCount = Math.max(1, Math.ceil(rowCount / PASTED_TEXT_CHUNK_LINES));
  const from = Math.max(0, Math.floor(first / PASTED_TEXT_CHUNK_LINES) - 1);
  const to = Math.min(chunkCount - 1, Math.floor(Math.max(first, last - 1) / PASTED_TEXT_CHUNK_LINES) + 1);
  const out: number[] = [];
  for (let chunk = from; chunk <= to; chunk += 1) out.push(chunk);
  return out;
}

/**
 * Which match a search lands on, from the row at the top of the view: the first one found at or after it, even while
 * the run is still scanning (matches are found in order); the first one in the body once the run is done and none is
 * at or after it (find wraps around); null while there is nothing to land on yet.
 */
export function pastedTextSearchLanding(run: PastedTextSearchRun, fromRow: number): number | null {
  const at = run.firstAtOrAfterRow(fromRow);
  if (at !== -1) return at;
  return run.done && run.count > 0 ? 0 : null;
}
