// Line index, 64-line chunks, search and line edits over a pasted-text body, for the pasted-text viewer's worker
// (pastedText.worker.ts) and its first screen on the main thread. Pure: no DOM, no worker globals.
//
// Lines split on "\n" (chips hold LF text, composerPaste.ts sanitizePastedText). A single trailing "\n" ends the last
// line instead of opening an empty one, as countPastedTextLines counts them, so the viewer and the chip agree.

export const PASTED_TEXT_CHUNK_LINES = 64;
/** A row shows at most this many UTF-16 units of its line; editing the line loads all of it. */
export const PASTED_TEXT_ROW_MAX_CHARS = 4_096;
/** Search stops counting here (the count reads "100,000+"); every found match stays reachable. */
export const PASTED_TEXT_SEARCH_MAX_MATCHES = 100_000;
export const PASTED_TEXT_ROW_HEIGHT = 20;
/** Chromium caps a scroll surface near 33.5M px: past this the track is scaled (VirtualTablePreview.tsx ScaledRows). */
export const PASTED_TEXT_MAX_TRACK_HEIGHT = 8_000_000;

export interface PastedTextIndex {
  readonly text: string;
  /** lineCount + 1 entries: line i spans [starts[i], starts[i + 1] - 1). */
  readonly starts: Uint32Array;
  readonly lineCount: number;
}

export interface PastedTextChunk {
  readonly lines: ReadonlyArray<string>;
  /** Positions in \`lines\` shortened to PASTED_TEXT_ROW_MAX_CHARS. */
  readonly clipped: ReadonlyArray<number>;
}

export interface PastedTextMatch {
  readonly line: number;
  readonly column: number;
  readonly length: number;
}

export function indexPastedText(text: string): PastedTextIndex {
  let newlines = 0;
  for (let at = text.indexOf("\n"); at !== -1; at = text.indexOf("\n", at + 1)) newlines += 1;
  const endsWithNewline = text.length > 0 && text.charCodeAt(text.length - 1) === 10;
  const lineCount = endsWithNewline ? newlines : newlines + 1;
  const starts = new Uint32Array(lineCount + 1);
  let next = 1;
  for (let at = text.indexOf("\n"); at !== -1; at = text.indexOf("\n", at + 1)) {
    starts[next] = at + 1;
    next += 1;
  }
  // A text ending in "\n" already wrote its sentinel (the start after the last "\n" is its length).
  if (!endsWithNewline) starts[lineCount] = text.length + 1;
  return { text, starts, lineCount };
}

function lineStart(index: PastedTextIndex, line: number): number {
  return index.starts[line] ?? index.text.length;
}

function lineEnd(index: PastedTextIndex, line: number): number {
  return (index.starts[line + 1] ?? index.text.length + 1) - 1;
}

export function pastedTextLine(index: PastedTextIndex, line: number): string {
  if (line < 0 || line >= index.lineCount) return "";
  return index.text.slice(lineStart(index, line), lineEnd(index, line));
}

function clipRow(line: string): string {
  if (line.length <= PASTED_TEXT_ROW_MAX_CHARS) return line;
  const last = line.charCodeAt(PASTED_TEXT_ROW_MAX_CHARS - 1);
  return line.slice(0, last >= 0xd800 && last <= 0xdbff ? PASTED_TEXT_ROW_MAX_CHARS - 1 : PASTED_TEXT_ROW_MAX_CHARS);
}

function pushRow(lines: string[], clipped: number[], line: string): void {
  const row = clipRow(line);
  if (row.length !== line.length) clipped.push(lines.length);
  lines.push(row);
}

export function pastedTextChunk(index: PastedTextIndex, chunk: number): PastedTextChunk {
  const lines: string[] = [];
  const clipped: number[] = [];
  const first = chunk * PASTED_TEXT_CHUNK_LINES;
  const end = Math.min(index.lineCount, first + PASTED_TEXT_CHUNK_LINES);
  for (let line = first; line < end; line += 1) pushRow(lines, clipped, pastedTextLine(index, line));
  return { lines, clipped };
}

/**
 * The first chunks of a body without indexing all of it (the viewer's first screen, before the worker answers). Reads
 * only as far as those lines reach, so a 5 MB paste costs the same as a small one here.
 */
export function leadingPastedTextChunks(text: string, chunks: number): PastedTextChunk[] {
  const out: PastedTextChunk[] = [];
  let start = 0;
  let done = false;
  for (let chunk = 0; chunk < chunks && !done; chunk += 1) {
    const lines: string[] = [];
    const clipped: number[] = [];
    while (lines.length < PASTED_TEXT_CHUNK_LINES) {
      const newline = text.indexOf("\n", start);
      pushRow(lines, clipped, text.slice(start, newline === -1 ? text.length : newline));
      if (newline === -1 || newline + 1 === text.length) {
        done = true;
        break;
      }
      start = newline + 1;
    }
    out.push({ lines, clipped });
  }
  return out;
}

/** Line and column of a UTF-16 offset (binary search over the line starts). */
export function pastedTextPosition(index: PastedTextIndex, offset: number): { line: number; column: number } {
  let low = 0;
  let high = index.lineCount - 1;
  while (low < high) {
    const mid = (low + high + 1) >>> 1;
    if (lineStart(index, mid) <= offset) low = mid;
    else high = mid - 1;
  }
  return { line: low, column: offset - lineStart(index, low) };
}

const REGEXP_SYNTAX = /[.*+?^$\x7b}()|[\]\\/]/gu;

/** Case-insensitive literal search; matches never span lines because the query is one line. */
export function pastedTextSearchPattern(query: string): RegExp | null {
  if (query.length === 0 || query.includes("\n")) return null;
  return new RegExp(query.replace(REGEXP_SYNTAX, "\\$&"), "giu");
}

/** Matches of a pattern inside one row's text, for highlighting the visible rows only. */
export function pastedTextRowMatches(row: string, pattern: RegExp | null): Array<{ start: number; end: number }> {
  if (!pattern || row.length === 0) return [];
  const out: Array<{ start: number; end: number }> = [];
  for (const match of row.matchAll(pattern)) {
    if (match[0].length === 0) break;
    out.push({ start: match.index, end: match.index + match[0].length });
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
    return { line: position.line, column: position.column, length: this.#lengths[at] ?? 0 };
  }

  /** The first match at or after a line (where a search lands from the current view), or 0. */
  firstFromLine(line: number): number {
    const offset = lineStart(this.#index, Math.max(0, Math.min(line, this.#index.lineCount - 1)));
    let low = 0;
    let high = this.#count;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if ((this.#offsets[mid] ?? 0) < offset) low = mid + 1;
      else high = mid;
    }
    return low < this.#count ? low : 0;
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

/** The body with one line's text replaced (its line break kept); a replacement holding line breaks splits the line. */
export function replacePastedTextLine(index: PastedTextIndex, line: number, replacement: string): string {
  const normalized = replacement.replace(/\r\n?/gu, "\n");
  return index.text.slice(0, lineStart(index, line)) + normalized + index.text.slice(lineEnd(index, line));
}

export interface PastedTextViewport {
  readonly trackHeight: number;
  /** First and one-past-last rendered line. */
  readonly first: number;
  readonly last: number;
  /** Where the first rendered row sits on the track. */
  readonly rowsTop: number;
  /** Virtual pixels per track pixel: 1 until the track is scaled. */
  readonly scale: number;
}

function trackOf(lineCount: number, viewportHeight: number) {
  const contentHeight = lineCount * PASTED_TEXT_ROW_HEIGHT;
  const trackHeight = Math.min(contentHeight, PASTED_TEXT_MAX_TRACK_HEIGHT);
  const maxScroll = Math.max(0, trackHeight - viewportHeight);
  const maxVirtual = Math.max(0, contentHeight - viewportHeight);
  return { trackHeight, maxScroll, maxVirtual, scale: maxScroll > 0 ? maxVirtual / maxScroll : 1 };
}

export function pastedTextViewport(lineCount: number, viewportHeight: number, scrollTop: number): PastedTextViewport {
  const { trackHeight, maxScroll, scale } = trackOf(lineCount, viewportHeight);
  const top = Math.max(0, Math.min(scrollTop, maxScroll));
  const virtualTop = top * scale;
  const first = Math.min(Math.max(0, lineCount - 1), Math.floor(virtualTop / PASTED_TEXT_ROW_HEIGHT));
  const hidden = virtualTop - first * PASTED_TEXT_ROW_HEIGHT;
  const visible = Math.ceil((viewportHeight + hidden) / PASTED_TEXT_ROW_HEIGHT) + 1;
  return { trackHeight, first, last: Math.min(lineCount, first + visible), rowsTop: top - hidden, scale };
}

/** The scroll position that puts a line in the middle of the viewport (clamped to the track). */
export function pastedTextScrollTopForLine(lineCount: number, viewportHeight: number, line: number): number {
  const { maxVirtual, scale } = trackOf(lineCount, viewportHeight);
  const virtual = Math.max(0, Math.min(maxVirtual, line * PASTED_TEXT_ROW_HEIGHT - (viewportHeight - PASTED_TEXT_ROW_HEIGHT) / 2));
  return virtual / scale;
}

/** The chunks a viewport needs, with one chunk of overscan on each side. */
export function pastedTextChunksFor(first: number, last: number, lineCount: number): number[] {
  const chunkCount = Math.max(1, Math.ceil(lineCount / PASTED_TEXT_CHUNK_LINES));
  const from = Math.max(0, Math.floor(first / PASTED_TEXT_CHUNK_LINES) - 1);
  const to = Math.min(chunkCount - 1, Math.floor(Math.max(first, last - 1) / PASTED_TEXT_CHUNK_LINES) + 1);
  const out: number[] = [];
  for (let chunk = from; chunk <= to; chunk += 1) out.push(chunk);
  return out;
}
