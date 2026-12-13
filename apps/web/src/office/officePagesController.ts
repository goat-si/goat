import { observeResize } from "~/lib/observeResize";

export type PageSize = {
  readonly width: number;
  readonly height: number;
  readonly background?: string | undefined;
};

export type PaintPage = (
  index: number,
  canvas: HTMLCanvasElement,
  scale: number,
  signal: AbortSignal,
) => Promise<void>;

export interface OfficePagesSnapshot {
  readonly width: number;
  readonly settledWidth: number;
  readonly mounted: number;
  readonly near: Readonly<Record<number, boolean>>;
}

export interface OfficePagesController {
  subscribe(listener: () => void): () => void;
  snapshot(): OfficePagesSnapshot;
  update(input: {
    readonly pages: readonly PageSize[];
    readonly paint: PaintPage;
    readonly onPageChange?: ((index: number) => void) | undefined;
    readonly onError: (error: unknown) => void;
  }): void;
  attachRoot(el: HTMLDivElement | null): (() => void) | undefined;
  attachRow(index: number): (el: HTMLDivElement | null) => (() => void) | undefined;
  attachCanvas(index: number): (el: HTMLCanvasElement | null) => (() => void) | undefined;
  scrollTo(index: number, y?: number): void;
  getScrollTop(): number | undefined;
  cancelPendingScroll(): void;
  handleScroll(): void;
}

export function createOfficePagesController(initial: {
  readonly pages: readonly PageSize[];
  readonly paint: PaintPage;
  readonly onPageChange?: ((index: number) => void) | undefined;
  readonly onError: (error: unknown) => void;
}): OfficePagesController {
  let pages = initial.pages;
  let paint = initial.paint;
  let onPageChange = initial.onPageChange;
  let onError = initial.onError;

  let snapshot: OfficePagesSnapshot = {
    width: 0,
    settledWidth: 0,
    mounted: Math.min(6, Math.max(6, pages.length)),
    near: {},
  };
  const listeners = new Set<() => void>();
  const publish = (next: OfficePagesSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  let root: HTMLDivElement | null = null;
  let observer: IntersectionObserver | null = null;
  const rows = new Map<number, HTMLDivElement>();
  const rowIndexByElement = new WeakMap<Element, number>();
  const canvases = new Map<number, HTMLCanvasElement>();
  const paintControllers = new Map<number, AbortController>();
  const rowRefCache = new Map<number, (el: HTMLDivElement | null) => (() => void) | undefined>();
  const canvasRefCache = new Map<
    number,
    (el: HTMLCanvasElement | null) => (() => void) | undefined
  >();

  let ratio = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
  let dprCleanup: (() => void) | null = null;
  let mountTimer: ReturnType<typeof setTimeout> | undefined;
  let resizeTimer: ReturnType<typeof setTimeout> | undefined;
  let pendingScroll: { readonly index: number; readonly y: number; readonly top: number } | undefined;
  let programmaticScrollTop: number | undefined;

  const scheduleBatchMount = () => {
    if (mountTimer !== undefined || snapshot.mounted >= pages.length) return;
    mountTimer = setTimeout(() => {
      mountTimer = undefined;
      if (listeners.size === 0) return;
      const nextMounted = Math.min(pages.length, snapshot.mounted + 50);
      if (nextMounted !== snapshot.mounted) {
        publish({ ...snapshot, mounted: nextMounted });
      }
      scheduleBatchMount();
    }, 0);
  };

  const rasterScaleFor = (page: PageSize) =>
    Math.min(1, Math.max(0, (snapshot.settledWidth || snapshot.width) - 48) / page.width);

  const paintPageAt = (index: number) => {
    const existing = paintControllers.get(index);
    existing?.abort();
    paintControllers.delete(index);

    const canvas = canvases.get(index);
    const page = pages[index];
    const isNear = snapshot.near[index] === true;
    if (!canvas || !page) return;
    if (!isNear) {
      canvas.width = 0;
      canvas.height = 0;
      return;
    }
    const rasterScale = rasterScaleFor(page);
    if (ratio <= 0 || rasterScale <= 0) return;

    const controller = new AbortController();
    paintControllers.set(index, controller);
    void paint(index, canvas, rasterScale, controller.signal).catch((cause: unknown) => {
      if (!controller.signal.aborted) onError(cause);
    });
  };

  const repaintAllNear = () => {
    for (const index of canvases.keys()) {
      paintPageAt(index);
    }
  };

  const watchDpr = () => {
    dprCleanup?.();
    dprCleanup = null;
    if (typeof matchMedia !== "function") return;
    const query = matchMedia(`(resolution: ${ratio}dppx)`);
    const onChange = () => {
      const nextRatio = window.devicePixelRatio || 1;
      if (nextRatio === ratio) return;
      ratio = nextRatio;
      watchDpr();
      repaintAllNear();
    };
    query.addEventListener("change", onChange);
    dprCleanup = () => query.removeEventListener("change", onChange);
  };

  const scrollToRow = (row: HTMLDivElement, page: PageSize, y: number) => {
    if (!root) return;
    const before = root.scrollTop;
    const scale = Math.min(1, Math.max(0, snapshot.width - 48) / page.width);
    root.scrollTo({ top: row.offsetTop + y * scale - 24 });
    if (root.scrollTop !== before) programmaticScrollTop = root.scrollTop;
  };

  const scrollTo = (index: number, y = 0) => {
    const row = rows.get(index);
    const page = pages[index];
    pendingScroll = row && page ? undefined : { index, y, top: root?.scrollTop ?? 0 };
    if (row && page) scrollToRow(row, page, y);
  };

  const teardownAll = () => {
    clearTimeout(mountTimer);
    mountTimer = undefined;
    clearTimeout(resizeTimer);
    resizeTimer = undefined;
    dprCleanup?.();
    dprCleanup = null;
    for (const c of paintControllers.values()) c.abort();
    paintControllers.clear();
    observer?.disconnect();
    observer = null;
  };

  const attachRoot = (el: HTMLDivElement | null): (() => void) | undefined => {
    if (el === null) return undefined;
    root = el;
    const initialWidth = el.clientWidth;
    if (initialWidth !== snapshot.width) {
      publish({ ...snapshot, width: initialWidth, settledWidth: snapshot.settledWidth || initialWidth });
    }
    const io = new IntersectionObserver(
      (entries) => {
        let changed = false;
        const nextNear: Record<number, boolean> = { ...snapshot.near };
        const dirtyIndexes: number[] = [];
        for (const entry of entries) {
          const index = rowIndexByElement.get(entry.target);
          if (index === undefined) continue;
          const isNear = entry.isIntersecting;
          if (nextNear[index] !== isNear) {
            nextNear[index] = isNear;
            changed = true;
            dirtyIndexes.push(index);
          }
        }
        if (changed) {
          publish({ ...snapshot, near: nextNear });
          for (const index of dirtyIndexes) paintPageAt(index);
        }
      },
      { root: el, rootMargin: "100% 0px" },
    );
    observer = io;
    for (const rowEl of rows.values()) io.observe(rowEl);

    const unobserve = observeResize(el, ([entry]) => {
      if (!entry) return;
      const next = entry.contentRect.width;
      if (next !== snapshot.width) {
        publish({ ...snapshot, width: next });
      }
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        resizeTimer = undefined;
        if (next !== snapshot.settledWidth) {
          publish({ ...snapshot, settledWidth: next });
          repaintAllNear();
        }
      }, 150);
    });

    watchDpr();
    scheduleBatchMount();

    return () => {
      clearTimeout(resizeTimer);
      resizeTimer = undefined;
      unobserve();
      io.disconnect();
      if (observer === io) observer = null;
      if (root === el) root = null;
    };
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1) {
        scheduleBatchMount();
        watchDpr();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          queueMicrotask(() => {
            if (listeners.size === 0) teardownAll();
          });
        }
      };
    },
    snapshot: () => snapshot,
    update(next) {
      const pagesChanged = next.pages !== pages;
      const paintChanged = next.paint !== paint;
      pages = next.pages;
      paint = next.paint;
      onPageChange = next.onPageChange;
      onError = next.onError;
      if (pendingScroll && pendingScroll.index >= pages.length) {
        pendingScroll = undefined;
      }
      if (pagesChanged) scheduleBatchMount();
      if (pagesChanged || paintChanged) repaintAllNear();
    },
    attachRoot,
    attachRow(index) {
      const cached = rowRefCache.get(index);
      if (cached) return cached;
      const ref = (el: HTMLDivElement | null): (() => void) | undefined => {
        if (el === null) return undefined;
        rows.set(index, el);
        rowIndexByElement.set(el, index);
        observer?.observe(el);
        const pending = pendingScroll;
        const page = pages[index];
        if (pending && pending.index === index && page) {
          pendingScroll = undefined;
          if (root?.scrollTop === pending.top) scrollToRow(el, page, pending.y);
        }
        return () => {
          observer?.unobserve(el);
          if (rows.get(index) === el) rows.delete(index);
        };
      };
      rowRefCache.set(index, ref);
      return ref;
    },
    attachCanvas(index) {
      const cached = canvasRefCache.get(index);
      if (cached) return cached;
      const ref = (el: HTMLCanvasElement | null): (() => void) | undefined => {
        if (el === null) return undefined;
        canvases.set(index, el);
        paintPageAt(index);
        return () => {
          paintControllers.get(index)?.abort();
          paintControllers.delete(index);
          if (canvases.get(index) === el) canvases.delete(index);
        };
      };
      canvasRefCache.set(index, ref);
      return ref;
    },
    scrollTo,
    getScrollTop() {
      return root?.scrollTop;
    },
    cancelPendingScroll() {
      pendingScroll = undefined;
    },
    handleScroll() {
      if (!root) return;
      const programmaticTop = programmaticScrollTop;
      if (programmaticTop !== undefined) {
        programmaticScrollTop = undefined;
        if (Math.abs(root.scrollTop - programmaticTop) <= 1) return;
      }
      if (!onPageChange) return;
      if (
        root.scrollHeight > root.clientHeight &&
        root.scrollTop + root.clientHeight >= root.scrollHeight - 1
      ) {
        onPageChange(Math.min(snapshot.mounted, pages.length) - 1);
        return;
      }
      for (const [index, row] of [...rows].sort(([a], [b]) => a - b)) {
        if (row.offsetTop + row.offsetHeight > root.scrollTop + 24) {
          onPageChange(index);
          break;
        }
      }
    },
  };
}
