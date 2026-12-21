/**
 * Lightweight React hooks for Rust `CardIndexes` / `goat2-client-cache` paged queries and
 * O(machines) summaries.
 *
 * Kept intentionally free of React Native, Effect runtime, and broad `state/queries` imports so
 * isolated UI hook suites (`useThreadListV2.test.tsx`, `useFleetMachines.test.ts`) collect cleanly
 * without pulling RN Flow sources into Node/Vite+.
 */

import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId } from "@goat2/contracts";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  RUST_SHELL_DEFAULT_PAGE_LIMIT,
  getActiveRustShellStore,
  queryCardsInMemoryFallback,
  subscribeActiveRustShellStore,
  summarizeCardsInMemoryFallback,
  type RustCardQueryCursor,
  type RustCardQueryFilter,
  type RustShellCardRecord,
  type RustShellCardsPage,
  type RustShellSummary,
} from "../persistence/rustShellStore";
import {
  EMPTY_RUST_MACHINE_COUNTS,
  EMPTY_RUST_THREAD_LIST_PAGE,
  queryRustLauncherChildrenPage,
  queryRustShellThreadPage,
  resolveRustCardShellKey,
  summarizeRustShellMachines,
  syncLiveShellThreadsToRustIndex,
  type RustShellMachineCountsSummary,
  type RustShellProjectScopeRef,
  type RustThreadListQueryPage,
} from "./rustShellQueries";

const EMPTY_RUST_SHELL_PAGE: RustShellCardsPage = Object.freeze({
  cards: Object.freeze([]),
  nextCursor: null,
  hasMore: false,
});

const EMPTY_RUST_SHELL_SUMMARY: RustShellSummary = Object.freeze({
  totalCards: 0,
  archivedCards: 0,
  totalRunning: 0,
  totalNeedsYou: 0,
  machines: Object.freeze([]),
});

const NOOP_LOAD_MORE = () => undefined;

function useActiveRustShellStoreState() {
  const [store, setStore] = useState(() => getActiveRustShellStore());
  const [storeRevision, setStoreRevision] = useState(() => store?.getRevision() ?? 0);

  useEffect(() => {
    const syncStore = () => {
      const current = getActiveRustShellStore();
      setStore(current);
      setStoreRevision(current?.getRevision() ?? 0);
    };
    syncStore();
    return subscribeActiveRustShellStore(syncStore);
  }, []);

  useEffect(() => {
    if (store === null) return;
    setStoreRevision(store.getRevision());
    return store.subscribe(() => {
      setStoreRevision(store.getRevision());
    });
  }, [store]);

  return { store, storeRevision };
}

/**
 * Cursor-paged card query backed by Rust `goat2-client-cache` indexed SQL + FTS5 when native
 * bindings are active; deterministic JS fallback runs ONLY when native bindings are absent (`store === null`).
 */
export function useRustShellCardQuery(input: {
  readonly filter: RustCardQueryFilter;
  readonly cursor?: RustCardQueryCursor | null;
  readonly limit?: number;
  readonly fallbackCards?: ReadonlyArray<RustShellCardRecord>;
}): {
  readonly page: RustShellCardsPage;
  readonly isPending: boolean;
  readonly failed: boolean;
  readonly usedRust: boolean;
} {
  const machineId = input.filter.machineId ?? null;
  const projectId = input.filter.projectId ?? null;
  const parentThreadId = input.filter.parentThreadId ?? null;
  const needsYou = input.filter.needsYou ?? null;
  const running = input.filter.running ?? null;
  const searchQuery = input.filter.searchQuery ?? null;
  const archived = input.filter.archived ?? null;
  const rootOnly = input.filter.rootOnly ?? null;
  const priorityOnly = input.filter.priorityOnly ?? null;
  const launcherKey = input.filter.launcherKey ?? null;
  const cursorUpdatedAtMs = input.cursor?.updatedAtMs ?? null;
  const cursorThreadId = input.cursor?.threadId ?? null;
  const cursorMachineId = input.cursor?.machineId ?? null;
  const cursorSortRank = input.cursor?.sortRank ?? null;
  const limit = input.limit ?? RUST_SHELL_DEFAULT_PAGE_LIMIT;
  const fallbackCards = input.fallbackCards;
  const { store, storeRevision } = useActiveRustShellStoreState();

  const normalizedFilter = useMemo<RustCardQueryFilter>(
    () => ({
      machineId,
      projectId,
      parentThreadId,
      needsYou,
      running,
      searchQuery,
      archived,
      ...(rootOnly !== null ? { rootOnly } : {}),
      ...(priorityOnly !== null ? { priorityOnly } : {}),
      ...(launcherKey !== null ? { launcherKey } : {}),
    }),
    [
      machineId,
      projectId,
      parentThreadId,
      needsYou,
      running,
      searchQuery,
      archived,
      rootOnly,
      priorityOnly,
      launcherKey,
    ],
  );
  const normalizedCursor = useMemo<RustCardQueryCursor | null>(
    () =>
      cursorUpdatedAtMs !== null && cursorThreadId !== null && cursorMachineId !== null
        ? {
            updatedAtMs: cursorUpdatedAtMs,
            threadId: cursorThreadId,
            machineId: cursorMachineId,
            ...(cursorSortRank !== null ? { sortRank: cursorSortRank } : {}),
          }
        : null,
    [cursorUpdatedAtMs, cursorThreadId, cursorMachineId, cursorSortRank],
  );
  const requestKey = JSON.stringify([normalizedFilter, normalizedCursor, limit, storeRevision]);
  const fallbackPage = useMemo(
    () =>
      store !== null
        ? null
        : queryCardsInMemoryFallback(fallbackCards ?? [], normalizedFilter, normalizedCursor, limit),
    [store, fallbackCards, normalizedFilter, normalizedCursor, limit],
  );
  const [state, setState] = useState<{
    readonly key: string | null;
    readonly store: typeof store;
    readonly status: "idle" | "ready" | "error";
    readonly page: RustShellCardsPage;
  }>(() => ({
    key: null,
    store,
    status: "idle",
    page: EMPTY_RUST_SHELL_PAGE,
  }));

  useEffect(() => {
    if (store === null) return;
    let cancelled = false;
    void store.query
      .queryCards(normalizedFilter, normalizedCursor, limit)
      .then((page) => {
        if (!cancelled) {
          setState({ key: requestKey, store, status: "ready", page });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setState({
            key: requestKey,
            store,
            status: "error",
            page: EMPTY_RUST_SHELL_PAGE,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [store, normalizedFilter, normalizedCursor, limit, requestKey]);

  if (store === null) {
    return {
      page: fallbackPage ?? EMPTY_RUST_SHELL_PAGE,
      isPending: false,
      failed: false,
      usedRust: false,
    };
  }
  const settled = state.store === store && state.key === requestKey && state.status !== "idle";
  return {
    page: settled ? state.page : EMPTY_RUST_SHELL_PAGE,
    isPending: !settled,
    failed: settled && state.status === "error",
    usedRust: true,
  };
}

/**
 * Global and per-machine shell card counts backed by Rust `shell_summary` (O(machines) indexed SQL)
 * when available; JS fallback runs ONLY when native bindings are absent (`store === null`).
 */
export function useRustShellSummary(input?: {
  readonly revision?: number;
  readonly fallbackCards?: ReadonlyArray<RustShellCardRecord>;
}): {
  readonly summary: RustShellSummary;
  readonly isPending: boolean;
  readonly failed: boolean;
  readonly usedRust: boolean;
} {
  const { store, storeRevision } = useActiveRustShellStoreState();
  const requestRevision = `${storeRevision}:${input?.revision ?? 0}`;
  const fallbackCards = input?.fallbackCards;
  const fallbackSummary = useMemo(
    () => (store !== null ? null : summarizeCardsInMemoryFallback(fallbackCards ?? [])),
    [store, fallbackCards],
  );
  const [state, setState] = useState<{
    readonly revision: string | null;
    readonly store: typeof store;
    readonly status: "idle" | "ready" | "error";
    readonly summary: RustShellSummary;
  }>(() => ({
    revision: null,
    store,
    status: "idle",
    summary: EMPTY_RUST_SHELL_SUMMARY,
  }));

  useEffect(() => {
    if (store === null) return;
    let cancelled = false;
    void store.query
      .shellSummary()
      .then((summary) => {
        if (!cancelled) {
          setState({ revision: requestRevision, store, status: "ready", summary });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setState({
            revision: requestRevision,
            store,
            status: "error",
            summary: EMPTY_RUST_SHELL_SUMMARY,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [store, requestRevision]);

  if (store === null) {
    return {
      summary: fallbackSummary ?? EMPTY_RUST_SHELL_SUMMARY,
      isPending: false,
      failed: false,
      usedRust: false,
    };
  }
  const settled =
    state.store === store && state.revision === requestRevision && state.status !== "idle";
  return {
    summary: settled ? state.summary : EMPTY_RUST_SHELL_SUMMARY,
    isPending: !settled,
    failed: settled && state.status === "error",
    usedRust: true,
  };
}

/**
 * O(machines) per-machine counts backed by Rust `shell_summary` when native bindings are active.
 * Resets cleanly to empty on error (never silently retaining stale counts) and returns a constant
 * frozen empty summary with zero extra renders when `store === null` (unit tests).
 */
export function useRustShellMachineCounts(enabled = true): RustShellMachineCountsSummary {
  const { store, storeRevision } = useActiveRustShellStoreState();
  const [state, setState] = useState<{
    readonly store: typeof store;
    readonly revision: number;
    readonly status: "idle" | "ready" | "error";
    readonly counts: RustShellMachineCountsSummary;
  }>({
    store: null,
    revision: -1,
    status: "idle",
    counts: EMPTY_RUST_MACHINE_COUNTS,
  });

  useEffect(() => {
    if (!enabled || store === null) return;
    let cancelled = false;
    void summarizeRustShellMachines(store)
      .then((counts) => {
        if (!cancelled) setState({ store, revision: storeRevision, status: "ready", counts });
      })
      .catch(() => {
        if (!cancelled) {
          setState({
            store,
            revision: storeRevision,
            status: "error",
            counts: EMPTY_RUST_MACHINE_COUNTS,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, store, storeRevision]);

  if (!enabled || store === null) return EMPTY_RUST_MACHINE_COUNTS;
  if (state.store !== store || state.status === "error") return EMPTY_RUST_MACHINE_COUNTS;
  return state.counts;
}

export interface RustExpandedLauncherRequest {
  readonly launcherKey: string;
  readonly limit: number;
}

const EMPTY_EXPANDED_LAUNCHER_CHILDREN: ReadonlyArray<EnvironmentThreadShell> = Object.freeze([]);
const EMPTY_EXPANDED_LAUNCHER_CARDS: ReadonlyArray<RustShellCardRecord> = Object.freeze([]);
const EMPTY_EXPANDED_HAS_MORE: ReadonlyMap<string, boolean> = new Map();
const EMPTY_THREAD_BY_KEY: ReadonlyMap<string, EnvironmentThreadShell> = new Map();

/**
 * Lazily queries children ONLY for currently-expanded launcher groups via SQLite's active-first
 * `launcher_key` index (25 rows per page). Collapsed launchers load ZERO children into JS memory,
 * and streaming `threadByKey` updates resolve synchronously in O(expanded_rows) without re-querying SQLite.
 */
export function useRustShellExpandedLauncherChildren(input: {
  readonly enabled?: boolean;
  readonly expandedRequests: ReadonlyArray<RustExpandedLauncherRequest>;
  readonly threadByKey: ReadonlyMap<string, EnvironmentThreadShell>;
}): {
  readonly children: ReadonlyArray<EnvironmentThreadShell>;
  readonly hasMoreByLauncherKey: ReadonlyMap<string, boolean>;
  readonly isPending: boolean;
} {
  const enabled = input.enabled !== false;
  const { store, storeRevision } = useActiveRustShellStoreState();
  const requestsKey = useMemo(
    () =>
      !enabled || input.expandedRequests.length === 0
        ? ""
        : JSON.stringify(
            [...input.expandedRequests]
              .sort((a, b) => (a.launcherKey < b.launcherKey ? -1 : a.launcherKey > b.launcherKey ? 1 : 0))
              .map((r) => [r.launcherKey, r.limit]),
          ),
    [enabled, input.expandedRequests],
  );
  const normalizedRequests = useMemo<ReadonlyArray<RustExpandedLauncherRequest>>(
    () =>
      requestsKey.length === 0
        ? []
        : (JSON.parse(requestsKey) as ReadonlyArray<readonly [string, number]>).map(
            ([launcherKey, limit]) => ({ launcherKey, limit }),
          ),
    [requestsKey],
  );
  const fullKey =
    store === null || requestsKey.length === 0 ? null : `${requestsKey}|${storeRevision}`;

  const [state, setState] = useState<{
    readonly key: string | null;
    readonly store: typeof store;
    readonly cards: ReadonlyArray<RustShellCardRecord>;
    readonly hasMoreByLauncherKey: ReadonlyMap<string, boolean>;
  }>({
    key: null,
    store: null,
    cards: EMPTY_EXPANDED_LAUNCHER_CARDS,
    hasMoreByLauncherKey: EMPTY_EXPANDED_HAS_MORE,
  });

  useEffect(() => {
    if (store === null || fullKey === null || normalizedRequests.length === 0) return;
    let cancelled = false;
    void Promise.all(
      normalizedRequests.map(async (req) => ({
        launcherKey: req.launcherKey,
        page: await queryRustLauncherChildrenPage(store, {
          launcherKey: req.launcherKey,
          cursor: null,
          limit: req.limit,
          threadByKey: EMPTY_THREAD_BY_KEY,
        }),
      })),
    )
      .then((results) => {
        if (cancelled) return;
        const mergedCards: Array<RustShellCardRecord> = [];
        const seen = new Set<string>();
        const hasMoreByLauncherKey = new Map<string, boolean>();
        for (const { launcherKey, page } of results) {
          hasMoreByLauncherKey.set(launcherKey, page.hasMore);
          for (const card of page.cards) {
            const pk = `${card.machineId}\0${card.threadId}`;
            if (!seen.has(pk)) {
              seen.add(pk);
              mergedCards.push(card);
            }
          }
        }
        setState({ key: fullKey, store, cards: mergedCards, hasMoreByLauncherKey });
      })
      .catch(() => {
        if (!cancelled) {
          setState({
            key: fullKey,
            store,
            cards: EMPTY_EXPANDED_LAUNCHER_CARDS,
            hasMoreByLauncherKey: EMPTY_EXPANDED_HAS_MORE,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [store, fullKey, normalizedRequests]);

  const resolvedChildren = useMemo<ReadonlyArray<EnvironmentThreadShell>>(() => {
    if (
      store === null ||
      normalizedRequests.length === 0 ||
      state.store !== store ||
      state.cards.length === 0
    ) {
      return EMPTY_EXPANDED_LAUNCHER_CHILDREN;
    }
    const merged: Array<EnvironmentThreadShell> = [];
    const seen = new Set<string>();
    for (const card of state.cards) {
      const key = resolveRustCardShellKey(card);
      if (seen.has(key)) continue;
      const shell = input.threadByKey.get(key);
      if (shell !== undefined) {
        seen.add(key);
        merged.push(shell);
      }
    }
    return merged;
  }, [store, normalizedRequests.length, state.store, state.cards, input.threadByKey]);

  if (store === null || normalizedRequests.length === 0) {
    return {
      children: EMPTY_EXPANDED_LAUNCHER_CHILDREN,
      hasMoreByLauncherKey: EMPTY_EXPANDED_HAS_MORE,
      isPending: false,
    };
  }
  const sameStore = state.store === store;
  const settled = sameStore && state.key === fullKey;
  return {
    children: resolvedChildren,
    hasMoreByLauncherKey: sameStore ? state.hasMoreByLauncherKey : EMPTY_EXPANDED_HAS_MORE,
    isPending: !settled,
  };
}

/**
 * Thread-list query hook powered by Rust `CardIndexes` / `query_cards` + FTS5 when native bindings
 * are active:
 * - Incrementally syncs live UI `threads` into Rust independently of 15s baseline throttling.
 * - Retains the last valid matching page while a query refreshes and NEVER falls back to O(N) JS
 *   scans on pending or failed native queries (`usedRust: true` always returns a `RustThreadListQueryPage`).
 * - Supports cursor-driven `loadMore()` continuation across pages.
 * - Returns `page: null, usedRust: false` strictly when native bindings are absent (`store === null`).
 */
export function useRustShellThreadListQuery(input: {
  readonly enabled?: boolean;
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
  readonly searchQuery: string;
  readonly limit?: number;
  readonly liveThreads?: ReadonlyArray<EnvironmentThreadShell>;
  readonly threadByKey: ReadonlyMap<string, EnvironmentThreadShell>;
}): {
  readonly page: RustThreadListQueryPage | null;
  readonly isPending: boolean;
  readonly failed: boolean;
  readonly usedRust: boolean;
  readonly hasMore: boolean;
  readonly loadMore: () => void;
} {
  const enabled = input.enabled !== false;
  const { environmentId, searchQuery, liveThreads, threadByKey } = input;
  const threadByKeyRef = useRef(threadByKey);
  // oxlint-disable-next-line goat/react-effect-budget -- mirrors latest threadByKey into a ref so SQLite page queries do not double-fire before storeRevision commits
  useEffect(() => {
    threadByKeyRef.current = threadByKey;
  }, [threadByKey]);
  const projectRefsKey = JSON.stringify(input.projectRefs ?? null);
  const normalizedProjectRefs = useMemo<ReadonlyArray<RustShellProjectScopeRef> | null>(
    () =>
      projectRefsKey === "null"
        ? null
        : (JSON.parse(projectRefsKey) as ReadonlyArray<RustShellProjectScopeRef>),
    [projectRefsKey],
  );
  const trimmedSearchQuery = searchQuery.trim();
  const { store, storeRevision } = useActiveRustShellStoreState();
  const clearRevision = store?.getClearRevision?.() ?? 0;
  const baseLimit = input.limit ?? RUST_SHELL_DEFAULT_PAGE_LIMIT;
  const scopeKey =
    store === null
      ? null
      : JSON.stringify([environmentId, normalizedProjectRefs, trimmedSearchQuery]);
  const [extraBudget, setExtraBudget] = useState<{ readonly scopeKey: string | null; readonly extra: number }>({
    scopeKey,
    extra: 0,
  });
  const effectiveLimit =
    extraBudget.scopeKey === scopeKey ? baseLimit + extraBudget.extra : baseLimit;
  const requestKey =
    !enabled || store === null || scopeKey === null
      ? null
      : `${scopeKey}|${effectiveLimit}|${storeRevision}`;

  // Keep Rust's indexed view synchronized incrementally with live UI thread shells.
  useEffect(() => {
    if (!enabled || store === null || liveThreads === undefined) return;
    void syncLiveShellThreadsToRustIndex(store, liveThreads).catch(() => undefined);
  }, [enabled, store, liveThreads, clearRevision]);

  const [state, setState] = useState<{
    readonly key: string | null;
    readonly scopeKey: string | null;
    readonly store: typeof store;
    readonly status: "idle" | "ready" | "error";
    readonly page: RustThreadListQueryPage;
  }>({
    key: null,
    scopeKey: null,
    store: null,
    status: "idle",
    page: EMPTY_RUST_THREAD_LIST_PAGE,
  });

  useEffect(() => {
    if (!enabled || store === null || requestKey === null) return;
    let cancelled = false;
    void queryRustShellThreadPage(store, {
      environmentId,
      projectRefs: normalizedProjectRefs,
      searchQuery: trimmedSearchQuery,
      limit: effectiveLimit,
      threadByKey: threadByKeyRef.current,
    })
      .then((page) => {
        if (!cancelled) {
          setState({ key: requestKey, scopeKey, store, status: "ready", page });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setState({
            key: requestKey,
            scopeKey,
            store,
            status: "error",
            page: EMPTY_RUST_THREAD_LIST_PAGE,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [
    enabled,
    store,
    requestKey,
    scopeKey,
    environmentId,
    normalizedProjectRefs,
    trimmedSearchQuery,
    effectiveLimit,
  ]);

  const loadMore = useCallback(() => {
    if (store === null || scopeKey === null) return;
    setExtraBudget((prev) => ({
      scopeKey,
      extra: (prev.scopeKey === scopeKey ? prev.extra : 0) + RUST_SHELL_DEFAULT_PAGE_LIMIT,
    }));
  }, [store, scopeKey]);

  const rawPage =
    store === null
      ? null
      : state.store === store && state.key === requestKey && state.status !== "idle"
        ? state.page
        : state.store === store && state.scopeKey === scopeKey && state.status === "ready"
          ? state.page
          : EMPTY_RUST_THREAD_LIST_PAGE;

  // Re-hydrate the current page's live thread shells synchronously in O(page.cards.length) without
  // re-running SQLite when live thread objects update between store revisions.
  const activePage = useMemo<RustThreadListQueryPage | null>(() => {
    if (rawPage === null || rawPage.cards.length === 0) return rawPage;
    let changed = false;
    const nextThreads: Array<EnvironmentThreadShell> = [];
    const seen = new Set<string>();
    for (const card of rawPage.cards) {
      const key = resolveRustCardShellKey(card);
      if (seen.has(key)) continue;
      const shell = threadByKey.get(key);
      if (shell !== undefined) {
        seen.add(key);
        if (rawPage.pageThreads[nextThreads.length] !== shell) changed = true;
        nextThreads.push(shell);
      }
    }
    if (!changed && nextThreads.length === rawPage.pageThreads.length) return rawPage;
    return { ...rawPage, pageThreads: nextThreads };
  }, [rawPage, threadByKey]);

  if (store === null || activePage === null) {
    return {
      page: null,
      isPending: false,
      failed: false,
      usedRust: false,
      hasMore: false,
      loadMore: NOOP_LOAD_MORE,
    };
  }
  const settled = state.store === store && state.key === requestKey && state.status !== "idle";
  return {
    page: activePage,
    isPending: enabled && !settled,
    failed: settled && state.status === "error",
    usedRust: true,
    hasMore: activePage.hasMore,
    loadMore,
  };
}
