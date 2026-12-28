import "~/i18n/groups/office";
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import { webT } from "~/timeline/webI18n";
import {
  createOfficePagesController,
  type OfficePagesController,
  type PaintPage,
} from "./officePagesController";
import { PreviewError } from "./previewFailure";
import type { SlideMethods, SlideSummary } from "./slide-protocol";
import { rasterize } from "./vector-pictures";
import { createWorkerClient } from "./worker-rpc";

export interface PresentationSessionSnapshot {
  readonly slides: readonly SlideSummary[] | null;
  readonly page: number;
  readonly failed: Readonly<Record<number, boolean>>;
}

export interface PresentationSession {
  readonly pagesController: OfficePagesController;
  subscribe(listener: () => void): () => void;
  snapshot(): PresentationSessionSnapshot;
  selectSlide(index: number): void;
}

const noopPaint: PaintPage = async () => undefined;

export function createPresentationSession(deps: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}): PresentationSession {
  let snapshot: PresentationSessionSnapshot = {
    slides: null,
    page: 0,
    failed: {},
  };
  const listeners = new Set<() => void>();
  const publish = (next: PresentationSessionSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const setPage = (index: number) => {
    if (snapshot.page === index) return;
    publish({ ...snapshot, page: index });
  };

  const pagesController = createOfficePagesController({
    pages: [],
    paint: noopPaint,
    onPageChange: setPage,
    onError: deps.onError,
  });

  let started = false;
  let controller: AbortController | null = null;
  let engine: ReturnType<typeof createWorkerClient<SlideMethods>> | null = null;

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
    const worker = new Worker(new URL("./presentation.worker.ts", import.meta.url), {
      type: "module",
    });
    const activeEngine = createWorkerClient<SlideMethods>(worker);
    engine = activeEngine;

    const fail = (cause: unknown) => {
      if (!activeController.signal.aborted) deps.onError(cause);
    };
    worker.addEventListener("error", fail);
    worker.addEventListener("messageerror", fail);

    const paint: PaintPage = async (index, canvas, scale, signal) => {
      const paintAttempt = async (again: boolean): Promise<void> => {
        const result = await activeEngine.call(
          "paint",
          { index, density: (window.devicePixelRatio || 1) * scale },
          { key: `slide:${index}`, signal },
        );
        if (signal.aborted || result.kind === "cancelled") {
          if (result.kind === "painted") result.bitmap.close();
          return;
        }
        const isFailed = result.kind === "failed";
        if (snapshot.failed[index] !== isFailed) {
          publish({ ...snapshot, failed: { ...snapshot.failed, [index]: isFailed } });
        }
        if (result.kind === "failed") return;
        const context = canvas.getContext("bitmaprenderer");
        if (!context) {
          result.bitmap.close();
          throw new PreviewError({ code: "presentation-no-canvas" });
        }
        canvas.width = result.bitmap.width;
        canvas.height = result.bitmap.height;
        context.transferFromImageBitmap(result.bitmap);
        if (again || !result.vectors.length) return;
        const bitmaps = await Promise.all(result.vectors.map(rasterize));
        if (signal.aborted) {
          bitmaps.forEach((value) => value.bitmap?.close());
          return;
        }
        await activeEngine.call("vectors", bitmaps, {
          transfer: bitmaps.flatMap((value) => (value.bitmap ? [value.bitmap] : [])),
          signal,
        });
        if (!signal.aborted) await paintAttempt(true);
      };
      await paintAttempt(false);
    };

    const buffer = deps.bytes.slice(0);
    void activeEngine
      .call("open", { bytes: buffer, pack: deps.pack }, { transfer: [buffer], signal: activeController.signal })
      .then((slides) => {
        if (activeController.signal.aborted) return;
        if (slides.length === 0 || slides.length > 500) {
          throw new PreviewError({ code: "presentation-slide-count" });
        }
        pagesController.update({
          pages: slides,
          paint,
          onPageChange: setPage,
          onError: deps.onError,
        });
        publish({ ...snapshot, slides });
        deps.onDetails(
          webT(slides.length === 1 ? "office.slide.countOne" : "office.slide.countOther", {
            count: String(slides.length),
          }),
        );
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
    selectSlide(index) {
      setPage(index);
      pagesController.scrollTo(index);
    },
  };
}
