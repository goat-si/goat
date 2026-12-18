import {
  legacyThreadPullRequestKey,
  threadPullRequestKeyOf,
} from "@goat2/client-runtime/thread-pull-requests";
import {
  composerPullRequestRepository,
  composerPullRequestsFromLinks,
  filterComposerPullRequestMatches,
  withLinkedComposerPullRequestsFirst,
} from "@goat2/client/composer-pull-request-matches";
import { resolveFilesystemReadAccess } from "@goat2/client-runtime/state/filesystem";
import { environmentSession } from "./session";
import { useEnvironmentPresentation } from "./presentation";
import type { VcsRefTarget } from "@goat2/client-runtime/state/vcs";
import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  ProjectId,
  ThreadPullRequestLink,
  VcsListRefsInput,
  VcsListRefsResult,
  VcsRef,
} from "@goat2/contracts";
import {
  createThreadSearchResultsAtomFamily,
  makeThreadSearchKey,
  visibleThreadSearch,
  type EnvironmentThreadSearchMatch,
  type SettledThreadSearch,
  type ThreadSearchResultsState,
  type ThreadSearchScope,
} from "@goat2/client-runtime/state/thread-search";
import { THREAD_SEARCH_QUERY_MAX_LENGTH } from "@goat2/contracts";
import { messageSearchTokens } from "@goat2/shared/paletteSearch";
import { useAtomValue } from "@effect/atom-react";
import * as Cause from "effect/Cause";
import { turnItemDetailRevision } from "@goat2/client-runtime/work-log/item-detail";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { useEffect, useMemo, useState } from "react";

import { appAtomRegistry } from "./atom-registry";
import { orchestrationEnvironment } from "./orchestration";
import { olderSettledThreads, threadFamilies } from "./threads";
import { projectEnvironment } from "./projects";
import { useEnvironmentQuery } from "./query";
import { vcsEnvironment } from "./vcs";
import { composerPullRequests } from "./pull-requests";
import {
  buildCheckpointDiffTargets,
  normalizeComposerPathSearchQuery,
  type CheckpointDiffTarget,
} from "./queryTargets";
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
  applyRustShellMachineCountsToSummaries,
  buildRustThreadListFilter,
  mapRustSummaryToMachineCounts,
  parseRustShellScopedMachineId,
  queryRustShellThreadPage,
  resolveRustCardShellKey,
  resolveRustProjectFilter,
  resolveRustShellMachineId,
  resolveUiMachineKeyFromRustMachineId,
  summarizeRustShellMachines,
  type RustShellMachineCountsSummary,
  type RustShellProjectScopeRef,
  type RustThreadListQueryPage,
} from "./rustShellQueries";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";

export {
  EMPTY_RUST_MACHINE_COUNTS,
  applyRustShellMachineCountsToSummaries,
  buildRustThreadListFilter,
  mapRustSummaryToMachineCounts,
  parseRustShellScopedMachineId,
  queryRustShellThreadPage,
  resolveRustCardShellKey,
  resolveRustProjectFilter,
  resolveRustShellMachineId,
  resolveUiMachineKeyFromRustMachineId,
  summarizeRustShellMachines,
  type RustShellMachineCountsSummary,
  type RustShellProjectScopeRef,
  type RustThreadListQueryPage,
};

const COMPOSER_PATH_SEARCH_DEBOUNCE_MS = 200;
const COMPOSER_PATH_SEARCH_LIMIT = 20;
const THREAD_SEARCH_DEBOUNCE_MS = 120;
const VCS_REF_LIST_LIMIT = 100;
const EMPTY_REFS: ReadonlyArray<VcsRef> = [];
const INITIAL_BRANCH_CURSORS = [undefined] as const;
const EMPTY_THREAD_SEARCH_MATCHES: ReadonlyArray<EnvironmentThreadSearchMatch> = Object.freeze([]);
const EMPTY_THREAD_SEARCH_ATOM = Atom.make<ThreadSearchResultsState>({
  matches: EMPTY_THREAD_SEARCH_MATCHES,
  isLoading: false,
  failed: false,
  rows: [],
}).pipe(Atom.withLabel("mobile:thread-search:empty"));

const olderSettledBeforeAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => get(olderSettledThreads.olderSettledAtom(environmentId))?.before ?? null).pipe(
    Atom.withLabel(`mobile:older-settled-before:${environmentId}`),
  ),
);
// Whether any of these environments leaves older settled threads out, so short queries matter.
const anyOlderSettledAtom = Atom.family((environmentIdsKey: string) =>
  Atom.make((get) =>
    (JSON.parse(environmentIdsKey) as ReadonlyArray<EnvironmentId>).some(
      (environmentId) => get(olderSettledBeforeAtom(environmentId)) !== null,
    ),
  ).pipe(Atom.withLabel(`mobile:any-older-settled:${environmentIdsKey}`)),
);
const threadSearch = createThreadSearchResultsAtomFamily({
  getSearchAtom: (environmentId, input) =>
    input.olderSettledBefore === undefined
      ? orchestrationEnvironment.threadSearch({ environmentId, input })
      : olderSettledThreads.searchAtom(environmentId, input),
  olderSettledBefore: olderSettledBeforeAtom,
  labelPrefix: "mobile:thread-search",
});

export interface ComposerPathSearchTarget {
  readonly environmentId: EnvironmentId | null;
  readonly cwd: string | null;
  readonly query: string | null;
  readonly threadId?: string | null;
}

export function useDebouncedValue<A>(value: A, delayMs: number): A {
  const [debounced, setDebounced] = useState(value);

  useEffect(() => {
    const timer = setTimeout(() => {
      setDebounced(value);
    }, delayMs);
    return () => {
      clearTimeout(timer);
    };
  }, [delayMs, value]);

  return debounced;
}

export function useComposerPullRequestSearch(input: {
  environmentId: EnvironmentId | null;
  projectId: ProjectId | null;
  threadId?: string | null;
  repository: string | null;
  /** The upstream a fork's identity selects, which servers listed before forks listed their own. */
  selectedRepository?: string | null;
  threadPullRequests?: ReadonlyArray<ThreadPullRequestLink> | undefined;
  query: string | null;
}) {
  const query = useDebouncedValue(input.query, 180);
  const linked =
    input.projectId === null
      ? []
      : composerPullRequestsFromLinks(input.threadPullRequests ?? [], input.projectId);
  const ready =
    query === input.query &&
    query !== null &&
    input.environmentId !== null &&
    input.projectId !== null &&
    input.repository !== null;
  const numeric = query !== null && /^\d*$/.test(query);
  const list = useEnvironmentQuery(
    ready
      ? composerPullRequests.list({
          environmentId: input.environmentId!,
          input: {
            projectId: input.projectId!,
            ...(input.threadId?.startsWith("goat2-remote:") ? { threadId: input.threadId } : {}),
            state: "all",
            limit: 200,
            ...(!numeric && query ? { query } : {}),
          },
        })
      : null,
  );
  const repository = composerPullRequestRepository({
    own: input.repository,
    selected: input.selectedRepository ?? null,
    projectId: input.projectId,
    listed: list.data?.entries ?? [],
  });
  const number = numeric && query ? Number(query) : null;
  const hasExact = list.data?.entries.some(
    (entry) =>
      entry.number === number && entry.repository.toLowerCase() === repository?.toLowerCase(),
  );
  const exact = useEnvironmentQuery(
    ready && number !== null && Number.isSafeInteger(number) && number > 0 && !hasExact
      ? composerPullRequests.detail({
          environmentId: input.environmentId!,
          input: { projectId: input.projectId!, repository: repository!, number, ...(input.threadId?.startsWith("goat2-remote:") ? { threadId: input.threadId } : {}) },
        })
      : null,
  );
  // Only the host: the URL's full repository path would not match the project's selector.
  const exactEntry = exact.data
    ? { ...exact.data, host: legacyThreadPullRequestKey(exact.data).host }
    : null;
  const entries = (() => {
    if (input.query === null || input.projectId === null || repository === null) return [];
    if (/^\d*$/.test(input.query)) {
      return filterComposerPullRequestMatches({
        keyOf: threadPullRequestKeyOf,
        entries: ready ? [...(exactEntry ? [exactEntry] : []), ...(list.data?.entries ?? [])] : [],
        linked,
        projectId: input.projectId,
        repository,
        query: input.query,
        limit: 20,
      });
    }
    if (!ready)
      return withLinkedComposerPullRequestsFirst({
        keyOf: threadPullRequestKeyOf,
        matches: [],
        linked,
        query: input.query,
        limit: 20,
      });
    const words = (query ?? "").toLowerCase().split(/\s+/).filter(Boolean);
    const found = [...(exactEntry ? [exactEntry] : []), ...(list.data?.entries ?? [])].filter(
      (entry) =>
        entry.projectId === input.projectId &&
        entry.repository.toLowerCase() === repository?.toLowerCase() &&
        words.every((word) =>
          `${entry.title} ${entry.headBranch} ${entry.baseBranch}`.toLowerCase().includes(word),
        ),
    );
    const unique = new Map<string, (typeof found)[number]>();
    for (const entry of found) {
      const key = threadPullRequestKeyOf(entry);
      if (!unique.has(key)) unique.set(key, entry);
    }
    return withLinkedComposerPullRequestsFirst({
      keyOf: threadPullRequestKeyOf,
      matches: [...unique.values()].sort((left, right) =>
        right.updatedAt.localeCompare(left.updatedAt),
      ),
      linked,
      query: query ?? "",
      limit: 20,
    });
  })();
  const exactIsNotFound =
    typeof exact.cause === "object" &&
    exact.cause !== null &&
    "_tag" in exact.cause &&
    exact.cause._tag === "PullRequestOperationError" &&
    "reason" in exact.cause &&
    exact.cause.reason === "not-found";
  const exactError = exactIsNotFound ? null : exact.error;
  const noRepository =
    list.isSuccess &&
    list.data !== null &&
    list.data.entries.length === 0 &&
    list.data.providers.length === 0 &&
    list.data.errors.length === 0;
  return {
    repository,
    entries,
    isPending: input.query !== null && (query !== input.query || list.isPending || exact.isPending),
    error: list.error ?? list.data?.errors[0]?.message ?? exactError,
    noRepository,
  };
}

/**
 * Server matches for a thread search: message hits, and on environments that leave older settled
 * threads out of the shell, the rows of the best older matches, mounted into the thread list while
 * they show so the caller's own ranking finds them.
 */
export function useThreadSearch(
  environmentIds: ReadonlyArray<EnvironmentId>,
  query: string,
  scope: ThreadSearchScope = {},
): {
  readonly matches: ReadonlyArray<EnvironmentThreadSearchMatch>;
  /** The query `matches` are for, which lags the typed one while a search runs. */
  readonly query: string;
  readonly isPending: boolean;
  /** No environment could run the search for the current query, so an empty result is not "no matches". */
  readonly failed: boolean;
} {
  // A pasted wall of text searches by its start rather than failing the request.
  const normalizedQuery = query.trim().slice(0, THREAD_SEARCH_QUERY_MAX_LENGTH).trim();
  const debouncedQuery = useDebouncedValue(normalizedQuery, THREAD_SEARCH_DEBOUNCE_MS);
  const anyOlderSettled = useAtomValue(anyOlderSettledAtom(JSON.stringify(environmentIds)));
  // Messages need a word of three or more letters; older settled titles match from two.
  const canSearch =
    environmentIds.length > 0 &&
    ((scope.titlesOnly !== true && messageSearchTokens(normalizedQuery).long.length > 0) ||
      (anyOlderSettled && normalizedQuery.length >= 2));
  const settledQuery = canSearch && normalizedQuery === debouncedQuery ? debouncedQuery : null;
  const searchKeyOf = (searchQuery: string) =>
    makeThreadSearchKey(environmentIds, searchQuery, scope);
  const searchKey = settledQuery === null ? null : searchKeyOf(settledQuery);
  const result = useAtomValue(
    searchKey === null ? EMPTY_THREAD_SEARCH_ATOM : threadSearch.results(searchKey),
  );
  const isPending = canSearch && (normalizedQuery !== debouncedQuery || result.isLoading);
  const failed = settledQuery !== null && !result.isLoading && result.failed;
  // What fast environments returned shows without waiting for a slow one;
  // callers keep shown rows in place with `nextShownOrder`.
  const ready =
    settledQuery !== null &&
    (!result.isLoading || result.matches.length > 0 || result.rows.length > 0)
      ? { query: settledQuery, matches: result.matches }
      : null;
  // Kept from earlier renders: React's pattern for information from previous renders.
  const [previous, setPrevious] = useState<SettledThreadSearch | null>(null);
  if (ready !== null && previous?.matches !== ready.matches) setPrevious(ready);
  const visible = canSearch
    ? visibleThreadSearch(normalizedQuery, ready, previous)
    : { query: "", matches: EMPTY_THREAD_SEARCH_MATCHES };
  // The shown results' rows stay mounted until newer results replace them.
  const shownKey = visible.query === "" ? null : searchKeyOf(visible.query);
  useEffect(() => {
    if (shownKey === null) return;
    const environments = (JSON.parse(shownKey) as [ReadonlyArray<EnvironmentId>])[0];
    const releases = environments.map((environmentId) =>
      threadFamilies.mountRows(
        appAtomRegistry,
        environmentId,
        `search:${shownKey}`,
        threadSearch.rows(shownKey, environmentId),
      ),
    );
    return () => {
      for (const release of releases) release();
    };
  }, [shownKey]);
  return {
    matches: visible.matches,
    query: visible.query,
    isPending,
    failed,
  };
}

export function useBranches(input: {
  readonly environmentId: EnvironmentId | null;
  readonly cwd: string | null;
  readonly query?: string | null;
  readonly threadId?: string | null;
  /** A fleet machine's project reached through environmentId's host (New Thread on that machine). */
  readonly machine?: BranchMachineRef | null;
}) {
  const query = input.query?.trim() ?? "";
  return useEnvironmentQuery(
    input.environmentId !== null && input.cwd !== null
      ? vcsEnvironment.listRefs({
          environmentId: input.environmentId,
          input: {
            cwd: input.cwd,
            ...(input.threadId?.startsWith("goat2-remote:") ? { threadId: input.threadId } : {}),
            ...(input.machine ? { machine: input.machine } : {}),
            ...(query.length > 0 ? { query } : {}),
            limit: VCS_REF_LIST_LIMIT,
          },
        })
      : null,
  );
}

/** The machine a ref listing runs on when it is not the environment's own (list_refs machine). */
export interface BranchMachineRef {
  readonly nodeId: string;
  readonly name: string;
}

export function usePaginatedBranches(
  target: VcsRefTarget & {
    readonly threadId?: string | null;
    readonly refKind?: VcsListRefsInput["refKind"];
    readonly machine?: BranchMachineRef | null;
  },
) {
  const query = target.query?.trim() ?? "";
  const { refKind } = target;
  const machineNodeId = target.machine?.nodeId ?? null;
  const machineName = target.machine?.name ?? null;
  const targetKey =
    target.environmentId !== null && target.cwd !== null
      ? JSON.stringify([target.environmentId, target.cwd, target.threadId, query, refKind, machineNodeId])
      : null;
  const [pagination, setPagination] = useState<{
    readonly targetKey: string | null;
    readonly cursors: ReadonlyArray<number | undefined>;
  }>({
    targetKey,
    cursors: INITIAL_BRANCH_CURSORS,
  });
  const cursors = pagination.targetKey === targetKey ? pagination.cursors : INITIAL_BRANCH_CURSORS;
  const pageAtoms = useMemo(
    () =>
      target.environmentId !== null && target.cwd !== null
        ? cursors.map((cursor) =>
            vcsEnvironment.listRefs({
              environmentId: target.environmentId!,
              input: {
                cwd: target.cwd!,
                ...(target.threadId?.startsWith("goat2-remote:") ? { threadId: target.threadId } : {}),
                ...(machineNodeId !== null
                  ? { machine: { nodeId: machineNodeId, name: machineName ?? machineNodeId } }
                  : {}),
                ...(query.length > 0 ? { query } : {}),
                ...(cursor === undefined ? {} : { cursor }),
                ...(refKind === undefined ? {} : { refKind }),
                limit: VCS_REF_LIST_LIMIT,
              },
            }),
          )
        : [],
    [target.environmentId, target.cwd, target.threadId, query, refKind, cursors, machineNodeId, machineName],
  );
  const pagesAtom = useMemo(
    () =>
      Atom.make((get) => pageAtoms.map((atom) => get(atom))).pipe(
        Atom.withLabel(`mobile:vcs-ref-pages:${targetKey ?? "empty"}`),
      ),
    [pageAtoms, targetKey],
  );
  const results = useAtomValue(pagesAtom);
  const values = results.flatMap((result) => {
    const value = Option.getOrNull(AsyncResult.value(result));
    return value === null ? [] : [value];
  });
  const refs = new Map<string, VcsRef>();
  for (const value of values) {
    for (const ref of value.refs) {
      refs.set(ref.name, ref);
    }
  }
  const first = values[0] ?? null;
  const last = values.at(-1) ?? null;
  const data: VcsListRefsResult | null =
    first === null || last === null
      ? null
      : {
          refs: [...refs.values()],
          isRepo: first.isRepo,
          hasPrimaryRemote: first.hasPrimaryRemote,
          nextCursor: last.nextCursor,
          totalCount: Math.max(...values.map((value) => value.totalCount)),
        };
  const lastResult = results.at(-1);
  const isFetchingNextPage =
    results.length > 1 &&
    lastResult?.waiting === true &&
    Option.isNone(AsyncResult.value(lastResult));
  const failed = results.find((result) => result._tag === "Failure");
  const error =
    failed?._tag === "Failure"
      ? (() => {
          const cause = Cause.squash(failed.cause);
          return cause instanceof Error && cause.message.trim().length > 0
            ? cause.message
            : "Failed to load refs.";
        })()
      : null;
  const refresh = () => {
    const firstPage = pageAtoms[0];
    setPagination({ targetKey, cursors: INITIAL_BRANCH_CURSORS });
    if (firstPage !== undefined) {
      appAtomRegistry.refresh(firstPage);
    }
  };
  const loadNext = () => {
    if (targetKey === null || data?.nextCursor === null || data?.nextCursor === undefined) {
      return;
    }
    setPagination((current) => {
      const currentCursors =
        current.targetKey === targetKey ? current.cursors : INITIAL_BRANCH_CURSORS;
      return currentCursors.includes(data.nextCursor!)
        ? { targetKey, cursors: currentCursors }
        : { targetKey, cursors: [...currentCursors, data.nextCursor!] };
    });
  };

  return {
    data,
    refs: data?.refs ?? EMPTY_REFS,
    error,
    isPending: results.some((result) => result.waiting),
    isFetchingNextPage,
    refresh,
    loadNext,
  };
}

export function useComposerPathSearch(target: ComposerPathSearchTarget) {
  const query = normalizeComposerPathSearchQuery(target.query);
  const normalizedTarget = useMemo(
    () => ({ environmentId: target.environmentId, cwd: target.cwd, threadId: target.threadId, query }),
    [target.environmentId, target.cwd, target.threadId, query],
  );
  const debouncedTarget = useDebouncedValue(normalizedTarget, COMPOSER_PATH_SEARCH_DEBOUNCE_MS);
  const fileAccessSession = useEnvironmentQuery(
    debouncedTarget.environmentId === null
      ? null
      : environmentSession.sessionStateAtom(debouncedTarget.environmentId),
  );
  const fileEnvironment = useEnvironmentPresentation(debouncedTarget.environmentId);
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: fileEnvironment.isReady,
    connection: fileEnvironment.presentation?.connection ?? null,
    session: fileAccessSession.data,
    sessionError: fileAccessSession.error,
  });
  const { canReadFiles } = fileAccess;
  const searchTarget =
    debouncedTarget.environmentId !== null &&
    debouncedTarget.cwd !== null &&
    debouncedTarget.query !== null
      ? {
          environmentId: debouncedTarget.environmentId,
          input: {
            cwd: debouncedTarget.cwd,
            ...(debouncedTarget.threadId?.startsWith("goat2-remote:") ? { threadId: debouncedTarget.threadId } : {}),
            query: debouncedTarget.query.slice(0, 256).replace(/[\uD800-\uDBFF]$/, ""),
            limit: COMPOSER_PATH_SEARCH_LIMIT,
          },
        }
      : null;
  const result = useEnvironmentQuery(
    canReadFiles && searchTarget !== null ? projectEnvironment.searchEntries(searchTarget) : null,
  );
  const hasTarget = searchTarget !== null;
  const isSameCheckout =
    normalizedTarget.environmentId === debouncedTarget.environmentId &&
    normalizedTarget.cwd === debouncedTarget.cwd && normalizedTarget.threadId === debouncedTarget.threadId;

  return {
    // Entries from another checkout must not be offered while the new one is debounced.
    entries: isSameCheckout ? (result.data?.entries ?? []) : [],
    error:
      !hasTarget || fileAccess.isPending
        ? null
        : canReadFiles
          ? result.error
          : (fileAccess.error ?? "This connection cannot search host files."),
    isPending:
      !isSameCheckout ||
      normalizedTarget.query !== debouncedTarget.query ||
      (hasTarget && (fileAccess.isPending || result.isPending)),
    refresh: result.refresh,
  };
}

export function useCheckpointDiff(target: CheckpointDiffTarget) {
  const targets = buildCheckpointDiffTargets(target);
  const fullThread = useEnvironmentQuery(
    targets.fullThread === null
      ? null
      : orchestrationEnvironment.fullThreadDiff(targets.fullThread),
  );
  const turn = useEnvironmentQuery(
    targets.turn === null ? null : orchestrationEnvironment.turnDiff(targets.turn),
  );
  return targets.fullThread === null ? turn : fullThread;
}

export function useTurnItemDetail(
  target: {
    readonly environmentId: EnvironmentId;
    readonly row: OrchestrationV2ProjectedTurnItem;
  } | null,
) {
  return useEnvironmentQuery(
    target === null
      ? null
      : orchestrationEnvironment.turnItem({
          environmentId: target.environmentId,
          input: {
            threadId: target.row.sourceThreadId,
            itemId: target.row.sourceItemId,
            revision: turnItemDetailRevision(target.row.item),
          },
        }),
  );
}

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
 * Cursor-paged card query backed by Rust `goat2-client-cache` indexed SQL + FTS5 when the native
 * shell store is active, subscribing to store activation and committed revisions with explicit
 * loading/error/source tracking and deterministic JS fallback.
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
  const cursorUpdatedAtMs = input.cursor?.updatedAtMs ?? null;
  const cursorThreadId = input.cursor?.threadId ?? null;
  const cursorMachineId = input.cursor?.machineId ?? null;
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
    }),
    [machineId, projectId, parentThreadId, needsYou, running, searchQuery, archived],
  );
  const normalizedCursor = useMemo<RustCardQueryCursor | null>(
    () =>
      cursorUpdatedAtMs !== null && cursorThreadId !== null && cursorMachineId !== null
        ? {
            updatedAtMs: cursorUpdatedAtMs,
            threadId: cursorThreadId,
            machineId: cursorMachineId,
          }
        : null,
    [cursorUpdatedAtMs, cursorThreadId, cursorMachineId],
  );
  const requestKey = JSON.stringify([normalizedFilter, normalizedCursor, limit, storeRevision]);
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
          // Never silently degrade to an O(N) JS full-array scan while the native Rust store is active;
          // JS fallback is strictly reserved for environments without native bindings (`store === null`).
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

  const settled =
    store !== null && state.store === store && state.key === requestKey && state.status !== "idle";
  const useFallback = store === null;
  const fallbackPage = useMemo(
    () =>
      useFallback
        ? queryCardsInMemoryFallback(fallbackCards ?? [], normalizedFilter, normalizedCursor, limit)
        : null,
    [useFallback, fallbackCards, normalizedFilter, normalizedCursor, limit],
  );

  if (store === null) {
    return {
      page: fallbackPage ?? EMPTY_RUST_SHELL_PAGE,
      isPending: false,
      failed: false,
      usedRust: false,
    };
  }
  return {
    page: settled ? state.page : EMPTY_RUST_SHELL_PAGE,
    isPending: !settled,
    failed: settled && state.status === "error",
    usedRust: settled && state.status === "ready",
  };
}

/**
 * Global and per-machine shell card counts backed by Rust `shell_summary` (O(machines) indexed SQL)
 * when available, reactive to store activation and committed deltas, with deterministic JS fallback.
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
          // Never silently degrade to an O(N) JS scan while the native Rust store is active.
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

  const settled =
    store !== null &&
    state.store === store &&
    state.revision === requestRevision &&
    state.status !== "idle";
  const useFallback = store === null;
  const fallbackSummary = useMemo(
    () => (useFallback ? summarizeCardsInMemoryFallback(fallbackCards ?? []) : null),
    [useFallback, fallbackCards],
  );

  if (store === null) {
    return {
      summary: fallbackSummary ?? EMPTY_RUST_SHELL_SUMMARY,
      isPending: false,
      failed: false,
      usedRust: false,
    };
  }
  return {
    summary: settled ? state.summary : EMPTY_RUST_SHELL_SUMMARY,
    isPending: !settled,
    failed: settled && state.status === "error",
    usedRust: settled && state.status === "ready",
  };
}

/**
 * O(machines) per-machine counts backed by Rust `shell_summary` when native bindings are active;
 * returns `EMPTY_RUST_MACHINE_COUNTS` with zero extra work in unit-test environments (`store === null`).
 */
export function useRustShellMachineCounts(enabled = true): RustShellMachineCountsSummary {
  const { store, storeRevision } = useActiveRustShellStoreState();
  const [counts, setCounts] = useState<RustShellMachineCountsSummary>(EMPTY_RUST_MACHINE_COUNTS);

  useEffect(() => {
    if (!enabled || store === null) return;
    let cancelled = false;
    void summarizeRustShellMachines(store)
      .then((next) => {
        if (!cancelled) setCounts(next);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [enabled, store, storeRevision]);

  return store === null || !enabled ? EMPTY_RUST_MACHINE_COUNTS : counts;
}

/**
 * Thread-list query hook powered by Rust `CardIndexes` / `query_cards` + FTS5 when the native
 * shell store is active. Returns `null` when native bindings are absent (unit tests) so callers
 * fall back cleanly without changing unit-test behavior.
 */
export function useRustShellThreadListQuery(input: {
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
  readonly searchQuery: string;
  readonly limit?: number;
  readonly threadByKey: ReadonlyMap<string, EnvironmentThreadShell>;
}): {
  readonly page: RustThreadListQueryPage | null;
  readonly isPending: boolean;
  readonly failed: boolean;
  readonly usedRust: boolean;
} {
  const { store, storeRevision } = useActiveRustShellStoreState();
  const limit = input.limit ?? RUST_SHELL_DEFAULT_PAGE_LIMIT;
  const requestKey =
    store === null
      ? null
      : JSON.stringify([
          input.environmentId,
          input.projectRefs ?? null,
          input.searchQuery.trim(),
          limit,
          storeRevision,
        ]);
  const [state, setState] = useState<{
    readonly key: string | null;
    readonly store: typeof store;
    readonly status: "idle" | "ready" | "error";
    readonly page: RustThreadListQueryPage | null;
  }>({ key: null, store: null, status: "idle", page: null });

  useEffect(() => {
    if (store === null || requestKey === null) return;
    let cancelled = false;
    void queryRustShellThreadPage(store, {
      environmentId: input.environmentId,
      projectRefs: input.projectRefs,
      searchQuery: input.searchQuery,
      limit,
      threadByKey: input.threadByKey,
    })
      .then((page) => {
        if (!cancelled) setState({ key: requestKey, store, status: "ready", page });
      })
      .catch(() => {
        if (!cancelled) setState({ key: requestKey, store, status: "error", page: null });
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- requestKey captures filter/limit/revision structurally
  }, [store, requestKey, input.threadByKey]);

  if (store === null) {
    return { page: null, isPending: false, failed: false, usedRust: false };
  }
  const settled = state.store === store && state.key === requestKey && state.status !== "idle";
  return {
    page: settled ? state.page : null,
    isPending: !settled,
    failed: settled && state.status === "error",
    usedRust: true,
  };
}
