import { useTimelineThreadId } from "../timeline/threadContext.ts";
export { useTimelineThreadId };
// Seam (lane F): replaces v1 apps/web/src/state/queries.ts @916b5cc. v1 queries.ts holds the environment query atoms. Lifted code imports
// this type (copied verbatim) and, since P3-R 2b, useTurnItemDetail for v1's expanded inspector, read through GOAT 2's get_turn_item.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { EnvironmentId, type IsoDateTime, MessageId, type OrchestrationV2GetTurnItemResult, type ProjectEntry, type ProjectEntryKind, ProjectId, ThreadId, type TurnItemId } from "@goat2/contracts";
import {
  visibleThreadSearch,
  type EnvironmentThreadSearchMatch,
  type SettledThreadSearch,
  type ThreadSearchScope,
} from "~/threads/threadSearch.ts";
import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import { messageSearchTokens } from "@goat2/client/runtime/shared/paletteSearch";
import { useEnvironmentQuery } from "./query";
import { turnItemDetailFamily, turnItemDetailKey } from "../timeline/hostItems";
import type { AsyncResult, Atom } from "effect/reactivity";
import type { VcsListRefsInput, VcsListRefsResult, VcsRef } from "@goat2/contracts";
import { useFilesystemReadAccess } from "./filesystem";
import { goat2RefsRevision, listGoat2Refs, subscribeGoat2Refs } from "./vcs";
import { useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { searchWorkspaceEntries } from "../files/hostFiles";
import { InCommandPalette } from "../palette/inCommandPalette";
import { usePalettePort } from "../palette/palettePort";
import {
  clearPaletteSearchStatus,
  publishPaletteSearchStatus,
} from "../palette/paletteSearchStatus";
import {
  resolveHostThreadSearcher,
  usePaletteRemoteThreadSearch,
  type HostThreadSearcher,
  type PaletteThreadSearchProgress,
  type PaletteUnavailableSearchHost,
} from "../palette/search";
import { useWebT, webT } from "../i18n/index.ts";

// Lane F (new-thread brief, BranchToolbar): v1 usePaginatedBranches (queries.ts:202-282) over the host's list_refs
// (vcs.ts listGoat2Refs): pages by cursor of VCS_REF_LIST_LIMIT, merged by name as v1 does, the first page refetched
// when the target or query changes; the same return shape.
const VCS_REF_LIST_LIMIT = 100;
const NO_REFS: ReadonlyArray<VcsRef> = [];
export function usePaginatedBranches(target: { readonly environmentId: EnvironmentId | null; readonly cwd: string | null; readonly query?: string; readonly threadId?: string | null }) {
  const contextThreadId = useTimelineThreadId();
  const effectiveThreadId = target.threadId ?? contextThreadId ?? undefined;
  const query = target.query?.trim() ?? "";
  // The refs revision (vcs.ts) reads again after a reconnect and when the picker opens.
  const revision = useSyncExternalStore(subscribeGoat2Refs, goat2RefsRevision);
  // base: what is listed (folder and query); key: one read of it. A new revision reads the same list again and keeps the
  // refs shown until the answer comes; a new folder or query starts empty.
  const base = target.environmentId !== null && target.cwd !== null ? JSON.stringify([target.environmentId, target.cwd, query, effectiveThreadId ?? null]) : null;
  const key = base === null ? null : base + "#" + revision;
  const [state, setState] = useState<{ key: string | null; base: string | null; pages: ReadonlyArray<VcsListRefsResult>; error: string | null; pending: boolean; nextPending: boolean; generation: number }>({ key: null, base: null, pages: [], error: null, pending: false, nextPending: false, generation: 0 });
  const load = (cursor: number | undefined, generation: number) => {
    if (key === null || target.cwd === null || target.environmentId === null) return;
    const cwd = target.cwd;
    const environmentId = target.environmentId;
    void listGoat2Refs(
      {
        cwd,
        ...(query.length > 0 ? { query } : {}),
        ...(cursor === undefined ? {} : { cursor }),
        ...(effectiveThreadId ? { threadId: effectiveThreadId } : {}),
        limit: VCS_REF_LIST_LIMIT,
      } as VcsListRefsInput & { readonly threadId?: string },
      environmentId,
    )
      .then((page) => setState((s) => (s.key !== key || s.generation !== generation ? s : { ...s, pages: cursor === undefined ? [page] : [...s.pages, page], error: null, pending: false, nextPending: false })))
      .catch((e: unknown) => setState((s) => (s.key !== key || s.generation !== generation ? s : { ...s, error: e instanceof Error && e.message.trim() ? e.message : webT("appError.refsLoadFailed"), pending: false, nextPending: false })));
  };
  useEffect(() => {
    if (key === null) { setState((s) => ({ ...s, key: null, base: null, pages: [], error: null, pending: false })); return; }
    const generation = state.generation + 1;
    setState((s) => ({ key, base, pages: s.base === base ? s.pages : [], error: null, pending: true, nextPending: false, generation }));
    load(undefined, generation);
  }, [key]);
  const pages = state.base === base ? state.pages : [];
  const refs = new Map<string, VcsRef>();
  for (const page of pages) for (const ref of page.refs) refs.set(ref.name, ref);
  const first = pages[0] ?? null;
  const last = pages.at(-1) ?? null;
  const data: VcsListRefsResult | null = first === null || last === null ? null : {
    refs: [...refs.values()], isRepo: first.isRepo, hasPrimaryRemote: first.hasPrimaryRemote, nextCursor: last.nextCursor,
    totalCount: Math.max(...pages.map((p) => p.totalCount)),
  } as VcsListRefsResult;
  return {
    data,
    refs: data?.refs ?? NO_REFS,
    error: state.key === key ? state.error : null,
    isPending: state.key === key && state.pending,
    isFetchingNextPage: state.key === key && state.nextPending,
    refresh: () => {
      if (key === null) return;
      const generation = state.generation + 1;
      setState({ key, base, pages: [], error: null, pending: true, nextPending: false, generation });
      load(undefined, generation);
    },
    loadNext: () => {
      const next = last?.nextCursor;
      // Not while the list is read again: the old list's cursor would append a page of it to the new first page (review
      // P2 on 7fd9577).
      if (key === null || next === null || next === undefined || state.nextPending || state.pending) return;
      setState((s) => ({ ...s, nextPending: true }));
      load(next, state.generation);
    },
  };
}

/** Reads one item's detail from somewhere other than the environment, as the guest page does. */
export type TurnItemDetailSource = (input: {
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly revision: string;
}) => Atom.Atom<AsyncResult.AsyncResult<OrchestrationV2GetTurnItemResult, unknown>>;

/** v1 useTurnItemDetail (state/queries.ts:487-507): a source (guest pages) wins; otherwise GOAT 2's get_turn_item (P3-R 2b).
 * Also P3-D's lifted diffs/DiffPanelTurn.tsx reads an edit's own patch through it. */
export function useTurnItemDetail(
  target: {
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly itemId: TurnItemId;
    readonly revision: string;
  } | null,
  source?: TurnItemDetailSource,
) {
  return useEnvironmentQuery<OrchestrationV2GetTurnItemResult, unknown>(
    target === null
      ? null
      : source
        ? source({ threadId: target.threadId, itemId: target.itemId, revision: target.revision })
        : turnItemDetailFamily(turnItemDetailKey(target.threadId, target.itemId, target.revision)),
  );
}

// Lane P3-F / local parity sweep: the Files tab & file picker path search. Mirrors v1 useProjectPathSearch
// (state/queries.ts:302-354) over GOAT 2's live workspace_search_entries RPC (hostFiles.ts searchWorkspaceEntries):
// debounced (120 ms), cancellation-safe for stale queries, respects useFilesystemReadAccess, and supports refresh().
const PROJECT_PATH_SEARCH_DEBOUNCE_MS = 120;
const NO_PROJECT_ENTRIES: ReadonlyArray<ProjectEntry> = [];

export interface ProjectPathSearchTarget {
  readonly environmentId: EnvironmentId | null;
  readonly cwd: string | null;
  readonly threadId?: string | null | undefined;
  readonly query: string | null;
  readonly kind?: ProjectEntryKind | undefined;
  readonly imageOnly?: boolean | undefined;
}

export function useProjectPathSearch(
  target: ProjectPathSearchTarget,
  limit: number,
  options?: { readonly allowEmptyQuery?: boolean },
) {
  const t = useWebT();
  const allowEmptyQuery = options?.allowEmptyQuery === true;
  const normalizedQuery = target.query == null ? null : target.query.trim();
  const normalizedTarget: ProjectPathSearchTarget = {
    environmentId: target.environmentId,
    cwd: target.cwd,
    threadId: target.threadId,
    query: normalizedQuery,
    kind: target.kind,
    imageOnly: target.imageOnly,
  };
  const fileAccess = useFilesystemReadAccess(normalizedTarget.environmentId);
  const { canReadFiles } = fileAccess;
  const client = useOptionalHostClient();

  const hasTarget =
    normalizedTarget.environmentId !== null &&
    normalizedTarget.cwd !== null &&
    normalizedTarget.query !== null &&
    (allowEmptyQuery || normalizedTarget.query.length > 0);
  const clampedQuery =
    normalizedTarget.query === null
      ? ""
      : normalizedTarget.query.slice(0, 256).replace(/[\uD800-\uDBFF]$/, "");
  const targetKey =
    hasTarget && normalizedTarget.environmentId !== null && normalizedTarget.cwd !== null
      ? JSON.stringify([
          normalizedTarget.environmentId,
          normalizedTarget.cwd,
          normalizedTarget.threadId ?? null,
          clampedQuery,
          limit,
          normalizedTarget.kind ?? null,
          normalizedTarget.imageOnly === true,
        ])
      : null;

  const [refreshNonce, setRefreshNonce] = useState(0);
  const lastRefreshNonceRef = useRef(0);
  const lastTargetKeyRef = useRef<string | null>(null);
  const [state, setState] = useState<{
    readonly key: string | null;
    readonly client: HostClient | null;
    readonly refreshNonce: number;
    readonly target: ProjectPathSearchTarget;
    readonly entries: ReadonlyArray<ProjectEntry>;
    readonly error: string | null;
    readonly truncated: boolean;
  }>({
    key: null,
    client: null,
    refreshNonce: 0,
    target: normalizedTarget,
    entries: NO_PROJECT_ENTRIES,
    error: null,
    truncated: false,
  });

  // ratchet-allow react-effect-hooks -- debounces and cancels live workspace_search_entries RPC requests on target or refresh changes
  useEffect(() => {
    const isRefreshOnly =
      lastRefreshNonceRef.current !== refreshNonce && lastTargetKeyRef.current === targetKey;
    lastRefreshNonceRef.current = refreshNonce;
    lastTargetKeyRef.current = targetKey;
    if (targetKey === null || !canReadFiles || fileAccess.isPending || normalizedTarget.cwd === null) {
      return;
    }
    let cancelled = false;
    const cwd = normalizedTarget.cwd;
    const kind = normalizedTarget.kind;
    const imageOnly = normalizedTarget.imageOnly;
    const capturedTarget: ProjectPathSearchTarget = {
      environmentId: normalizedTarget.environmentId,
      cwd,
      query: normalizedTarget.query,
      kind,
      imageOnly,
    };
    const runSearch = () => {
      void searchWorkspaceEntries(
        {
          cwd,
          ...(normalizedTarget.threadId ? { threadId: normalizedTarget.threadId } : {}),
          query: clampedQuery,
          limit,
          ...(kind ? { kind } : {}),
          ...(imageOnly ? { imageOnly: true } : {}),
        },
        client,
      ).then(
        (result) => {
          if (cancelled) return;
          setState({
            key: targetKey,
            client,
            refreshNonce,
            target: capturedTarget,
            entries: result.entries,
            error: null,
            truncated: result.truncated,
          });
        },
        (err: unknown) => {
          if (cancelled) return;
          setState({
            key: targetKey,
            client,
            refreshNonce,
            target: capturedTarget,
            entries: NO_PROJECT_ENTRIES,
            error:
              err instanceof Error && err.message.trim().length > 0
                ? err.message
                : webT("files.searchFailed"),
            truncated: false,
          });
        },
      );
    };
    if (isRefreshOnly) {
      runSearch();
      return () => {
        cancelled = true;
      };
    }
    const timer = globalThis.setTimeout(runSearch, PROJECT_PATH_SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      globalThis.clearTimeout(timer);
    };
  }, [targetKey, canReadFiles, fileAccess.isPending, client, refreshNonce]);

  const settled =
    targetKey !== null &&
    canReadFiles &&
    !fileAccess.isPending &&
    state.key === targetKey &&
    state.client === client &&
    state.refreshNonce === refreshNonce;
  const searchedTarget =
    hasTarget && state.key !== null && state.client === client ? state.target : normalizedTarget;

  return {
    entries: settled ? state.entries : NO_PROJECT_ENTRIES,
    error:
      !hasTarget || fileAccess.isPending
        ? null
        : canReadFiles
          ? settled
            ? state.error
            : null
          : (fileAccess.error ?? t("appError.fileSearchNotAllowed")),
    isPending: hasTarget && (fileAccess.isPending || (canReadFiles && !settled)),
    searchedTarget,
    searchedQuery: searchedTarget.query ?? "",
    truncated: settled ? state.truncated : false,
    refresh: () => {
      if (targetKey === null || !canReadFiles || fileAccess.isPending) return;
      setRefreshNonce((n) => n + 1);
    },
  };
}

// G20: Bridges v1 CommandPaletteThreadItems & ThreadSidebarList's useThreadSearch(environmentIds, query, options)
// onto GOAT 2's debounced host thread search seam (seam/goat2/palette/search.ts).
// Resolves the host client directly via HostProvider (so Sidebar search works even when V1CommandPalette is unmounted)
// while honoring an explicit palettePort.searcher override in tests.
const NO_THREAD_SEARCH_MATCHES: ReadonlyArray<EnvironmentThreadSearchMatch> = [];
const NO_UNAVAILABLE_HOSTS: ReadonlyArray<PaletteUnavailableSearchHost> = [];
const NO_HOST_SUBSCRIBE = () => () => {};
const READ_HOST_DISCONNECTED = () => false;


function convertThreadSearchMatches(
  active: boolean,
  remoteMatches: ReturnType<typeof usePaletteRemoteThreadSearch>["matches"],
  scopeKey: string,
): ReadonlyArray<EnvironmentThreadSearchMatch> {
  if (!active || remoteMatches.length === 0) return NO_THREAD_SEARCH_MATCHES;
  const scopedSet = scopeKey ? new Set(scopeKey.split("\0")) : null;
  const out: EnvironmentThreadSearchMatch[] = [];
  for (const match of remoteMatches) {
    // Local title search already ranks title hits cleanly; never coerce "title" into "assistant".
    if (match.source === "title") continue;
    if (match.kind === "bot" || match.kind === "worker" || match.sideChat === true) continue;
    if (scopedSet !== null) {
      if (match.projectId == null || !scopedSet.has(match.projectId)) continue;
    }
    const snippet = stripInlineMarks(match.snippet ?? "").trim().slice(0, 240);
    if (!snippet) continue;
    const source =
      match.source === "user_message" || match.source === "user" ? "user" : "assistant";
    const remoteHost = match.host?.trim();
    out.push({
      environmentId:
        remoteHost && remoteHost !== GOAT2_ENVIRONMENT_ID
          ? EnvironmentId.make(remoteHost)
          : GOAT2_ENVIRONMENT_ID,
      threadId: ThreadId.make(match.threadId),
      projectId: ProjectId.make(match.projectId ?? "goat2"),
      source,
      snippet,
      messageCreatedAt: ((match.messageCreatedAt ?? match.updatedAt ?? null) as IsoDateTime | null),
      ...(match.messageId ? { messageId: MessageId.make(match.messageId) } : {}),
    });
  }
  return out;
}

export function useThreadSearch(
  environmentIds: ReadonlyArray<EnvironmentId>,
  query: string,
  options?: ThreadSearchScope,
): {
  readonly matches: ReadonlyArray<EnvironmentThreadSearchMatch>;
  readonly query: string;
  readonly isPending: boolean;
  readonly failed: boolean;
  readonly hasMore: boolean;
  readonly unavailableHosts: ReadonlyArray<PaletteUnavailableSearchHost>;
  readonly allHostsFailed: boolean;
  readonly indexProgress: PaletteThreadSearchProgress | null;
  readonly retryingHosts: boolean;
  readonly retryFailedPeers: () => void;
  readonly retrySearch: () => void;
} {
  const inCommandPalette = useContext(InCommandPalette);
  const port = usePalettePort();
  const client = useOptionalHostClient();
  const clientConnected = useSyncExternalStore(
    client ? (typeof client.subscribeConnection === "function" ? client.subscribeConnection : client.subscribe) : NO_HOST_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_HOST_DISCONNECTED,
    READ_HOST_DISCONNECTED,
  );
  // The palette port's fields and the host searcher lookup change outside React: read them on every render.
  const { portSearcher, portConnected, hostSearcher } = useRenderPhase(() => {
    const fromPort = port?.searcher ?? null;
    return { portSearcher: fromPort, portConnected: port?.connected ?? false, hostSearcher: fromPort === null ? resolveHostThreadSearcher(client) : null };
  });
  const searcher = portSearcher ?? hostSearcher;
  const connected = portSearcher !== null ? portConnected : clientConnected;

  const trimmed = query.trim();
  const hasLocalEnv = environmentIds.includes(GOAT2_ENVIRONMENT_ID);
  const hasEmptyProjectScope =
    options?.projectIds !== undefined && options.projectIds.length === 0;
  const scopedProjectIds =
    options?.projectIds !== undefined && options.projectIds.length > 0
      ? options.projectIds
      : undefined;
  const scopeKey = scopedProjectIds ? [...new Set(scopedProjectIds)].sort().join("\0") : "";
  // Mirror GOAT 1 state/queries.ts:128: gate remote message search on messageSearchTokens(trimmed).long.length > 0
  // so 1-2 char Latin queries skip remote RPCs while 2-char Korean/CJK tokens do trigger remote search.
  const hasSearchableToken =
    options?.titlesOnly !== true && messageSearchTokens(trimmed).long.length > 0;
  // When disconnected, lifted CommandPaletteThreadItems filters `environmentIds` down to `[]`
  // (only `connection.phase === "connected"`). Treat an offline searchable query with no connected
  // environments as an active offline zero-host failure (Verdict 97) so the alert + Retry still render.
  const offlineFailure =
    !connected &&
    (hasLocalEnv || environmentIds.length === 0) &&
    !hasEmptyProjectScope &&
    hasSearchableToken &&
    searcher !== null;
  const active =
    offlineFailure || (hasLocalEnv && !hasEmptyProjectScope && hasSearchableToken && searcher !== null);

  const remote = usePaletteRemoteThreadSearch({
    query: trimmed,
    active,
    connected,
    searcher,
    kinds: ["user"],
    excludeSideChats: true,
    ...(scopedProjectIds !== undefined ? { projectIds: scopedProjectIds } : {}),
  });

  // Rebuilt only when active, the remote matches or the scope change, as the useMemo it replaces was: the identity of
  // these matches feeds the set-state-during-render comparison below, so it must not change on any other render.
  const remoteMatches = remote.matches;
  const convertedRef = useRef<{
    readonly active: boolean;
    readonly remoteMatches: typeof remoteMatches;
    readonly scopeKey: string;
    readonly matches: ReadonlyArray<EnvironmentThreadSearchMatch>;
  } | null>(null);
  const convertedMatches = useRenderPhase((): ReadonlyArray<EnvironmentThreadSearchMatch> => {
    const cached = convertedRef.current;
    if (cached !== null && cached.active === active && cached.remoteMatches === remoteMatches && cached.scopeKey === scopeKey) return cached.matches;
    const matches = convertThreadSearchMatches(active, remoteMatches, scopeKey);
    convertedRef.current = { active, remoteMatches, scopeKey, matches };
    return matches;
  });

  // Mirror GOAT 1 state/queries.ts:137-151: synchronous pending when the trimmed query
  // has not settled yet, and visibleThreadSearch clears stale results across unrelated queries or scopes.
  // Verdict 97: when disconnected from the host, surface the zero-host alert (allHostsFailed) with Retry.
  const settledForCurrent =
    active && (offlineFailure || (connected && remote.settledQuery === trimmed && !remote.loading));
  const isPending = active && connected && (remote.loading || remote.settledQuery !== trimmed);
  const failed = settledForCurrent && (offlineFailure || remote.failed);
  const ready: SettledThreadSearch | null =
    settledForCurrent && !failed ? { query: trimmed, matches: convertedMatches } : null;

  const [previous, setPrevious] = useState<{
    readonly scopeKey: string;
    readonly searcher: HostThreadSearcher | null;
    readonly settled: SettledThreadSearch;
  } | null>(null);
  if (
    (!active ||
      (previous !== null && (previous.scopeKey !== scopeKey || previous.searcher !== searcher))) &&
    previous !== null
  ) {
    setPrevious(null);
  } else if (
    ready !== null &&
    (previous?.scopeKey !== scopeKey ||
      previous.searcher !== searcher ||
      previous.settled.query !== ready.query ||
      previous.settled.matches !== ready.matches)
  ) {
    setPrevious({ scopeKey, searcher, settled: ready });
  }

  const scopedPrevious =
    previous?.scopeKey === scopeKey && previous.searcher === searcher ? previous.settled : null;
  const visible = active
    ? visibleThreadSearch(trimmed, ready, scopedPrevious)
    : { query: "", matches: NO_THREAD_SEARCH_MATCHES };

  const hasMore = active && connected && !failed ? remote.hasMore : false;
  const unavailableHosts =
    active && connected && !failed ? remote.unavailableHosts : NO_UNAVAILABLE_HOSTS;
  const allHostsFailed = active && (offlineFailure || (settledForCurrent && remote.allHostsFailed));
  const searchFailed = failed && !allHostsFailed;
  const indexProgress = active && connected && !failed ? remote.indexProgress : null;
  const retryingHosts = active && connected ? remote.retryingHosts : false;

  // ratchet-allow react-effect-hooks -- bridges active CommandPalette search state to external pub/sub store for PaletteSearchStatusOverlay
  useEffect(() => {
    if (!inCommandPalette) return;
    publishPaletteSearchStatus({
      active,
      query: trimmed,
      isPending,
      resultCount: visible.matches.length,
      hasMore,
      unavailableHosts,
      allHostsFailed,
      searchFailed,
      indexProgress,
      retryingHosts,
      onRetryFailedPeers: remote.retryFailedPeers,
      onRetryAll: remote.retrySearch,
    });
    return () => {
      clearPaletteSearchStatus();
    };
  }, [
    inCommandPalette,
    active,
    trimmed,
    isPending,
    visible.matches.length,
    hasMore,
    unavailableHosts,
    allHostsFailed,
    searchFailed,
    indexProgress,
    retryingHosts,
    remote.retryFailedPeers,
    remote.retrySearch,
  ]);

  return {
    matches: visible.matches,
    query: visible.query,
    isPending,
    // Inside CommandPalette, PaletteSearchStatusOverlay renders failure + Retry outside role="listbox"
    // so lifted CommandPaletteResults does not inject a duplicate status node inside listbox.
    failed: inCommandPalette ? false : failed,
    hasMore,
    unavailableHosts,
    allHostsFailed,
    indexProgress,
    retryingHosts,
    retryFailedPeers: remote.retryFailedPeers,
    retrySearch: remote.retrySearch,
  };
}
