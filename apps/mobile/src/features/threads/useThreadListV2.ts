import type { OlderSettledScope } from "@goat2/client-runtime/state/threads";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { ThreadPriorityHolds } from "@goat2/client-runtime/state/thread-list-priority";
import { useEffect, useId, useMemo, useState, useSyncExternalStore } from "react";

import { scopedProjectKey } from "../../lib/scopedEntities";
import {
  getActiveRustShellStore,
  subscribeActiveRustShellStore,
} from "../../persistence/rustShellStore";
import { useOlderSettledShelf, useOlderSettledShelfGrowth } from "../../state/olderSettledShelf";
import {
  buildThreadByKeyMap,
  canonicalThreadLookupKey,
  computeShellLauncherKey,
} from "../../state/rustShellQueries";
import {
  useRustShellExpandedLauncherChildren,
  useRustShellThreadListQuery,
  type RustExpandedLauncherRequest,
} from "../../state/useRustShellQueries";
import { launchSubagentRowsAtom } from "../../state/threads";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";
import type { PendingNewTask } from "../../state/use-pending-new-tasks";
import { hiddenGoatBotThreadKeysAtom } from "./goatBotThreadVisibility";
import { useRemoteLauncherReads } from "./remoteLauncherReads";
import {
  buildThreadListV2Items,
  buildThreadListV2ListItems,
  getThreadListV2OrderedSection,
  threadListInboxReturns,
} from "./threadListV2";
import {
  THREAD_LIST_V2_LAUNCH_PAGE,
  threadListV2ReorderExcludedKeys,
} from "./threadListV2LaunchFold";
import {
  heldPriorityKeys,
  publishHeldPriorityKeys,
  subscribeHeldPriorityKeys,
} from "./threadListV2PriorityHolds";
import { computeThreadMoveAvailability } from "./threadOrder";
import {
  useRevealLaunchGroups,
  useThreadListV2LaunchGroups,
} from "./use-thread-list-v2-launch-groups";

/**
 * Screens' select handlers read the content-only key set; a fresh one per list rebuild gave
 * every row a new handler whenever any thread shell changed. Keyed by a string, the set keeps
 * its identity until its keys change.
 */
function useKeySet(newlineSeparatedKeys: string): ReadonlySet<string> {
  return useMemo(
    () => new Set(newlineSeparatedKeys.length === 0 ? [] : newlineSeparatedKeys.split("\n")),
    [newlineSeparatedKeys],
  );
}

type LayoutInput = Parameters<typeof buildThreadListV2Items>[0];

const sameHolds = (left: ThreadPriorityHolds, right: ThreadPriorityHolds) =>
  left.size === right.size &&
  [...left].every(([key, settled]) => right.has(key) && right.get(key) === settled);

/**
 * Priority keeps a row once read, as the web sidebar does, until Clear read or Mark all as read
 * releases it. Holds last while the list is mounted.
 */
function usePriorityHolds() {
  const listId = useId();
  const [holds, setHolds] = useState<ThreadPriorityHolds>(() => new Map());
  const [releases, setReleases] = useState<ReadonlySet<string>>(() => new Set());
  const heldKeys = [...holds.keys()].sort().join("\n");
  // oxlint-disable-next-line goat/react-effect-budget -- row menus and Arrange threads plan moves outside React and must skip rows this list holds
  useEffect(() => {
    publishHeldPriorityKeys(listId, new Set(heldKeys.length === 0 ? [] : heldKeys.split("\n")));
    return () => publishHeldPriorityKeys(listId, null);
  }, [listId, heldKeys]);
  const observe = (rows: ReadonlyArray<EnvironmentThreadShell> | null) => {
    if (rows === null) return;
    const next: ThreadPriorityHolds = new Map(
      rows.map((thread) => [`${thread.environmentId}:${thread.id}`, thread.settledOverride]),
    );
    if (sameHolds(next, holds)) return;
    setHolds(next);
    setReleases((current) =>
      [...current].every((key) => next.has(key))
        ? current
        : new Set([...current].filter((key) => next.has(key))),
    );
  };
  return {
    listId,
    holds,
    releases,
    observe,
    release: (keys: readonly string[]) => setReleases((current) => new Set([...current, ...keys])),
    restore: (key: string) =>
      setReleases((current) => {
        const next = new Set(current);
        next.delete(key);
        return next;
      }),
  };
}

/**
 * The React Compiler memoizes on the values a callback reads and drops unread entries from a
 * dependency list, so the version that marks an expired grace must be read to rebuild the list.
 */
function observeInbox(
  threads: Parameters<typeof threadListInboxReturns.observe>[0],
  _expiredGraceVersion: number,
) {
  return threadListInboxReturns.observe(threads);
}

const EMPTY_THREAD_BY_KEY: ReadonlyMap<string, EnvironmentThreadShell> = new Map();
const EMPTY_THREADS: ReadonlyArray<EnvironmentThreadShell> = Object.freeze([]);
const isRustShellStoreActive = () => getActiveRustShellStore() !== null;
const NO_PRIORITY_SUBSCRIBE = () => () => {};

/**
 * Home's and the thread sidebar's thread list. Its result is one value a screen only reads:
 * built inline, the list's inputs stayed open to mutation across the screen's other hooks, so
 * the React Compiler cached none of it and every render of the screen re-rendered every row.
 */
export function useThreadListV2(input: {
  readonly threads: LayoutInput["threads"];
  readonly pendingTasks: ReadonlyArray<PendingNewTask>;
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs: LayoutInput["projectRefs"];
  readonly searchQuery: string;
  /** Threads that match the search by content, keyed like `threadSearchMatchKey`. */
  readonly searchMatches: ReadonlyMap<string, unknown>;
  readonly settlementEnvironmentIds: ReadonlySet<EnvironmentId>;
  readonly snoozeEnvironmentIds: ReadonlySet<EnvironmentId>;
  readonly pinReorderEnvironmentIds: ReadonlySet<EnvironmentId>;
  readonly activeReorderEnvironmentIds: ReadonlySet<EnvironmentId>;
  readonly queuedThreadKeys: ReadonlySet<string>;
  readonly settledLimit: number;
  readonly pageProjectThreads?: boolean;
  readonly now: string;
  readonly pendingOrder: LayoutInput["pendingOrder"];
  readonly shelfPreferencesLoaded: boolean;
  readonly workingShelfEnabled: boolean;
  readonly workingShelfExpanded: boolean;
  readonly snoozedShelfExpanded: boolean;
  readonly settledShelfExpanded: boolean;
  readonly selectedThreadKey: string | null;
  /** Per launcher row key, the quiet launched threads the host counted but has not sent. */
  readonly launchUnsent?: ReadonlyMap<string, number>;
  /** Per launcher row key, total launched count reported by host launch_pages (prevents double-counting with SQLite). */
  readonly launchHostTotal?: ReadonlyMap<string, number>;
  /** Per launcher row key, whether the host pager supports cross-machine launch rollups (`launch_pages/2`). */
  readonly launchHostCrossMachine?: ReadonlyMap<string, boolean>;
  /** When false (hidden retained iOS tab), pauses store subscriptions and SQLite queries off-screen. */
  readonly visible?: boolean;
}) {
  const { threads, workingShelfEnabled } = input;
  const visible = input.visible !== false;
  const hiddenBotThreadKeys = useAtomValueWhileVisible(hiddenGoatBotThreadKeysAtom, visible);
  const launchOwners = useAtomValueWhileVisible(launchSubagentRowsAtom, visible);
  const launchGroups = useThreadListV2LaunchGroups(input.selectedThreadKey);
  useRemoteLauncherReads();
  const priority = usePriorityHolds();
  // Other lists' held rows; this list's own Priority rows come from its layout below.
  useSyncExternalStore(
    visible ? subscribeHeldPriorityKeys : NO_PRIORITY_SUBSCRIBE,
    () => heldPriorityKeys(priority.listId),
  );
  const rustActive = useSyncExternalStore(subscribeActiveRustShellStore, isRustShellStoreActive);
  const threadByKey = useMemo(
    () => (rustActive && visible ? buildThreadByKeyMap(threads) : EMPTY_THREAD_BY_KEY),
    [rustActive, visible, threads],
  );
  const rustCardQuery = useRustShellThreadListQuery({
    enabled: visible,
    environmentId: input.environmentId,
    projectRefs: input.projectRefs,
    searchQuery: input.searchQuery,
    limit: Math.max(50, Number.isFinite(input.settledLimit) ? input.settledLimit + 50 : 256),
    liveThreads: rustActive && visible ? threads : undefined,
    threadByKey,
  });
  const rustPage = rustCardQuery.page;
  const hasV3LauncherSupport =
    rustPage?.summary?.totalRoots !== undefined || rustPage?.launcherRollup != null;
  // Lazily query 25 active-first children from SQLite ONLY for expanded launch groups (0 for collapsed!),
  // gated on v3 native schema support so older v2 binaries never run unscoped `launcherKey` queries.
  const expandedLauncherRequests = useMemo<ReadonlyArray<RustExpandedLauncherRequest>>(() => {
    if (!rustCardQuery.usedRust || !hasV3LauncherSupport || input.searchQuery.trim().length > 0) {
      return [];
    }
    const keys = new Set<string>();
    for (const [parentKey, isOpen] of Object.entries(launchGroups.state.expanded)) {
      if (isOpen === true && !launchGroups.state.routeCollapsed.has(parentKey)) {
        keys.add(parentKey);
      }
    }
    if (input.selectedThreadKey != null) {
      let cursorKey: string | null = input.selectedThreadKey;
      const visited = new Set<string>();
      for (let depth = 0; depth < 16 && cursorKey !== null && !visited.has(cursorKey); depth += 1) {
        visited.add(cursorKey);
        const sep = cursorKey.indexOf(":");
        if (sep <= 0) break;
        const shell = threadByKey.get(
          canonicalThreadLookupKey(cursorKey.slice(0, sep), cursorKey.slice(sep + 1)),
        );
        if (shell === undefined) break;
        const parentKey = computeShellLauncherKey(shell);
        if (parentKey !== null && !launchGroups.state.routeCollapsed.has(parentKey)) {
          keys.add(parentKey);
        }
        cursorKey = parentKey;
      }
    }
    if (keys.size === 0) return [];
    const result: Array<RustExpandedLauncherRequest> = [];
    for (const launcherKey of keys) {
      result.push({
        launcherKey,
        limit: launchGroups.state.limits?.get(launcherKey) ?? THREAD_LIST_V2_LAUNCH_PAGE,
      });
    }
    return result;
  }, [
    rustCardQuery.usedRust,
    hasV3LauncherSupport,
    input.searchQuery,
    launchGroups.state.expanded,
    launchGroups.state.limits,
    launchGroups.state.routeCollapsed,
    input.selectedThreadKey,
    threadByKey,
  ]);
  const expandedLauncherQuery = useRustShellExpandedLauncherChildren({
    enabled: visible,
    expandedRequests: expandedLauncherRequests,
    threadByKey,
  });
  // When native Rust is active, operate strictly on the O(page) Rust result — NEVER fall back to
  // scanning the full JS `threads` array during pending or failed native queries.
  const workingThreads = rustCardQuery.usedRust
    ? (rustPage?.pageThreads ?? EMPTY_THREADS)
    : threads;
  const activeLauncherRollup = rustCardQuery.usedRust ? (rustPage?.launcherRollup ?? null) : null;
  // Folded and lifted rows sit outside the ordered sections on every reorder path.
  const reorderExcludedKeys = useMemo(() => threadListV2ReorderExcludedKeys({
    threads: workingThreads,
    owners: launchOwners,
    hiddenBotThreadKeys,
    now: input.now,
    settlementEnvironmentIds: input.settlementEnvironmentIds,
    snoozeEnvironmentIds: input.snoozeEnvironmentIds,
    queuedThreadKeys: input.queuedThreadKeys,
    listId: priority.listId,
    launcherRollup: activeLauncherRollup,
  }), [workingThreads, launchOwners, hiddenBotThreadKeys, input.now, input.settlementEnvironmentIds,
    input.snoozeEnvironmentIds, input.queuedThreadKeys, priority.listId, activeLauncherRollup]);
  // A thread can stop working when the threads change, or when its exit grace expires.
  const inboxVersion = useSyncExternalStore(
    threadListInboxReturns.subscribe,
    threadListInboxReturns.getSnapshot,
  );
  const inbox = useMemo(
    () => observeInbox(workingShelfEnabled ? workingThreads : null, inboxVersion),
    [workingThreads, workingShelfEnabled, inboxVersion],
  );
  // Older settled threads load in pages; the shelf lists them only as far as they are loaded.
  const scopes = useMemo(
    () =>
      olderSettledScopes({
        environmentId: input.environmentId,
        projectRefs: input.projectRefs,
        settlementEnvironmentIds: input.settlementEnvironmentIds,
      }),
    [input.environmentId, input.projectRefs, input.settlementEnvironmentIds],
  );
  const olderSettledShelf = useOlderSettledShelf({
    scopes,
    expanded: input.settledShelfExpanded,
    // A search lists only matches, so the shelf would page forever; loaded pages stay.
    visibleCount: input.searchQuery.trim().length === 0 ? input.settledLimit : 0,
  });
  const { isListed, unloadedCount } = olderSettledShelf;
  const layout = useMemo(
    () =>
      buildThreadListV2Items({
        pendingOrder: input.pendingOrder,
        threads: rustCardQuery.usedRust
          ? workingThreads
          : threads.filter((thread) => thread.archivedAt === null),
        rustCardQuery: rustCardQuery.usedRust ? rustPage : null,
        threadByKey,
        environmentId: input.environmentId,
        projectRefs: input.projectRefs,
        searchQuery: input.searchQuery,
        matchedThreadKeys: new Set(input.searchMatches.keys()),
        settlementEnvironmentIds: input.settlementEnvironmentIds,
        snoozeEnvironmentIds: input.snoozeEnvironmentIds,
        queuedThreadKeys: input.queuedThreadKeys,
        settledLimit: input.settledLimit,
        pageProjectThreads: input.pageProjectThreads,
        now: input.now,
        workingShelfEnabled,
        workingShelfExpanded: input.workingShelfExpanded,
        inboxReturnAt: inbox.returnedAt,
        isWorking: inbox.isWorking,
        snoozedShelfExpanded: input.snoozedShelfExpanded,
        settledShelfExpanded: input.settledShelfExpanded,
        selectedThreadKey: input.selectedThreadKey,
        hiddenBotThreadKeys,
        launchOwners,
        launchGroups: launchGroups.state,
        launchUnsent: input.launchUnsent,
        launchHostTotal: input.launchHostTotal,
        launchHostCrossMachine: input.launchHostCrossMachine,
        launcherRollup: activeLauncherRollup,
        expandedLauncherChildren: rustCardQuery.usedRust ? expandedLauncherQuery.children : undefined,
        reorderExcludedKeys,
        priorityHolds: priority.holds,
        priorityReleases: priority.releases,
        isListedSettled: isListed,
        unloadedSettledCount: unloadedCount(
          workingThreads.filter(
            (thread) =>
              thread.archivedAt === null &&
              scopes.some(
                (scope) =>
                  scope.environmentId === thread.environmentId &&
                  (scope.projectIds === null || scope.projectIds.includes(thread.projectId)),
              ),
          ),
        ),
      }),
    [
      input.pendingOrder,
      threads,
      workingThreads,
      rustCardQuery.usedRust,
      input.environmentId,
      input.projectRefs,
      input.searchQuery,
      input.searchMatches,
      input.settlementEnvironmentIds,
      input.snoozeEnvironmentIds,
      input.queuedThreadKeys,
      input.settledLimit,
      input.pageProjectThreads,
      input.now,
      workingShelfEnabled,
      input.workingShelfExpanded,
      inbox.returnedAt,
      inbox.isWorking,
      input.snoozedShelfExpanded,
      input.settledShelfExpanded,
      input.selectedThreadKey,
      hiddenBotThreadKeys,
      launchOwners,
      launchGroups.state,
      input.launchUnsent,
      input.launchHostTotal,
      input.launchHostCrossMachine,
      activeLauncherRollup,
      expandedLauncherQuery.children,
      reorderExcludedKeys,
      priority.holds,
      priority.releases,
      isListed,
      unloadedCount,
      scopes,
      rustPage,
      threadByKey,
    ],
  );
  // oxlint-disable-next-line goat/react-effect-budget -- synchronize retained priority rows after rendering
  useEffect(() => {
    if (!rustCardQuery.isPending) {
      priority.observe(layout.priorityThreads);
    }
  }, [rustCardQuery.isPending, layout.priorityThreads, priority.holds]);
  useOlderSettledShelfGrowth(olderSettledShelf, layout.listedSettledThreads);
  // The shared excluded keys miss rows held in Priority; ordering leaves out every Priority row.
  const orderExcludedKeys = useMemo(
    () =>
      new Set([
        ...reorderExcludedKeys,
        ...(layout.priorityThreads ?? []).map((thread) => `${thread.environmentId}:${thread.id}`),
      ]),
    [reorderExcludedKeys, layout.priorityThreads],
  );
  // Up/down menu availability for every card, computed once per section per
  // rebuild (see computeThreadMoveAvailability): per-thread planner calls made
  // list construction quadratic, and this list rebuilds on every minute tick.
  const moveAvailability = useMemo(() => {
    const sectionAvailability = (section: "pinned" | "active") =>
      computeThreadMoveAvailability({
        allThreads: workingThreads,
        section,
        pendingOrder: input.pendingOrder,
        reorderableEnvironmentIds:
          section === "pinned" ? input.pinReorderEnvironmentIds : input.activeReorderEnvironmentIds,
        ordered: getThreadListV2OrderedSection({
          threads: workingThreads,
          section,
          pendingOrder: input.pendingOrder,
          now: input.now,
          settlementEnvironmentIds: input.settlementEnvironmentIds,
          snoozeEnvironmentIds: input.snoozeEnvironmentIds,
          queuedThreadKeys: input.queuedThreadKeys,
          hiddenBotThreadKeys,
          excludedThreadKeys: orderExcludedKeys,
        }),
      });
    return new Map([
      ...sectionAvailability("pinned"),
      ...(workingShelfEnabled ? [] : sectionAvailability("active")),
    ]);
  }, [
    workingThreads,
    input.pendingOrder,
    input.pinReorderEnvironmentIds,
    input.activeReorderEnvironmentIds,
    input.now,
    input.settlementEnvironmentIds,
    input.snoozeEnvironmentIds,
    input.queuedThreadKeys,
    hiddenBotThreadKeys,
    orderExcludedKeys,
    workingShelfEnabled,
  ]);

  useRevealLaunchGroups(launchGroups, layout.launchRevealKeys);
  const contentOnlyThreadKeys = useKeySet([...layout.contentOnlyThreadKeys].sort().join("\n"));
  const pendingTasks = useMemo(() => {
    const scopedProjectKeys =
      input.projectRefs == null
        ? null
        : new Set(
            input.projectRefs.map((ref) => scopedProjectKey(ref.environmentId, ref.projectId)),
          );
    const searchQuery = input.searchQuery.trim().toLocaleLowerCase();
    return input.pendingTasks.filter(
      (pendingTask) =>
        (input.environmentId === null || pendingTask.environmentId === input.environmentId) &&
        (scopedProjectKeys === null ||
          scopedProjectKeys.has(
            scopedProjectKey(pendingTask.environmentId, pendingTask.projectId),
          )) &&
        (searchQuery.length === 0 || pendingTask.title.toLocaleLowerCase().includes(searchQuery)),
    );
  }, [input.projectRefs, input.environmentId, input.searchQuery, input.pendingTasks]);
  const items = useMemo(
    () =>
      buildThreadListV2ListItems({
        items: layout.items,
        launchMarkers: layout.launchMarkers,
        pendingTasks,
        priorityCount: layout.priorityCount,
        priorityFoldedUnseen: layout.priorityFoldedUnseen,
        workingCount: layout.workingCount,
        workingShelfExpanded: input.workingShelfExpanded,
        workingShelfHeaderIndex: layout.workingShelfHeaderIndex,
        snoozedCount: layout.snoozedCount,
        snoozedShelfExpanded: input.snoozedShelfExpanded,
        snoozedShelfHeaderIndex: layout.snoozedShelfHeaderIndex,
        settledCount: layout.settledCount,
        settledShelfExpanded: input.settledShelfExpanded,
        settledShelfHeaderIndex: layout.settledShelfHeaderIndex,
        snoozeLabelNow: `${input.now.slice(0, 16)}:00.000Z`,
        snoozeEnvironmentIds: input.snoozeEnvironmentIds,
        queuedThreadKeys: input.queuedThreadKeys,
        moveAvailability,
        shelfPreferencesLoading: !input.shelfPreferencesLoaded,
        launchGroupsLoading: !launchGroups.loaded,
      }),
    [
      layout,
      pendingTasks,
      input.workingShelfExpanded,
      input.snoozedShelfExpanded,
      input.settledShelfExpanded,
      input.now,
      input.snoozeEnvironmentIds,
      input.queuedThreadKeys,
      moveAvailability,
      input.shelfPreferencesLoaded,
      launchGroups.loaded,
    ],
  );
  const routeAncestorKeys = layout.launchRouteAncestorKeys;
  return {
    layout,
    items,
    contentOnlyThreadKeys,
    olderSettledShelf,
    rustCardQuery,
    priorityRead: { release: priority.release, restore: priority.restore },
    launchGroups: {
      toggle: (parentKey: string, expanded: boolean) =>
        launchGroups.toggle(parentKey, expanded, routeAncestorKeys.includes(parentKey)),
      showAll: launchGroups.showAll,
      limits: launchGroups.state.limits,
    },
  };
}

/** The list's scope per environment: its projects there, or every project. */
function olderSettledScopes(input: {
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs: LayoutInput["projectRefs"];
  readonly settlementEnvironmentIds: ReadonlySet<EnvironmentId>;
}): ReadonlyArray<OlderSettledScope> {
  const environmentIds =
    input.environmentId === null ? [...input.settlementEnvironmentIds] : [input.environmentId];
  return environmentIds.flatMap((environmentId): ReadonlyArray<OlderSettledScope> => {
    if (input.projectRefs == null) return [{ environmentId, projectIds: null }];
    const projectIds = input.projectRefs.flatMap((ref) =>
      ref.environmentId === environmentId ? [ref.projectId] : [],
    );
    return projectIds.length === 0 ? [] : [{ environmentId, projectIds }];
  });
}
