import "~/i18n/groups/office";
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import { webT } from "~/timeline/webI18n";
import {
  createOfficePagesController,
  type OfficePagesController,
  type PaintPage,
} from "./officePagesController";
import { PreviewError } from "./previewFailure";
import { rasterize, type VectorBitmap } from "./vector-pictures";
import type { WordMethods, WordOpened, WordPageSize, WordSpan } from "./word-protocol";
import { createWorkerClient } from "./worker-rpc";

export interface WordSessionSnapshot {
  readonly pages: readonly WordPageSize[] | null;
}

export interface WordPageTextStore {
  subscribe(listener: () => void): () => void;
  snapshot(): readonly WordSpan[];
}

export interface WordSession {
  readonly pagesController: OfficePagesController;
  subscribe(listener: () => void): () => void;
  snapshot(): WordSessionSnapshot;
  textStore(index: number): WordPageTextStore;
  followBookmark(bookmark: string): void;
  cancelBookmarkOnMove(): void;
}

/** A page asks again when its pictures had to make room for another page. After this many turns it stays as it is. */
const PICTURE_ROUNDS = 3;

const noopPaint: PaintPage = async () => undefined;

function pageCountDetails(count: number, loading: boolean): string {
  if (loading) return webT("office.word.pagesPlus", { count: String(count) });
  return webT(count === 1 ? "office.word.pageOne" : "office.word.pageOther", {
    count: String(count),
  });
}

export function createWordSession(deps: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly password?: string | undefined;
  /** The engine to draw with. Word when absent. */
  readonly createWorker?: (() => Worker) | undefined;
  readonly onOpened?: ((result: WordOpened) => void) | undefined;
  /** A page left out pictures. */
  readonly onLimited?: (() => void) | undefined;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}): WordSession {
  let snapshot: WordSessionSnapshot = { pages: null };
  const listeners = new Set<() => void>();
  const publish = (next: WordSessionSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const pagesController = createOfficePagesController({
    pages: [],
    paint: noopPaint,
    onError: deps.onError,
  });

  let started = false;
  let controller: AbortController | null = null;
  let engine: ReturnType<typeof createWorkerClient<WordMethods>> | null = null;
  const textStores = new Map<number, WordPageTextStore>();
  const textRefreshers = new Map<number, () => void>();

  const bookmarks: {
    request: number;
    laidOut: boolean;
    pending: string | undefined;
    top: number | undefined;
  } = {
    request: 0,
    laidOut: false,
    pending: undefined,
    top: undefined,
  };

  const teardown = () => {
    controller?.abort();
    controller = null;
    engine?.close();
    engine = null;
    started = false;
  };

  const start = () => {
    if (started) return;
    started = true;
    const activeController = new AbortController();
    controller = activeController;
    bookmarks.request += 1;
    bookmarks.laidOut = false;
    bookmarks.pending = undefined;

    const worker = deps.createWorker?.() ?? new Worker(new URL("./document.worker.ts", import.meta.url), { type: "module" });
    const activeEngine = createWorkerClient<WordMethods>(worker);
    engine = activeEngine;

    const fail = (error: unknown) => {
      if (!activeController.signal.aborted) deps.onError(error);
    };
    worker.addEventListener("error", fail);
    worker.addEventListener("messageerror", fail);

    const paint: PaintPage = async (index, canvas, scale, signal) => {
      const paintAttempt = async (round: number): Promise<void> => {
        const painted = await activeEngine.call(
          "paint",
          { index, scale, ratio: window.devicePixelRatio || 1 },
          { key: `paint:${index}`, signal },
        );
        void activeEngine
          .call("build", { index: index + 1 }, { key: "build", signal })
          .catch(() => undefined);
        if (!painted) return;
        const context = canvas.getContext("bitmaprenderer");
        if (!context || signal.aborted) {
          painted.bitmap.close();
          return;
        }
        canvas.width = painted.bitmap.width;
        canvas.height = painted.bitmap.height;
        context.transferFromImageBitmap(painted.bitmap);
        if (painted.limited || (round === PICTURE_ROUNDS && painted.vectors.length > 0)) deps.onLimited?.();
        if (round === PICTURE_ROUNDS || !painted.vectors.length) return;
        // One at a time: they are decoded in the window, and a page can bring many.
        const bitmaps: VectorBitmap[] = [];
        for (const vector of painted.vectors) {
          if (!signal.aborted) bitmaps.push(await rasterize(vector));
        }
        if (signal.aborted) {
          bitmaps.forEach((value) => value.bitmap?.close());
          return;
        }
        await activeEngine.call("vectors", bitmaps, {
          transfer: bitmaps.flatMap((value) => (value.bitmap ? [value.bitmap] : [])),
          signal,
        });
        if (!signal.aborted) await paintAttempt(round + 1);
      };
      await paintAttempt(1);
    };

    const buffer = deps.bytes.slice(0);
    void activeEngine
      .call("open", { bytes: buffer, pack: deps.pack, password: deps.password }, { transfer: [buffer], signal: activeController.signal })
      .then(async (first) => {
        if (activeController.signal.aborted) return;
        deps.onOpened?.(first);
        pagesController.update({ pages: first.pages, paint, onError: deps.onError });
        publish({ pages: first.pages });
        deps.onDetails(pageCountDetails(first.pages.length, first.loading));
        bookmarks.laidOut = !first.loading;
        if (!first.loading) return;
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        while (!activeController.signal.aborted) {
          const step = await activeEngine.call("layout", undefined, {
            signal: activeController.signal,
          });
          if (!step.done) continue;
          if (step.pages.length > 1000) throw new PreviewError({ code: "word-too-many-pages" });
          pagesController.update({ pages: step.pages, paint, onError: deps.onError });
          publish({ pages: step.pages });
          for (const [pageIndex, refresh] of textRefreshers) {
            if (pageIndex < step.pages.length) refresh();
          }
          deps.onDetails(pageCountDetails(step.pages.length, false));
          bookmarks.laidOut = true;
          const pending = bookmarks.pending;
          const request = bookmarks.request;
          bookmarks.pending = undefined;
          if (pending === undefined) break;
          const target = await activeEngine.call("bookmark", { name: pending });
          if (
            target &&
            request === bookmarks.request &&
            bookmarks.top === pagesController.getScrollTop()
          ) {
            pagesController.scrollTo(target.index, target.y);
          }
          break;
        }
      })
      .catch(fail);
  };

  return {
    pagesController,
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1) start();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          queueMicrotask(() => {
            if (listeners.size === 0) teardown();
          });
        }
      };
    },
    snapshot: () => snapshot,
    textStore(index) {
      const cached = textStores.get(index);
      if (cached) return cached;
      let spans: readonly WordSpan[] = [];
      const pageListeners = new Set<() => void>();
      let fetchController: AbortController | null = null;
      const loadText = () => {
        if (!engine || pageListeners.size === 0) return;
        fetchController?.abort();
        const active = new AbortController();
        fetchController = active;
        void engine
          .call("text", { index }, { signal: active.signal })
          .then((result) => {
            if (active.signal.aborted) return;
            spans = result;
            for (const fn of pageListeners) fn();
          })
          .catch(() => undefined);
      };
      textRefreshers.set(index, loadText);
      const store: WordPageTextStore = {
        subscribe(listener) {
          pageListeners.add(listener);
          if (pageListeners.size === 1 && !fetchController) loadText();
          return () => {
            pageListeners.delete(listener);
            if (pageListeners.size === 0) {
              queueMicrotask(() => {
                if (pageListeners.size === 0) {
                  fetchController?.abort();
                  fetchController = null;
                }
              });
            }
          };
        },
        snapshot: () => spans,
      };
      textStores.set(index, store);
      return store;
    },
    followBookmark(bookmark) {
      const activeEngine = engine;
      if (!activeEngine) return;
      const request = ++bookmarks.request;
      bookmarks.pending = undefined;
      bookmarks.top = pagesController.getScrollTop();
      const laidOut = bookmarks.laidOut;
      const find = () => activeEngine.call("bookmark", { name: bookmark });
      void find()
        .then(async (found) => {
          if (request !== bookmarks.request) return;
          if (!found && !bookmarks.laidOut) {
            bookmarks.pending = bookmark;
            return;
          }
          const target = found ?? (laidOut ? undefined : await find());
          if (
            target &&
            request === bookmarks.request &&
            bookmarks.top === pagesController.getScrollTop()
          ) {
            pagesController.scrollTo(target.index, target.y);
          }
        })
        .catch(deps.onError);
    },
    cancelBookmarkOnMove() {
      if (pagesController.getScrollTop() === bookmarks.top) return;
      bookmarks.request += 1;
      bookmarks.pending = undefined;
    },
  };
}
