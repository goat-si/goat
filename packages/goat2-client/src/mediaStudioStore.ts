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
import { classifyMediaGenerationError, type MediaGenerationErrorKind } from "./mediaGen.ts";
import { createStaticActionsStore } from "./reactiveStore.ts";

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
  /** Known cause of a failed job (missing key, rate limit, safety, timeout, upstream...), for one plain sentence. */
  readonly errorKind?: MediaGenerationErrorKind | null;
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

export interface MediaStudioActions {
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

export interface MediaStudioStore extends MediaStudioActions {
  getState(): MediaStudioState;
  subscribe(listener: () => void): () => void;
  /** Frozen static action bundle separated from reactive MediaStudioState (H-21). */
  readonly actions: Readonly<MediaStudioActions>;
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
  const controllers = new Map<string, MediaAbortHandle<S>>();
  let listController: MediaAbortHandle<S> | null = null;
  let listEpoch = 0;
  let disposed = false;

  const initialState: MediaStudioState = {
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

  const store = createStaticActionsStore<MediaStudioState, MediaStudioActions>(initialState, ({ get, set: setState }) => {
    function set(patch: Partial<MediaStudioState>): void {
      setState((current) => ({ ...current, ...patch }));
    }

    /** `limit` lets a link refresh reload as many items as are shown (up to one 100-item page). */
    async function loadFirst(limit: number = pageSize): Promise<void> {
      listController?.abort();
      const controller = createAbort();
      listController = controller;
      const epoch = ++listEpoch;
      const cur = get();
      const filter = cur.filter;
      set({ status: cur.items.length > 0 && cur.status === "ready" ? "ready" : "loading", error: null });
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
      const cur = get();
      if (patch === null) {
        const before = cur.items.length;
        const items = cur.items.filter((item) => item.id !== id);
        set({ items, total: Math.max(0, cur.total - (before - items.length)) });
        return;
      }
      set({ items: cur.items.map((item) => (item.id === id ? { ...item, ...patch } : item)) });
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
      set({ pending: [job, ...get().pending] });
      void api.generate(sent, controller.signal).then(
        async (result) => {
          controllers.delete(id);
          if (disposed || controller.signal.aborted) return;
          const cur = get();
          set({ pending: cur.pending.filter((p) => p.id !== id), lastCreatedId: result.libraryItemId ?? cur.lastCreatedId });
          await loadFirst();
        },
        (err: unknown) => {
          controllers.delete(id);
          if (disposed || controller.signal.aborted || isAbort(err)) return;
          set({
            pending: get().pending.map((p) =>
              p.id === id ? { ...p, status: "failed" as const, error: errorMessage(err, "Generation failed."), errorKind: classifyMediaGenerationError(err) } : p,
            ),
          });
        },
      );
      return id;
    }

    return {
      setFilter(filter) {
        const cur = get();
        if (filter === cur.filter && cur.status !== "idle") return;
        set({ filter, items: cur.items.filter((item) => mediaItemMatchesFilter(item, filter)), nextCursor: null, status: "loading" });
        void loadFirst();
      },
      refresh: () => loadFirst(),
      async loadMore() {
        const cur = get();
        if (!cur.nextCursor || cur.loadingMore || cur.status !== "ready") return;
        const epoch = listEpoch;
        const filter = cur.filter;
        const cursor = cur.nextCursor;
        set({ loadingMore: true });
        try {
          const page = await api.list(buildMediaLibraryQuery({ filter, cursor, limit: pageSize }));
          if (epoch !== listEpoch || disposed) return;
          set({ items: mergeMediaLibraryItems(get().items, page.items), nextCursor: page.nextCursor ?? null, total: page.total, loadingMore: false });
        } catch (err) {
          if (epoch !== listEpoch || disposed) return;
          set({ loadingMore: false, error: errorMessage(err, "Could not load more.") });
        }
      },
      refreshIfStale(nowMs = now()) {
        const cur = get();
        if (cur.status === "ready" && mediaLibraryUrlsStale(cur.items, nowMs)) {
          void loadFirst(Math.min(100, Math.max(pageSize, cur.items.length)));
        }
      },
      async setSaved(id, saved) {
        const cur = get();
        const before = cur.items.find((item) => item.id === id);
        if (!before) return;
        if (cur.filter === "saved" && !saved) updateItem(id, null);
        else updateItem(id, { saved });
        try {
          const fresh = await api.update(id, { saved });
          if (disposed) return;
          const after = get();
          if (mediaItemMatchesFilter(fresh, after.filter) && after.items.some((item) => item.id === id)) updateItem(id, fresh);
        } catch (err) {
          if (disposed) return;
          const after = get();
          const wasRemoved = !after.items.some((item) => item.id === id);
          set({
            items: mergeMediaLibraryItems(after.items.filter((item) => item.id !== id), [before]),
            total: wasRemoved ? after.total + 1 : after.total,
            error: errorMessage(err, "Could not update the item."),
          });
        }
      },
      async remove(id) {
        const before = get().items.find((item) => item.id === id);
        updateItem(id, null);
        try {
          await api.remove(id);
        } catch (err) {
          if (disposed || !before) return;
          const after = get();
          set({ items: mergeMediaLibraryItems(after.items, [before]), total: after.total + 1, error: errorMessage(err, "Could not delete the item.") });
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
        set({ pending: get().pending.filter((p) => p.id !== jobId) });
      },
      dismiss(jobId) {
        set({ pending: get().pending.filter((p) => p.id !== jobId) });
      },
      retry(jobId) {
        const cur = get();
        const job = cur.pending.find((p) => p.id === jobId && p.status === "failed");
        if (!job) return null;
        set({ pending: cur.pending.filter((p) => p.id !== jobId) });
        return startJob(job.request, job.id);
      },
      dispose() {
        disposed = true;
        listController?.abort();
        for (const controller of controllers.values()) controller.abort();
        controllers.clear();
      },
    };
  });

  return {
    getState: store.getSnapshot,
    subscribe: store.subscribe,
    actions: store.actions,
    ...store.actions,
  };
}
