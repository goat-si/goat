// The pasted-text viewer's main-thread side: an external store (useSyncExternalStore) over its worker. The worker, the
// resize observer and the wheel listener live exactly as long as the viewer's scroll element: attachScroller is a stable
// React 19 ref callback whose cleanup terminates the worker and clears the one timer it can hold (the Copied flash), so a
// closed viewer leaves no worker and no timer behind. Every request to the worker comes from an event (scroll, resize,
// typing, a key, a worker answer), never from render. Rows are the index's rows: a line, or one part of a long line.
import type { PastedTextChipMeta } from "@goat2/client/composer-paste";
import { observeResize } from "../lib/observeResize.ts";
import {
  leadingPastedTextChunks,
  PASTED_TEXT_CHUNK_LINES,
  pastedTextChunksFor,
  pastedTextScrollTopForRow,
  pastedTextViewport,
  PASTED_TEXT_ROW_HEIGHT,
  type PastedTextChunk,
  type PastedTextMatch,
} from "./pastedTextIndex.ts";
import type { PastedTextViewerRequest, PastedTextViewerResult } from "./pastedTextViewerProtocol.ts";

const MAX_CACHED_CHUNKS = 64;
const COPIED_FLASH_MS = 1_500;
/** How long a closed viewer waits for the answer to an edit it sent just before closing, at most. */
const CLOSE_DRAIN_MS = 10_000;
/** The rows' left edge: the line-number gutter (w-14) and the text's left padding (pl-3). */
const ROW_TEXT_LEFT_PX = 68;

export interface PastedTextSearchState {
  readonly generation: number;
  readonly count: number;
  readonly done: boolean;
  readonly capped: boolean;
  /** The selected match (-1: none yet) and where it is once the worker said. */
  readonly current: number;
  readonly active: PastedTextMatch | null;
}

export interface PastedTextViewerState {
  readonly doc: number;
  readonly rowCount: number;
  readonly chunks: ReadonlyMap<number, PastedTextChunk>;
  readonly scrollTop: number;
  readonly viewportHeight: number;
  readonly viewportWidth: number;
  readonly query: string;
  readonly search: PastedTextSearchState;
  /** The row being edited and its text. */
  readonly editing: { readonly row: number; readonly text: string } | null;
  /** An edit is being applied: editing waits. */
  readonly busy: boolean;
  readonly copied: boolean;
  readonly failed: boolean;
}

export interface PastedTextEditResult {
  readonly text: string;
  readonly meta: PastedTextChipMeta;
}

const IDLE_SEARCH: PastedTextSearchState = { generation: 0, count: 0, done: true, capped: false, current: -1, active: null };

function createPastedTextWorker(): Worker {
  return new Worker(new URL("./pastedText.worker.ts", import.meta.url), { type: "module" });
}

export class PastedTextViewerModel {
  #state: PastedTextViewerState;
  #text: string;
  readonly #listeners = new Set<() => void>();
  readonly #createWorker: () => Worker;
  #worker: Worker | null = null;
  #scroller: HTMLElement | null = null;
  /**
   * The match whose sideways scroll waits for its row to be drawn: a glyph is not one ASCII advance (Hangul, CJK and
   * tabs are wider), so the list scrolls to where the match is drawn, measured once its mark is in the DOM (#5629).
   */
  #pendingReveal: { readonly row: number; readonly column: number } | null = null;
  /** Chunks answered for the current body; the others still show the last body's rows until theirs arrive. */
  #fresh = new Set<number>();
  #pending = new Set<number>();
  #copyId = 0;
  readonly #copies = new Map<number, { resolve: (blob: Blob) => void; reject: (cause: Error) => void }>();
  #edit: { readonly nextDoc: number; readonly resolve: (result: PastedTextEditResult | null) => void } | null = null;
  #copiedTimer: ReturnType<typeof setTimeout> | null = null;
  /** Set while a closed viewer's worker finishes an edit sent before the close (a blur from Close commits the row). */
  #drainTimer: ReturnType<typeof setTimeout> | null = null;
  /** Whether the running search scrolls to where it lands: a typed query does; one re-run after an edit keeps the view. */
  #revealLanding = true;

  constructor(text: string, lineCount: number, createWorker: () => Worker = createPastedTextWorker) {
    this.#text = text;
    this.#createWorker = createWorker;
    // The first screen comes from the body itself, so the viewer draws rows in its first frame. The row count is the
    // chip's line count until the worker has indexed the body (long lines add rows).
    const chunks = new Map<number, PastedTextChunk>();
    const leading = leadingPastedTextChunks(text, 2);
    leading.forEach((chunk, at) => chunks.set(at, chunk));
    // Cut exactly as the worker cuts (pastedTextIndex.test.ts), so they count as answered for the first body.
    this.#fresh = new Set(leading.map((_, at) => at));
    const leadingRows = leading.reduce((sum, chunk) => sum + chunk.texts.length, 0);
    this.#state = {
      doc: 0,
      rowCount: Math.max(1, lineCount, leadingRows),
      chunks,
      scrollTop: 0,
      viewportHeight: 480,
      viewportWidth: 960,
      query: "",
      search: IDLE_SEARCH,
      editing: null,
      busy: false,
      copied: false,
      failed: false,
    };
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): PastedTextViewerState => this.#state;

  /** Ref callback of the scroll element: starts the worker and returns the cleanup that ends it. */
  readonly attachScroller = (node: HTMLElement | null): (() => void) | undefined => {
    if (!node) return undefined;
    this.#endWorker();
    this.#scroller = node;
    const worker = this.#createWorker();
    this.#worker = worker;
    worker.addEventListener("message", this.#onMessage);
    worker.addEventListener("error", this.#onWorkerError);
    this.#post({ type: "load", doc: this.#state.doc, text: this.#text });
    this.#pending = new Set();
    this.setViewport(node.scrollTop, node.clientHeight || this.#state.viewportHeight, node.clientWidth || this.#state.viewportWidth);
    if (this.#state.query) this.#startSearch(this.#state.query, false);
    const stopResize = observeResize(node, () => this.setViewport(node.scrollTop, node.clientHeight, node.clientWidth));
    // A scaled track (over ~400,000 rows) would move many rows per wheel notch: move by the notch's own pixels.
    const onWheel = (event: WheelEvent) => {
      const { scale } = pastedTextViewport(this.#state.rowCount, this.#state.viewportHeight, node.scrollTop);
      if (scale <= 1 || event.ctrlKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
      event.preventDefault();
      const delta = event.deltaY * (event.deltaMode === 1 ? PASTED_TEXT_ROW_HEIGHT : event.deltaMode === 2 ? node.clientHeight : 1);
      node.scrollTop += delta / scale;
    };
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      stopResize();
      node.removeEventListener("wheel", onWheel);
      if (this.#scroller === node) this.#scroller = null;
      this.#pendingReveal = null;
      if (this.#copiedTimer !== null) clearTimeout(this.#copiedTimer);
      this.#copiedTimer = null;
      for (const copy of this.#copies.values()) copy.reject(new Error("closed"));
      this.#copies.clear();
      this.#pending.clear();
      if (this.#state.busy || this.#state.copied) this.#set({ busy: false, copied: false });
      if (this.#worker !== worker) return;
      if (this.#edit) {
        // An edit sent just before the close (blur from Close or the backdrop commits the row) still reaches the composer:
        // the worker lives until it answers, then ends; a worker that never answers ends after CLOSE_DRAIN_MS.
        this.#drainTimer = setTimeout(() => this.#endWorker(), CLOSE_DRAIN_MS);
        return;
      }
      this.#endWorker();
    };
  };

  setViewport(scrollTop: number, viewportHeight: number, viewportWidth: number = this.#state.viewportWidth): void {
    const state = this.#state;
    if (scrollTop !== state.scrollTop || viewportHeight !== state.viewportHeight || viewportWidth !== state.viewportWidth) {
      this.#set({ scrollTop, viewportHeight, viewportWidth });
    }
    this.#requestVisible();
  }

  /** Puts keyboard focus back on the list (after an edit), where Cmd/Ctrl+Z undoes revisions. */
  focusList(): void {
    this.#scroller?.focus({ preventScroll: true });
  }

  setQuery(query: string): void {
    this.#set({ query });
    this.#startSearch(query, true);
  }

  /** Moves to the next (1) or previous (-1) match, wrapping around. */
  stepMatch(direction: 1 | -1): void {
    const { search } = this.#state;
    if (search.count === 0) return;
    const at = search.current === -1 ? (direction === 1 ? 0 : search.count - 1) : (search.current + direction + search.count) % search.count;
    this.#set({ search: { ...search, current: at } });
    this.#post({ type: "match", doc: this.#state.doc, generation: search.generation, at });
  }

  /** Opens the editor on a row whose text the worker has given for the current body. */
  beginEdit(row: number): void {
    if (this.#state.busy || row < 0 || row >= this.#state.rowCount) return;
    const chunk = Math.floor(row / PASTED_TEXT_CHUNK_LINES);
    // A chunk still showing the previous revision's rows (after an edit, undo or redo) is not edited until it is fresh.
    if (!this.#fresh.has(chunk)) return;
    const text = this.#state.chunks.get(chunk)?.texts[row % PASTED_TEXT_CHUNK_LINES];
    if (text === undefined) return;
    // The editor sits at the list's left edge, as wide as the list.
    this.#pendingReveal = null;
    if (this.#scroller) this.#scroller.scrollLeft = 0;
    this.#set({ editing: { row, text } });
  }

  setEditText(text: string): void {
    const { editing } = this.#state;
    if (editing) this.#set({ editing: { row: editing.row, text } });
  }

  cancelEdit(): void {
    if (this.#state.editing) this.#set({ editing: null });
  }

  /** Applies the open edit in the worker; resolves with the new body (null: unchanged, superseded or closed). */
  commitEdit(): Promise<PastedTextEditResult | null> {
    const { editing, busy, doc, chunks } = this.#state;
    if (!editing || busy || !this.#worker) {
      this.cancelEdit();
      return Promise.resolve(null);
    }
    const chunk = Math.floor(editing.row / PASTED_TEXT_CHUNK_LINES);
    const local = editing.row % PASTED_TEXT_CHUNK_LINES;
    const before = chunks.get(chunk);
    if (before?.texts[local] === editing.text) {
      this.cancelEdit();
      return Promise.resolve(null);
    }
    const nextDoc = doc + 1;
    // Show the edited row at once; the worker's chunks for the new body replace it.
    const patched = new Map(chunks);
    if (before && !editing.text.includes("\n")) {
      patched.set(chunk, { ...before, texts: before.texts.map((row, at) => (at === local ? editing.text : row)) });
    }
    this.#set({ editing: null, busy: true, chunks: patched });
    this.#post({ type: "edit", doc, nextDoc, row: editing.row, text: editing.text });
    return new Promise((resolve) => {
      this.#edit = { nextDoc, resolve };
    });
  }

  /** Shows another revision's body (undo, redo, a refused edit): a new body for the worker, the view kept in place. */
  load(text: string): void {
    this.#edit?.resolve(null);
    this.#edit = null;
    this.#text = text;
    const doc = this.#state.doc + 1;
    this.#pendingReveal = null;
    this.#fresh = new Set();
    this.#pending = new Set();
    // The row count stays until the worker's meta for this body, so the view does not jump.
    this.#set({ doc, editing: null, busy: false });
    this.#post({ type: "load", doc, text });
    this.#requestVisible();
    if (this.#state.query) this.#startSearch(this.#state.query, false);
  }

  /** The whole current body as a Blob the worker builds in parts; pass the promise to a ClipboardItem inside the click. */
  copy(): Promise<Blob> {
    if (!this.#worker) return Promise.reject(new Error("closed"));
    this.#copyId += 1;
    const requestId = this.#copyId;
    this.#post({ type: "copy", requestId });
    return new Promise((resolve, reject) => {
      this.#copies.set(requestId, { resolve, reject });
    });
  }

  /** Flashes Copied; nothing once the viewer has closed (a clipboard write can finish after that). */
  markCopied(): void {
    if (!this.#scroller) return;
    if (this.#copiedTimer !== null) clearTimeout(this.#copiedTimer);
    this.#set({ copied: true });
    this.#copiedTimer = setTimeout(() => {
      this.#copiedTimer = null;
      this.#set({ copied: false });
    }, COPIED_FLASH_MS);
  }

  /** Workers and timers this viewer holds now (0 and 0 once its scroll element is gone). */
  liveResources(): { readonly workers: number; readonly timers: number } {
    return {
      workers: this.#worker ? 1 : 0,
      timers: (this.#copiedTimer === null ? 0 : 1) + (this.#drainTimer === null ? 0 : 1),
    };
  }

  #endWorker(): void {
    if (this.#drainTimer !== null) clearTimeout(this.#drainTimer);
    this.#drainTimer = null;
    this.#edit?.resolve(null);
    this.#edit = null;
    const worker = this.#worker;
    if (!worker) return;
    worker.removeEventListener("message", this.#onMessage);
    worker.removeEventListener("error", this.#onWorkerError);
    worker.terminate();
    this.#worker = null;
  }

  #set(patch: Partial<PastedTextViewerState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener();
  }

  #post(request: PastedTextViewerRequest): void {
    this.#worker?.postMessage(request);
  }

  #startSearch(query: string, reveal: boolean): void {
    const generation = this.#state.search.generation + 1;
    this.#revealLanding = reveal;
    this.#pendingReveal = null;
    const first = pastedTextViewport(this.#state.rowCount, this.#state.viewportHeight, this.#state.scrollTop).first;
    this.#set({ search: { generation, count: 0, done: query.length === 0, capped: false, current: -1, active: null } });
    // An empty query is posted too: it ends the worker's running search at once.
    this.#post({ type: "search", doc: this.#state.doc, generation, query, fromRow: first });
  }

  #requestVisible(): void {
    if (!this.#worker) return;
    const { rowCount, viewportHeight, scrollTop, doc, chunks } = this.#state;
    const view = pastedTextViewport(rowCount, viewportHeight, scrollTop);
    const wanted = pastedTextChunksFor(view.first, view.last, rowCount);
    for (const chunk of wanted) {
      if (this.#fresh.has(chunk) || this.#pending.has(chunk)) continue;
      this.#pending.add(chunk);
      this.#post({ type: "chunk", doc, chunk });
    }
    if (chunks.size > MAX_CACHED_CHUNKS) {
      const keep = new Set(wanted);
      const trimmed = new Map(chunks);
      const center = Math.floor(view.first / PASTED_TEXT_CHUNK_LINES);
      const far = [...trimmed.keys()].filter((key) => !keep.has(key)).sort((a, b) => Math.abs(b - center) - Math.abs(a - center));
      for (const key of far.slice(0, trimmed.size - MAX_CACHED_CHUNKS)) {
        trimmed.delete(key);
        this.#fresh.delete(key);
      }
      this.#set({ chunks: trimmed });
    }
  }

  #reveal(match: PastedTextMatch): void {
    const node = this.#scroller;
    if (!node) return;
    const { rowCount, viewportHeight } = this.#state;
    const view = pastedTextViewport(rowCount, viewportHeight, node.scrollTop);
    if (match.row <= view.first || match.row >= view.last - 2) {
      node.scrollTop = pastedTextScrollTopForRow(rowCount, viewportHeight, match.row);
    }
    this.setViewport(node.scrollTop, node.clientHeight || viewportHeight);
    this.#pendingReveal = { row: match.row, column: match.column };
    this.#revealDrawnMatch();
  }

  /** Ref callback of every match mark: a mark drawn after its match landed (its row's chunk arrived) finishes the reveal. */
  readonly onMatchMark = (node: HTMLElement | null): void => {
    if (node && this.#pendingReveal) this.#revealDrawnMatch();
  };

  /** Scrolls sideways to the pending match once its mark is drawn, so it sits a third into the text area. */
  #revealDrawnMatch(): void {
    const pending = this.#pendingReveal;
    const node = this.#scroller;
    if (!pending || !node) return;
    const mark = node.querySelector<HTMLElement>(
      '[data-pasted-text-row="' + String(pending.row) + '"] [data-pasted-text-match-start="' + String(pending.column) + '"]',
    );
    if (!mark) return;
    this.#pendingReveal = null;
    const box = node.getBoundingClientRect();
    const rect = mark.getBoundingClientRect();
    const left = rect.left - box.left - node.clientLeft + node.scrollLeft;
    if (left < node.scrollLeft + ROW_TEXT_LEFT_PX || left + rect.width > node.scrollLeft + node.clientWidth) {
      node.scrollLeft = Math.max(0, left - node.clientWidth / 3);
    }
  }

  readonly #onWorkerError = (): void => {
    this.#edit?.resolve(null);
    this.#edit = null;
    if (!this.#scroller) {
      this.#endWorker();
      return;
    }
    this.#set({ failed: true, busy: false });
  };

  readonly #onMessage = (event: MessageEvent<PastedTextViewerResult>): void => {
    const result = event.data;
    if (result.type === "error") {
      if (result.operation === "copy") {
        for (const copy of this.#copies.values()) copy.reject(new Error(result.message));
        this.#copies.clear();
        return;
      }
      this.#onWorkerError();
      return;
    }
    if (result.type === "copy") {
      this.#copies.get(result.requestId)?.resolve(result.blob);
      this.#copies.delete(result.requestId);
      return;
    }
    if (result.type === "edited") {
      const edit = this.#edit;
      if (!edit || edit.nextDoc !== result.doc) return;
      this.#edit = null;
      if (!this.#scroller) {
        // Closed while this edit was on its way: hand it to the composer, then end the worker.
        this.#endWorker();
        edit.resolve({ text: result.text, meta: result.meta });
        return;
      }
      this.#text = result.text;
      this.#fresh = new Set();
      this.#pending = new Set();
      this.#set({ doc: result.doc, rowCount: result.rowCount, busy: false });
      this.#requestVisible();
      if (this.#state.query) this.#startSearch(this.#state.query, false);
      edit.resolve({ text: result.text, meta: result.meta });
      return;
    }
    if (result.doc !== this.#state.doc) return;
    switch (result.type) {
      case "meta":
        if (result.rowCount !== this.#state.rowCount) this.#set({ rowCount: result.rowCount });
        this.#requestVisible();
        return;
      case "chunk": {
        this.#pending.delete(result.chunk);
        this.#fresh.add(result.chunk);
        const chunks = new Map(this.#state.chunks);
        chunks.set(result.chunk, { texts: result.texts, lines: result.lines, continued: result.continued });
        this.#set({ chunks });
        return;
      }
      case "search": {
        const { search } = this.#state;
        if (result.generation !== search.generation) return;
        const landing = search.current === -1 ? result.landing : null;
        this.#set({
          search: {
            ...search,
            count: result.count,
            done: result.done,
            capped: result.capped,
            ...(landing ? { current: landing.at, active: { row: landing.row, column: landing.column, length: landing.length } } : {}),
          },
        });
        if (landing && this.#revealLanding) this.#reveal(landing);
        return;
      }
      case "match": {
        const { search } = this.#state;
        if (result.generation !== search.generation || result.at !== search.current) return;
        const active = { row: result.row, column: result.column, length: result.length };
        this.#set({ search: { ...search, active } });
        this.#reveal(active);
        return;
      }
    }
  };
}
