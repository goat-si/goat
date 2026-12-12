// The pasted-text viewer's main-thread side: an external store (useSyncExternalStore) over its worker. The worker, the
// resize observer and the wheel listener live exactly as long as the viewer's scroll element: attachScroller is a stable
// React 19 ref callback whose cleanup terminates the worker and clears the one timer it can hold (the Copied flash), so a
// closed viewer leaves no worker and no timer behind. Every request to the worker comes from an event (scroll, resize,
// typing, a key, a worker answer), never from render.
import type { PastedTextChipMeta } from "@goat2/client/composer-paste";
import { observeResize } from "../lib/observeResize.ts";
import {
  leadingPastedTextChunks,
  PASTED_TEXT_CHUNK_LINES,
  pastedTextChunksFor,
  pastedTextScrollTopForLine,
  pastedTextViewport,
  PASTED_TEXT_ROW_HEIGHT,
  type PastedTextChunk,
  type PastedTextMatch,
} from "./pastedTextIndex.ts";
import type { PastedTextViewerRequest, PastedTextViewerResult } from "./pastedTextViewerProtocol.ts";

const MAX_CACHED_CHUNKS = 64;
const COPIED_FLASH_MS = 1_500;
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
  readonly lineCount: number;
  readonly chunks: ReadonlyMap<number, PastedTextChunk>;
  readonly scrollTop: number;
  readonly viewportHeight: number;
  readonly viewportWidth: number;
  readonly query: string;
  readonly search: PastedTextSearchState;
  /** The line being edited and its text (null while the worker reads a shortened line in full). */
  readonly editing: { readonly line: number; readonly text: string | null } | null;
  /** An edit or a revision is being applied: editing waits. */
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
  #charWidth = 7.2;
  /** Chunks answered for the current body; the others still show the last body's lines until theirs arrive. */
  #fresh = new Set<number>();
  #pending = new Set<number>();
  #copyId = 0;
  readonly #copies = new Map<number, { resolve: (blob: Blob) => void; reject: (cause: Error) => void }>();
  #edit: { readonly nextDoc: number; readonly resolve: (result: PastedTextEditResult | null) => void } | null = null;
  #copiedTimer: ReturnType<typeof setTimeout> | null = null;
  /** Whether the running search scrolls to where it lands: a typed query does; one re-run after an edit keeps the view. */
  #revealLanding = true;

  constructor(text: string, lineCount: number, createWorker: () => Worker = createPastedTextWorker) {
    this.#text = text;
    this.#createWorker = createWorker;
    // The first screen comes from the body itself, so the viewer draws rows in its first frame.
    const chunks = new Map<number, PastedTextChunk>();
    leadingPastedTextChunks(text, 2).forEach((chunk, at) => chunks.set(at, chunk));
    this.#state = {
      doc: 0,
      lineCount: Math.max(1, lineCount),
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
    this.#scroller = node;
    const probe = node.querySelector<HTMLElement>("[data-pasted-text-char-probe]");
    if (probe && probe.getBoundingClientRect().width > 0) this.#charWidth = probe.getBoundingClientRect().width / 10;
    const worker = this.#createWorker();
    this.#worker = worker;
    worker.addEventListener("message", this.#onMessage);
    worker.addEventListener("error", this.#onWorkerError);
    this.#post({ type: "load", doc: this.#state.doc, text: this.#text });
    this.#fresh = new Set();
    this.#pending = new Set();
    this.setViewport(node.scrollTop, node.clientHeight || this.#state.viewportHeight, node.clientWidth || this.#state.viewportWidth);
    if (this.#state.query) this.#startSearch(this.#state.query, false);
    const stopResize = observeResize(node, () => this.setViewport(node.scrollTop, node.clientHeight, node.clientWidth));
    // A scaled track (over ~400,000 lines) would move many rows per wheel notch: move by the notch's own pixels.
    const onWheel = (event: WheelEvent) => {
      const { scale } = pastedTextViewport(this.#state.lineCount, this.#state.viewportHeight, node.scrollTop);
      if (scale <= 1 || event.ctrlKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
      event.preventDefault();
      const delta = event.deltaY * (event.deltaMode === 1 ? PASTED_TEXT_ROW_HEIGHT : event.deltaMode === 2 ? node.clientHeight : 1);
      node.scrollTop += delta / scale;
    };
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      stopResize();
      node.removeEventListener("wheel", onWheel);
      worker.removeEventListener("message", this.#onMessage);
      worker.removeEventListener("error", this.#onWorkerError);
      worker.terminate();
      if (this.#worker === worker) this.#worker = null;
      if (this.#scroller === node) this.#scroller = null;
      if (this.#copiedTimer !== null) clearTimeout(this.#copiedTimer);
      this.#copiedTimer = null;
      for (const copy of this.#copies.values()) copy.reject(new Error("closed"));
      this.#copies.clear();
      this.#edit?.resolve(null);
      this.#edit = null;
      this.#pending.clear();
      if (this.#state.busy || this.#state.copied) this.#set({ busy: false, copied: false });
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

  beginEdit(line: number): void {
    if (this.#state.busy || line < 0 || line >= this.#state.lineCount) return;
    // The editor sits at the list's left edge, as wide as the list.
    if (this.#scroller) this.#scroller.scrollLeft = 0;
    const chunk = Math.floor(line / PASTED_TEXT_CHUNK_LINES);
    const local = line % PASTED_TEXT_CHUNK_LINES;
    const rows = this.#fresh.has(chunk) || this.#state.doc === 0 ? this.#state.chunks.get(chunk) : undefined;
    const known = rows && !rows.clipped.includes(local) ? rows.lines[local] : undefined;
    this.#set({ editing: { line, text: known ?? null } });
    if (known === undefined) this.#post({ type: "line", doc: this.#state.doc, line });
  }

  setEditText(text: string): void {
    const { editing } = this.#state;
    if (editing && editing.text !== null) this.#set({ editing: { line: editing.line, text } });
  }

  cancelEdit(): void {
    if (this.#state.editing) this.#set({ editing: null });
  }

  /** Applies the open edit in the worker; resolves with the new body (null: unchanged, superseded or closed). */
  commitEdit(): Promise<PastedTextEditResult | null> {
    const { editing, busy, doc, chunks } = this.#state;
    if (!editing || editing.text === null || busy || !this.#worker) {
      this.cancelEdit();
      return Promise.resolve(null);
    }
    const chunk = Math.floor(editing.line / PASTED_TEXT_CHUNK_LINES);
    const local = editing.line % PASTED_TEXT_CHUNK_LINES;
    const before = chunks.get(chunk);
    if (before && !before.clipped.includes(local) && before.lines[local] === editing.text) {
      this.cancelEdit();
      return Promise.resolve(null);
    }
    const nextDoc = doc + 1;
    // Show the edited line at once; the worker's chunks for the new body replace it.
    const patched = new Map(chunks);
    if (before && !editing.text.includes("\n")) {
      patched.set(chunk, { lines: before.lines.map((row, at) => (at === local ? editing.text ?? row : row)), clipped: before.clipped.filter((at) => at !== local) });
    }
    this.#set({ editing: null, busy: true, chunks: patched });
    this.#post({ type: "edit", doc, nextDoc, line: editing.line, text: editing.text });
    return new Promise((resolve) => {
      this.#edit = { nextDoc, resolve };
    });
  }

  /** Shows another revision's body (undo, redo, a refused edit): a new body for the worker, the view kept in place. */
  load(text: string, lineCount: number): void {
    this.#edit?.resolve(null);
    this.#edit = null;
    this.#text = text;
    const doc = this.#state.doc + 1;
    this.#fresh = new Set();
    this.#pending = new Set();
    this.#set({ doc, lineCount: Math.max(1, lineCount), editing: null, busy: false });
    this.#post({ type: "load", doc, text });
    this.#requestVisible();
    if (this.#state.query) this.#startSearch(this.#state.query, false);
  }

  /** The whole body as a Blob the worker builds in parts; pass the promise to a ClipboardItem inside the click. */
  copy(): Promise<Blob> {
    if (!this.#worker) return Promise.reject(new Error("closed"));
    this.#copyId += 1;
    const requestId = this.#copyId;
    this.#post({ type: "copy", doc: this.#state.doc, requestId });
    return new Promise((resolve, reject) => {
      this.#copies.set(requestId, { resolve, reject });
    });
  }

  markCopied(): void {
    if (this.#copiedTimer !== null) clearTimeout(this.#copiedTimer);
    this.#set({ copied: true });
    this.#copiedTimer = setTimeout(() => {
      this.#copiedTimer = null;
      this.#set({ copied: false });
    }, COPIED_FLASH_MS);
  }

  /** Workers and timers this viewer holds now (0 and 0 once its scroll element is gone). */
  liveResources(): { readonly workers: number; readonly timers: number } {
    return { workers: this.#worker ? 1 : 0, timers: this.#copiedTimer === null ? 0 : 1 };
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
    const first = pastedTextViewport(this.#state.lineCount, this.#state.viewportHeight, this.#state.scrollTop).first;
    this.#set({ search: { generation, count: 0, done: query.length === 0, capped: false, current: -1, active: null } });
    // An empty query is posted too: it ends the worker's running search at once.
    this.#post({ type: "search", doc: this.#state.doc, generation, query, fromLine: first });
  }

  #requestVisible(): void {
    if (!this.#worker) return;
    const { lineCount, viewportHeight, scrollTop, doc, chunks } = this.#state;
    const view = pastedTextViewport(lineCount, viewportHeight, scrollTop);
    const wanted = pastedTextChunksFor(view.first, view.last, lineCount);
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
    const { lineCount, viewportHeight } = this.#state;
    const view = pastedTextViewport(lineCount, viewportHeight, node.scrollTop);
    if (match.line <= view.first || match.line >= view.last - 2) {
      node.scrollTop = pastedTextScrollTopForLine(lineCount, viewportHeight, match.line);
    }
    const x = ROW_TEXT_LEFT_PX + match.column * this.#charWidth;
    if (x < node.scrollLeft + ROW_TEXT_LEFT_PX || x + match.length * this.#charWidth > node.scrollLeft + node.clientWidth) {
      node.scrollLeft = Math.max(0, x - node.clientWidth / 3);
    }
    this.setViewport(node.scrollTop, node.clientHeight || viewportHeight);
  }

  readonly #onWorkerError = (): void => {
    this.#edit?.resolve(null);
    this.#edit = null;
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
      this.#text = result.text;
      this.#fresh = new Set();
      this.#pending = new Set();
      this.#set({ doc: result.doc, lineCount: result.lineCount, busy: false });
      this.#requestVisible();
      if (this.#state.query) this.#startSearch(this.#state.query, false);
      edit.resolve({ text: result.text, meta: result.meta });
      return;
    }
    if (result.doc !== this.#state.doc) return;
    switch (result.type) {
      case "meta":
        if (result.lineCount !== this.#state.lineCount) this.#set({ lineCount: result.lineCount });
        this.#requestVisible();
        return;
      case "chunk": {
        this.#pending.delete(result.chunk);
        this.#fresh.add(result.chunk);
        const chunks = new Map(this.#state.chunks);
        chunks.set(result.chunk, { lines: result.lines, clipped: result.clipped });
        this.#set({ chunks });
        return;
      }
      case "line": {
        const { editing } = this.#state;
        if (editing && editing.line === result.line && editing.text === null) {
          this.#set({ editing: { line: result.line, text: result.text } });
        }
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
            ...(landing ? { current: landing.at, active: { line: landing.line, column: landing.column, length: landing.length } } : {}),
          },
        });
        if (landing && this.#revealLanding) this.#reveal(landing);
        return;
      }
      case "match": {
        const { search } = this.#state;
        if (result.generation !== search.generation || result.at !== search.current) return;
        const active = { line: result.line, column: result.column, length: result.length };
        this.#set({ search: { ...search, active } });
        this.#reveal(active);
        return;
      }
    }
  };
}
