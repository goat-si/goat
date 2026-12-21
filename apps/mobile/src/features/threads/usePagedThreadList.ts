import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId, type ProjectCardPager } from "@goat2/client";
import { projectCardPagerFor } from "@goat2/client-runtime/goat2/projectPages";
import { ProjectId, type EnvironmentId } from "@goat2/contracts";
import { useDeferredValue, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import { machineTransportId, parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { scopedProjectKey, scopedThreadKey } from "../../lib/scopedEntities";
import {
  computeRustScopeTotalRoots,
  countLoadedRustRootsInScope,
  parseRustShellScopedMachineId,
} from "../../state/rustShellQueries";
import { PROJECT_THREAD_PAGE_COUNT, THREAD_LIST_V2_SETTLED_INITIAL_COUNT as PREVIEW } from "./threadListV2";
import { THREAD_LIST_V2_LAUNCH_PAGE, resolveLauncherChildCounts } from "./threadListV2LaunchFold";
import {
  expandedGroupsNeedingInitialRead,
  launchHeldSources,
  launchPagesByRowKey,
  opensWithLaunchRead,
} from "./launchPages";
import { useThreadListV2 } from "./useThreadListV2";

type Input = Omit<Parameters<typeof useThreadListV2>[0], "settledLimit" | "pageProjectThreads"> & {
  readonly connected: readonly EnvironmentId[];
  readonly projectKey: string | null;
  readonly visible: boolean;
};

// The host search index uses raw project ids. Apply the full environment and
// machine-qualified project filter to the returned shells in threadListV2.
export function projectSearchScope(refs: Input["projectRefs"]) {
  if (!refs) return {};
  const ids = refs.map(({ projectId }) => {
    const remote = decodeRemoteMachineThreadId(projectId);
    return remote ? ProjectId.make(remote.threadId) : projectId;
  });
  return { projectIds: [...new Set(ids)] };
}

const NO_PAGER_SUBSCRIBE = () => () => {};

// Keep one subscription per transport. A remote project uses the same qualified
// id as its shell, even when both machines have a project with the same raw id.
function pageStore(key: string) {
  const ids: EnvironmentId[] = JSON.parse(key);
  const sources = ids.map(id => ({ id, pager: projectCardPagerFor(id) }));
  const read = () => sources.map(source => ({
    ...source,
    pages: source.pager.getSnapshot(),
    launches: source.pager.getLaunchSnapshot(),
    tail: source.pager.getSearchSnapshot(),
    list: source.pager.getListSnapshot?.() ?? null,
  }));
  let last = read();
  return {
    subscribe(notify: () => void) {
      const releases = sources.map(({ pager }) => pager.subscribe(notify));
      return () => releases.forEach(release => release());
    },
    snapshot() {
      if (last.some(({ pager, pages, launches, tail, list }) =>
        pager.getSnapshot() !== pages ||
        pager.getLaunchSnapshot() !== launches ||
        pager.getSearchSnapshot() !== tail ||
        (pager.getListSnapshot?.() ?? null) !== list
      )) last = read();
      return last;
    },
  };
}

function useProjectTitleSearch(partialKey: string, query: string, filters: string) {
  const [attempt, retry] = useState(0);
  const [result, setResult] = useState<{ key: string; ok: boolean } | null>(null);
  const key = JSON.stringify([partialKey, query, attempt, filters]);
  // oxlint-disable-next-line goat/react-effect-budget -- synchronize the visible title query with the connected shell pagers
  useEffect(() => {
    const ids: string[] = JSON.parse(partialKey);
    const scopes: Record<string, { projectId: string; nodeId?: string }[]> | null = JSON.parse(filters);
    const reads = ids.map(id => projectCardPagerFor(id).search(query, scopes?.[id]));
    if (!query || !reads.length) return;
    let current = true;
    void Promise.all(reads).then(results => {
      if (current) setResult({ key, ok: results.every(Boolean) });
    });
    return () => { current = false; };
  }, [partialKey, query, key, filters]);
  const active = !!query && partialKey !== "[]";
  return {
    pending: active && result?.key !== key,
    failed: active && result?.key === key && !result.ok,
    retry: () => retry(value => value + 1),
  };
}

export function usePagedThreadList(input: Input) {
  const scope = JSON.stringify([input.environmentId, input.projectKey]);
  const [budget, setBudget] = useState({ scope, limit: PREVIEW });
  const reset = () => setBudget({ scope, limit: PREVIEW });
  if (scope !== budget.scope) reset();
  const limit = scope === budget.scope ? budget.limit : PREVIEW;
  const query = input.searchQuery.trim();
  const refs = input.projectRefs;
  const transport = input.environmentId === null ? null : machineTransportId(input.environmentId);
  const node = input.environmentId === null ? null : parseRemoteMachineKey(input.environmentId)?.nodeId;
  const key = JSON.stringify([...new Set(input.connected)].filter(id =>
    (transport === null || id === transport) && (!refs || refs.some(ref => ref.environmentId === id)),
  ).sort());
  const store = useMemo(() => pageStore(key), [key]);
  const sources = useSyncExternalStore(
    input.visible ? store.subscribe : NO_PAGER_SUBSCRIBE,
    store.snapshot,
  );
  const launchPages = useMemo(() => launchPagesByRowKey(sources), [sources]);
  const list = useThreadListV2({
    ...input,
    visible: input.visible,
    pageProjectThreads: true,
    settledLimit: limit,
    launchUnsent: launchPages.unsent,
    launchHostTotal: launchPages.totals,
    launchHostCrossMachine: launchPages.crossMachine,
  });
  const { layout, olderSettledShelf: legacy } = list;
  const rustPaging = list.rustCardQuery;
  const rustPage = rustPaging.usedRust ? rustPaging.page : null;
  const rustSummary = rustPage?.summary ?? null;
  const rustLauncherRollup = rustPage?.launcherRollup ?? null;
  const project = layout.projectWindow;
  const autoReadStateByGroup = useRef(
    new Map<string, { readonly pager: ProjectCardPager; failed: boolean }>(),
  );
  const pendingInitialGroups = useMemo(
    () =>
      input.visible
        ? expandedGroupsNeedingInitialRead(
            layout.launchMarkers,
            launchPages.targets,
            rustLauncherRollup,
            layout.unfoldedCountByLauncher,
          )
        : [],
    [
      input.visible,
      layout.launchMarkers,
      launchPages.targets,
      rustLauncherRollup,
      layout.unfoldedCountByLauncher,
    ],
  );
  // oxlint-disable-next-line goat/react-effect-budget -- fills the initial 25-row page window once per expansion and pager lifecycle for launch groups already expanded via saved preferences or deep-linked route
  useEffect(() => {
    const expandedKeys = new Set(
      (layout.launchMarkers ?? []).flatMap(({ entry }) =>
        entry.kind === "launch-group" && entry.expanded ? [entry.parentKey] : [],
      ),
    );
    for (const [groupKey, state] of autoReadStateByGroup.current.entries()) {
      const target = launchPages.targets.get(groupKey);
      if (!expandedKeys.has(groupKey) || target === undefined) {
        autoReadStateByGroup.current.delete(groupKey);
      } else if (target.failed) {
        state.failed = true;
      } else if (state.failed) {
        // Pager replaced/reset its launch page after a failure: allow one fresh initial read.
        autoReadStateByGroup.current.delete(groupKey);
      }
    }
    for (const { rowKey, target } of pendingInitialGroups) {
      const existing = autoReadStateByGroup.current.get(rowKey);
      if (existing !== undefined && existing.pager === target.pager) continue;
      autoReadStateByGroup.current.set(rowKey, { pager: target.pager, failed: false });
      void target.pager.nextChildren(target.threadId, target.nodeId);
    }
  }, [layout.launchMarkers, launchPages.targets, pendingInitialGroups]);

  // "More" lists loaded / SQLite children first (25 at a time), and asks the host for the next page once those run short.
  const showMoreLaunched = (parentKey: string) => {
    const currentLimit = list.launchGroups.limits?.get(parentKey) ?? THREAD_LIST_V2_LAUNCH_PAGE;
    list.launchGroups.showAll(parentKey);
    const target = launchPages.targets.get(parentKey);
    if (target === undefined) return;
    const unfoldedCount = layout.unfoldedCountByLauncher?.get(parentKey) ?? 0;
    const sqliteTotal = Math.max(
      0,
      (rustLauncherRollup?.get(parentKey)?.totalCards ?? 0) - unfoldedCount,
    );
    const groupMarker = layout.launchMarkers?.find(
      ({ entry }) => entry.kind === "launch-group" && entry.parentKey === parentKey,
    );
    const loadedCount =
      groupMarker?.entry.kind === "launch-group" ? (groupMarker.entry.loaded ?? 0) : 0;
    if (sqliteTotal > 0) {
      const localAvailable = Math.max(loadedCount, sqliteTotal);
      if (localAvailable < currentLimit + THREAD_LIST_V2_LAUNCH_PAGE) {
        void target.pager.nextChildren(target.threadId, target.nodeId);
      }
      return;
    }
    const unsent = launchPages.unsent.get(parentKey) ?? 0;
    const hostTotal = launchPages.totals.get(parentKey);
    const { hostUnsent } = resolveLauncherChildCounts({
      loadedCount,
      sqliteTotal: 0,
      unsent,
      hostTotal,
      hostCrossMachine: launchPages.crossMachine.get(parentKey),
      unfoldedCount,
    });
    const marker = layout.launchMarkers?.find(({ entry }) => entry.kind === "launch-more" && entry.parentKey === parentKey);
    const loadedHidden = marker?.entry.kind === "launch-more" ? marker.entry.hidden - hostUnsent : 0;
    if (loadedHidden < THREAD_LIST_V2_LAUNCH_PAGE) void target.pager.nextChildren(target.threadId, target.nodeId);
  };
  // Opening a group lists its first page: when the host holds back threads and fewer than a page are available locally (JS or SQLite), read more.
  const toggleLaunched = (parentKey: string, isExpanded: boolean) => {
    list.launchGroups.toggle(parentKey, isExpanded);
    if (isExpanded) {
      autoReadStateByGroup.current.delete(parentKey);
      return;
    }
    const target = launchPages.targets.get(parentKey);
    if (target !== undefined) {
      autoReadStateByGroup.current.set(parentKey, { pager: target.pager, failed: target.failed });
    }
    const group = layout.launchMarkers?.find(({ entry }) => entry.kind === "launch-group" && entry.parentKey === parentKey)?.entry;
    const rawSqliteTotal = rustLauncherRollup?.get(parentKey)?.totalCards;
    const unfoldedCount = layout.unfoldedCountByLauncher?.get(parentKey) ?? 0;
    const sqliteTotal =
      rawSqliteTotal !== undefined ? Math.max(0, rawSqliteTotal - unfoldedCount) : undefined;
    if (
      target !== undefined &&
      group?.kind === "launch-group" &&
      opensWithLaunchRead(group.loaded, sqliteTotal)
    ) {
      void target.pager.nextChildren(target.threadId, target.nodeId);
    }
  };
  const keys = refs && new Set(refs.map(ref => scopedProjectKey(ref.environmentId, ref.projectId)));
  const members = sources.flatMap(({ id, pager, pages }) => pages.flatMap(page => {
    if (page.projectId === null || page.remaining <= 0 ||
        (transport !== null && page.nodeId !== node)) return [];
    const projectId = page.nodeId ? encodeRemoteMachineThreadId(page.nodeId, page.projectId) : page.projectId;
    const member = `${id}:${projectId}`;
    if (keys && !keys.has(member)) return [];
    return [{ id, pager, page, member, loaded: project?.loaded.get(member) ?? 0 }];
  }));

  // Search warms the cache independently of the browse cursor. A missing selected
  // thread may be restored before the first card_page arrives.
  // A machine whose launchers hold back threads searches unscoped: those threads can sit in any project.
  const launchHeld = launchHeldSources(sources, node, transport !== null);
  const partialKey = JSON.stringify([...new Set([...members.map(member => member.id), ...launchHeld])]);
  const title = useDeferredValue(input.visible ? query.slice(0, 256) : "");
  const filters = refs || transport !== null ? Object.fromEntries(sources.map(({ id }) => [
    id, launchHeld.has(id) ? undefined : members.flatMap(member => {
      const { projectId, nodeId } = member.page;
      return member.id === id && projectId !== null ? [{ projectId, ...(nodeId ? { nodeId } : {}) }] : [];
    }),
  ])) : null;
  const search = useProjectTitleSearch(partialKey, title, JSON.stringify(filters));
  const selected = input.selectedThreadKey;
  const missing = selected && !input.threads.some(thread =>
    scopedThreadKey(thread.environmentId, thread.id) === selected) ? selected : null;
  // oxlint-disable-next-line goat/react-effect-budget -- restore a missing selected shell through its owning transport after page acknowledgement
  useEffect(() => {
    if (!missing) return;
    const ids: string[] = JSON.parse(partialKey);
    const id = ids.find(candidate => missing.startsWith(`${candidate}:`));
    if (!id) return;
    const threadId = missing.slice(id.length + 1);
    const remote = decodeRemoteMachineThreadId(threadId);
    void projectCardPagerFor(id).lookup([remote?.threadId ?? threadId], remote?.nodeId);
  }, [missing, partialKey]);

  const tails = sources.filter(source => source.tail?.request.query === query);
  const titleFailed = tails.some(source => source.tail?.failed);
  const moreTitles = () => {
    if (rustPaging.usedRust && rustPaging.hasMore) rustPaging.loadMore();
    for (const { pager, tail } of tails) if (!titleFailed || tail?.failed) void pager.moreSearchResults();
  };
  const expanded = input.settledShelfExpanded;
  const browsing = !!project && !query;
  const canPage =
    (browsing && (expanded || project.idleCount > 0 || layout.settledCount === 0)) ||
    (!query && rustPaging.usedRust && rustPaging.hasMore);
  const loading =
    (expanded && legacy.loading) ||
    members.some(({ page }) => page.loading) ||
    (rustPaging.usedRust && rustPaging.isPending);
  const failed = (expanded && legacy.failed) ||
    (limit > PREVIEW && members.some(({ page }) => page.failed));

  const sqliteProjectRootsByKey = useMemo(() => {
    const map = new Map<string, number>();
    const projects = rustSummary?.projects;
    if (!projects) return map;
    for (const entry of projects) {
      const parsed = parseRustShellScopedMachineId(entry.machineId);
      if (parsed === null) continue;
      const projectId =
        parsed.environmentId === parsed.nodeId
          ? entry.projectId
          : encodeRemoteMachineThreadId(parsed.nodeId, entry.projectId);
      const memberKey = `${parsed.environmentId}:${projectId}`;
      map.set(memberKey, (map.get(memberKey) ?? 0) + entry.rootCards);
    }
    return map;
  }, [rustSummary?.projects]);

  const sqliteTotalRoots =
    rustPaging.usedRust && !query
      ? computeRustScopeTotalRoots(rustSummary, {
          environmentId: input.environmentId,
          projectRefs: refs,
        })
      : null;
  const loadedRustRoots =
    rustPaging.usedRust && !query && rustPage !== null
      ? countLoadedRustRootsInScope(rustPage.cards, {
          environmentId: input.environmentId,
          projectRefs: refs,
        })
      : 0;
  const sqliteRemainingRoots =
    rustPaging.usedRust && rustPaging.hasMore
      ? sqliteTotalRoots !== null
        ? Math.max(1, sqliteTotalRoots - loadedRustRoots)
        : 1
      : 0;

  // A search hit or SQLite cached root can already be local without advancing host coverage. Never count it twice.
  const unloaded = members.reduce((count, { member, page, loaded }) => {
    const sqliteProjectRoots = sqliteProjectRootsByKey.get(member) ?? 0;
    const cachedOrLoaded = Math.max(loaded, sqliteProjectRoots);
    return count + Math.max(0, Math.min(page.remaining, page.totalCount - cachedOrLoaded));
  }, 0);
  const memberOmitted = members.reduce((sum, { page }) => sum + Math.max(0, page.omittedCount ?? 0), 0);
  const listOmitted = refs
    ? 0
    : sources.reduce((sum, { list: listWindow }) => {
        if (listWindow === null) return sum;
        if (transport !== null) {
          if (node === undefined) {
            if (listWindow.request.nodeId !== undefined || listWindow.request.localOnly !== true) {
              return sum;
            }
          } else if (listWindow.request.nodeId !== node) {
            return sum;
          }
        }
        return sum + Math.max(0, listWindow.omittedCount ?? 0);
      }, 0);
  const omittedCount = memberOmitted + listOmitted;
  const hidden =
    (project?.hiddenIdle ?? 0) +
    (expanded ? layout.hiddenSettledCount : 0) +
    sqliteRemainingRoots +
    unloaded +
    omittedCount;
  const more = () => {
    if (loading || !canPage) return;
    if (rustPaging.usedRust && rustPaging.hasMore) rustPaging.loadMore();
    const target = failed ? limit : limit + PROJECT_THREAD_PAGE_COUNT;
    if (!failed) setBudget({ scope, limit: target });
    if (expanded && legacy.failed) legacy.retry();
    for (const { page, pager } of members) {
      if (failed ? page.failed : page.sort !== "settled" || page.totalCount - page.remaining < target) {
        void pager.next(page, "settled");
      }
    }
  };
  const rustSearchHasMore = rustPaging.usedRust && rustPaging.hasMore;
  return {
    ...list,
    launchGroups: { ...list.launchGroups, toggle: toggleLaunched, showAll: showMoreLaunched },
    paging: {
      hidden: query
        ? tails.reduce((sum, s) => sum + (s.tail?.remaining ?? 0), 0) + (rustSearchHasMore ? 1 : 0)
        : hidden,
      loading: query
        ? search.pending || tails.some(s => s.tail?.loading) || (rustPaging.usedRust && rustPaging.isPending)
        : loading,
      failed: query ? search.failed || titleFailed || (rustPaging.usedRust && rustPaging.failed) : failed,
      more: query
        ? search.failed
          ? search.retry
          : tails.length || rustSearchHasMore
            ? moreTitles
            : null
        : canPage && (hidden > 0 || loading || failed) ? more : null,
      less: browsing && limit > PREVIEW ? reset : null,
      reset,
    },
  };
}
