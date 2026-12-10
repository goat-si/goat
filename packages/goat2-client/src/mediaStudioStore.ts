// Media Studio state shared by Web and Mobile: one library list per filter with paging, optimistic save and delete,
// and in-flight generations (one pending tile per request, cancelable, failed ones kept until dismissed or retried).
// Platform code supplies the transport (MediaStudioApi); this module owns no timers and no rendering.
import type {
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
  MediaKind,
  MediaLibraryItem,
  MediaLibraryPage,
  MediaLibraryUpdateArgs,
} from "@goat2/contracts-rs";
import {
  buildMediaLibraryQuery,
  mediaItemMatchesFilter,
  mediaLibraryUrlsStale,
  mergeMediaLibraryItems,
  type MediaLibraryFilter,
} from "./mediaLibrary.ts";

export type MediaStudioGenerateRequest =
  | { readonly operation: "generate_image"; readonly args: MediaGenerateImageArgs }
  | { readonly operation: "edit_image"; readonly args: MediaEditImageArgs }
  | { readonly operation: "generate_video"; readonly args: MediaGenerateVideoArgs };

/** The part of a platform AbortSignal the store reads (this package has no DOM types). */
export interface MediaAbortSignal {
  readonly aborted: boolean;
}

/** A platform AbortController (`() => new AbortController()` on Web and Mobile). */
export interface MediaAbortHandle<S extends MediaAbortSignal> {
  readonly signal: S;
  abort(): void;
}

export interface MediaStudioApi<S extends MediaAbortSignal = MediaAbortSignal> {
  list(query: string, signal?: S): Promise<MediaLibraryPage>;
  update(id: string, args: MediaLibraryUpdateArgs): Promise<MediaLibraryItem>;
  remove(id: string): Promise<void>;
  generate(request: MediaStudioGenerateRequest, signal: S): Promise<MediaGenerationResult>;
}

export interface MediaPendingJob {
  readonly id: string;
  readonly kind: MediaKind;
  readonly request: MediaStudioGenerateRequest;
  readonly prompt: string;
  readonly aspectRatio: string | null;
  readonly startedAtMs: number;
  readonly status: "running" | "failed";
  readonly error: string | null;
}

export interface MediaStudioState {
  readonly filter: MediaLibraryFilter;
  readonly items: ReadonlyArray<MediaLibraryItem>;
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly error: string | null;
  readonly nextCursor: string | null;
  readonly total: number;
  readonly loadingMore: boolean;
  readonly pending: ReadonlyArray<MediaPendingJob>;
  /** Library id of the newest finished generation (lets a view scroll to or highlight it). */
  readonly lastCreatedId: string | null;
}

export interface MediaStudioStore {
  getState(): MediaStudioState;
  subscribe(listener: () => void): () => void;
  setFilter(filter: MediaLibraryFilter): void;
  /** Loads the first page of the current filter again (keeps the shown items until it answers). */
  refresh(): Promise<void>;
  loadMore(): Promise<void>;
  /** Refetches when shown capability URLs expire soon. */
  refreshIfStale(nowMs?: number): void;
  setSaved(id: string, saved: boolean): Promise<void>;
  remove(id: string): Promise<void>;
  /** Starts `count` parallel requests (images only; videos always 1). Returns the pending job ids. */
  generate(request: MediaStudioGenerateRequest, count?: number): string[];
  cancel(jobId: string): void;
  dismiss(jobId: string): void;
  /** Runs a failed job again with the same idempotency key (the host answers a finished one from its cache). */
  retry(jobId: string): string | null;
  /** Aborts every in-flight request (the view unmounting for good). */
  dispose(): void;
}

export interface MediaStudioStoreOptions<S extends MediaAbortSignal> {
  readonly createAbort: () => MediaAbortHandle<S>;
  readonly now?: () => number;
  readonly pageSize?: number;
  readonly newRequestId?: () => string;
}

function errorMessage(err: unknown, fallback: string): string {
  if (typeof err === "object" && err !== null && "message" in err && typeof err.message === "string" && err.message.trim()) {
    return err.message;
  }
  return fallback;
}

function isAbort(err: unknown): boolean {
  return typeof err === "object" && err !== null && "name" in err && err.name === "AbortError";
}

function defaultRequestId(): string {
  return `mg-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

const MAX_PARALLEL = 4;

export function createMediaStudioStore<S extends MediaAbortSignal>(
  api: MediaStudioApi<S>,
  options: MediaStudioStoreOptions<S>,
): MediaStudioStore {
  const createAbort = options.createAbort;
  const now = options.now ?? (() => Date.now());
  const pageSize = options.pageSize ?? 60;
  const newRequestId = options.newRequestId ?? defaultRequestId;
  const listeners = new Set<() => void>();
  const controllers = new Map<string, MediaAbortHandle<S>>();
  let listController: MediaAbortHandle<S> | null = null;
  let listEpoch = 0;
  let disposed = false;
  let state: MediaStudioState = {
    filter: "all",
    items: [],
    status: "idle",
    error: null,
    nextCursor: null,
    total: 0,
    loadingMore: false,
    pending: [],
    lastCreatedId: null,
  };

  function set(patch: Partial<MediaStudioState>): void {
    state = { ...state, ...patch };
    for (const listener of listeners) listener();
  }

  /** `limit` lets a link refresh reload as many items as are shown (up to one 100-item page). */
  async function loadFirst(limit: number = pageSize): Promise<void> {
    listController?.abort();
    const controller = createAbort();
    listController = controller;
    const epoch = ++listEpoch;
    const filter = state.filter;
    set({ status: state.items.length > 0 && state.status === "ready" ? "ready" : "loading", error: null });
    try {
      const page = await api.list(buildMediaLibraryQuery({ filter, limit }), controller.signal);
      if (epoch !== listEpoch || disposed) return;
      set({ items: page.items, nextCursor: page.nextCursor ?? null, total: page.total, status: "ready", error: null, loadingMore: false });
    } catch (err) {
      if (epoch !== listEpoch || disposed || isAbort(err)) return;
      set({ status: "error", error: errorMessage(err, "Could not load the library.") });
    }
  }

  function updateItem(id: string, patch: Partial<MediaLibraryItem> | null): void {
    if (patch === null) {
      const before = state.items.length;
      const items = state.items.filter((item) => item.id !== id);
      set({ items, total: Math.max(0, state.total - (before - items.length)) });
      return;
    }
    set({ items: state.items.map((item) => (item.id === id ? { ...item, ...patch } : item)) });
  }

  /** `reuseId` keeps a retried job's idempotency key, so a request that did finish on the host is not run (or billed) again. */
  function startJob(request: MediaStudioGenerateRequest, reuseId?: string): string {
    const id = reuseId ?? newRequestId();
    const controller = createAbort();
    controllers.set(id, controller);
    const args = { ...request.args, clientRequestId: id } as MediaStudioGenerateRequest["args"];
    const sent = { operation: request.operation, args } as MediaStudioGenerateRequest;
    const job: MediaPendingJob = {
      id,
      kind: request.operation === "generate_video" ? "video" : "image",
      request,
      prompt: request.args.prompt,
      aspectRatio: request.args.aspectRatio ?? null,
      startedAtMs: now(),
      status: "running",
      error: null,
    };
    set({ pending: [job, ...state.pending] });
    void api.generate(sent, controller.signal).then(
      async (result) => {
        controllers.delete(id);
        if (disposed || controller.signal.aborted) return;
        set({ pending: state.pending.filter((p) => p.id !== id), lastCreatedId: result.libraryItemId ?? state.lastCreatedId });
        await loadFirst();
      },
      (err: unknown) => {
        controllers.delete(id);
        if (disposed || controller.signal.aborted || isAbort(err)) return;
        set({
          pending: state.pending.map((p) =>
            p.id === id ? { ...p, status: "failed" as const, error: errorMessage(err, "Generation failed.") } : p,
          ),
        });
      },
    );
    return id;
  }

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    setFilter(filter) {
      if (filter === state.filter && state.status !== "idle") return;
      set({ filter, items: state.items.filter((item) => mediaItemMatchesFilter(item, filter)), nextCursor: null, status: "loading" });
      void loadFirst();
    },
    refresh: () => loadFirst(),
    async loadMore() {
      if (!state.nextCursor || state.loadingMore || state.status !== "ready") return;
      const epoch = listEpoch;
      const filter = state.filter;
      set({ loadingMore: true });
      try {
        const page = await api.list(buildMediaLibraryQuery({ filter, cursor: state.nextCursor, limit: pageSize }));
        if (epoch !== listEpoch || disposed) return;
        set({ items: mergeMediaLibraryItems(state.items, page.items), nextCursor: page.nextCursor ?? null, total: page.total, loadingMore: false });
      } catch (err) {
        if (epoch !== listEpoch || disposed) return;
        set({ loadingMore: false, error: errorMessage(err, "Could not load more.") });
      }
    },
    refreshIfStale(nowMs = now()) {
      if (state.status === "ready" && mediaLibraryUrlsStale(state.items, nowMs)) {
        void loadFirst(Math.min(100, Math.max(pageSize, state.items.length)));
      }
    },
    async setSaved(id, saved) {
      const before = state.items.find((item) => item.id === id);
      if (!before) return;
      if (state.filter === "saved" && !saved) updateItem(id, null);
      else updateItem(id, { saved });
      try {
        const fresh = await api.update(id, { saved });
        if (disposed) return;
        if (mediaItemMatchesFilter(fresh, state.filter) && state.items.some((item) => item.id === id)) updateItem(id, fresh);
      } catch (err) {
        if (disposed) return;
        const wasRemoved = !state.items.some((item) => item.id === id);
        set({
          items: mergeMediaLibraryItems(state.items.filter((item) => item.id !== id), [before]),
          total: wasRemoved ? state.total + 1 : state.total,
          error: errorMessage(err, "Could not update the item."),
        });
      }
    },
    async remove(id) {
      const before = state.items.find((item) => item.id === id);
      updateItem(id, null);
      try {
        await api.remove(id);
      } catch (err) {
        if (disposed || !before) return;
        set({ items: mergeMediaLibraryItems(state.items, [before]), total: state.total + 1, error: errorMessage(err, "Could not delete the item.") });
      }
    },
    generate(request, count = 1) {
      const n = request.operation === "generate_video" ? 1 : Math.max(1, Math.min(MAX_PARALLEL, Math.floor(count)));
      const ids: string[] = [];
      for (let i = 0; i < n; i += 1) ids.push(startJob(request));
      return ids;
    },
    cancel(jobId) {
      controllers.get(jobId)?.abort();
      controllers.delete(jobId);
      set({ pending: state.pending.filter((p) => p.id !== jobId) });
    },
    dismiss(jobId) {
      set({ pending: state.pending.filter((p) => p.id !== jobId) });
    },
    retry(jobId) {
      const job = state.pending.find((p) => p.id === jobId && p.status === "failed");
      if (!job) return null;
      set({ pending: state.pending.filter((p) => p.id !== jobId) });
      return startJob(job.request, job.id);
    },
    dispose() {
      disposed = true;
      listController?.abort();
      for (const controller of controllers.values()) controller.abort();
      controllers.clear();
    },
  };
}
