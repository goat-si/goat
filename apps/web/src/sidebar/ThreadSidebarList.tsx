// GOAT 2 seam (lane F, wp8 / thread sidebar, structure/72): the thread sidebar's list drawn with v1's SortableThreadRow,
// SidebarLaunchGroup, Priority holds, Snoozed & Threads shelves, and createSidebarListMotion. Cards become v1 shells in cardShell.ts.
import { cloudCode, cloudRowOrigin } from "../cloud-agents/cloudSidebarCode.ts";
import { cardProjectLabel } from "@goat2/contracts-rs";
import { projectOf, pruneProjectCache } from "./sidebarProjectCache.ts";
import { useLaunchRows } from "./useProjectLaunchFold.ts";
import { heldUnreadOf, heldUnreadUnder, readHeldUnread } from "./heldLaunches.ts";
import { useListProps, type ShownProps } from "./useSidebarListProps.ts";
import { runPriorityRead } from "./runPriorityRead.ts";
import { useSidebarRowActions } from "./useSidebarRowActions.ts";
export { VISIBLE_CARDS_INTERVAL_MS } from "./useSidebarListProps.ts";
import { goat2PerfHook } from "../host/perfHook.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { cardRunGoing } from "../host/cardSelectors.ts";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { Fragment, memo, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { usePublishFoldedOutOfSight } from "./useFoldedOutOfSight.ts";
import { useThreadParent } from "./useThreadParent.tsx";
import { usePinnedRowsDnd } from "./usePinnedRowsDnd.ts";
import { DndContext, type DragEndEvent, type DragStartEvent } from "@dnd-kit/core";
import { SortableContext, arrayMove, verticalListSortingStrategy } from "@dnd-kit/sortable";
import { restrictToFirstScrollableAncestor, restrictToVerticalAxis } from "@dnd-kit/modifiers";
import type { ScopedThreadRef } from "@goat2/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { foldedUnseenUnder, launchRootKey, liftedChildAttention } from "@goat2/client/runtime/state/launchFold";
import { resolveThreadPriorityRank, selectPriorityClear, selectPriorityMarkReadTargets, withFoldedUnseen, type ThreadPriorityRank, type ThreadPriorityReadPlan } from "@goat2/client/runtime/state/threadListPriority";
import { SidebarSearchResultRow, SortableThreadRow, ThreadRenameInput } from "../components/sidebar/SidebarThreadRow.tsx";
import { SidebarOpenSubagent } from "../components/sidebar/SidebarOpenSubagent.tsx";
import { createLaunchScrollAnchor } from "./launchScrollAnchor.ts";
import { heldPinOrder } from "./heldPinOrder.ts";
export { heldPinOrder };
import { useSidebarLaunchGroups } from "./useSidebarLaunchGroups.ts";
import { planPinnedReorder } from "@goat2/client/thread-sort";
import { snoozeWakeLabel, type SnoozePreset } from "@goat2/client/snooze-presets";
import { nextShownOrder, threadSearchMatchKey, threadSearchSubject, type ShownOrder } from "~/threads/threadSearch.ts";
import { foldSearchQuery } from "@goat2/client/runtime/shared/paletteSearch";
import { rankMessageMatches } from "@goat2/client/runtime/shared/paletteRanking";
import { useSettledPaging } from "./useSettledPaging.tsx";
import { FillWindow, pageScope, useProjectBudgets, useSidebarLaunchPages, useSidebarPages } from "./sidebarPaging.tsx";
import { SidebarSectionHeader } from "../components/sidebar/SidebarListMarkers.tsx";
import { SidebarPriorityHeader } from "../components/sidebar/SidebarPriorityHeader.tsx";
import { searchSidebarThreads, type SidebarSection } from "../components/Sidebar.logic.ts";
import { completeSidebarRouteReveal, resolveSidebarRouteReveal } from "../components/sidebar/routeReveal.ts";
import { findForMessageMatch } from "../components/chat/threadFindStore.ts";
import { selectProjectGroupingSettings } from "@goat2/client/runtime/state/projectGrouping";
import { usePagedThreadSearch } from "./usePagedThreadSearch.ts";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { openOrchestrationBoard, useKeptThreadGroups } from "../features/orchestration/index.ts";
import { DeferredTopSectionDialog } from "../orchestration/lazy.ts";
import { OrchestrationBoardHost } from "../orchestration/OrchestrationBoardHost.tsx";
import { DeferredSidebarSearchResults, activeResultIndex, clearThreadSidebarScope, openSidebarSearchResult, publishThreadSidebarResults, setThreadSidebarHighlight, setThreadSidebarScopeKeys, threadSidebarRouteReveal, useThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { admittedLocalThreadKeysOf, environmentProjectsOf, remoteCardGroupOf, remoteScopedProjectKeysOf, rowProjectOf, scopedProjectIdsOf, scopedProjectKeysOf, sidebarProjectGroupsOf, sidebarProjectLookupOf } from "./sidebarProjects.ts";
import { createSidebarListMotion } from "../components/Sidebar.motion.ts";
import { SidebarPointerSensor } from "../components/Sidebar.pointer.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardEnvironmentId, cardShell, effectiveWokeAt, resolveCardWokeAt, type Goat2EnvironmentThreadShell, type Goat2SidebarCard } from "./cardShell.ts";
import { uiStateActions, useUiStateStore } from "../uiStateStore.ts";
import { useLaunchControls } from "./Goat2SidebarLaunchGroup.tsx";
import { deriveSidebarPartition, deriveSidebarShells, type SidebarPartitionResult } from "./sidebarPartitionCache.ts";
import { resolveSidebarRowVariant, useEffectiveSidebarRows } from "./sidebarRowLayout.ts";
import { InThreadSidebar } from "./inThreadSidebar.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { CustomSnoozeDialogHost } from "../components/CustomSnoozeDialogHost.tsx";
import { TooltipProvider } from "../components/ui/tooltip.tsx";
import { useClientSettings } from "../hooks/useSettings.ts";
import { useNavigate } from "../npm-shims/tanstack-react-router";
import { hasThreadsBelow } from "./threadCleanupStore.ts";
import { delegatedChildMenuItems, openSidebarThreadMenu, pinnedReorderAllowed, stopDelegatedChildThread } from "./threadMenu.ts";
import { useRemoteThreadCommandsFlag } from "../host/remoteThreadCommands.ts";
import { openSubagent } from "./subagentIndex.ts";
import { ThreadSidebarProjectsView } from "./ThreadSidebarProjectsView.tsx";
import { SidebarOrganizeRow, SidebarOrganizeUiScope } from "./SidebarOrganizePopover.tsx";
import { DeferredSidebarArchivedView, DeferredSidebarFlatView, DeferredSidebarStatusView } from "./deferredGroupedViews.ts";
import { useStatusFleet } from "./sidebarLiveHeads.ts";
import { resolveSidebarGroupMode, useSidebarArchivedOnly, useSidebarExtraGroupMode } from "./sidebarOrganizeState.ts";
import { SidebarRowItem } from "./SidebarRowItem.tsx";
import { SidebarThreadUndoNotice } from "../components/sidebar/SidebarThreadUndoNotice.tsx";
import { buildSidebarVirtualItems, providerEntriesOf, SECTION_INITIAL_COUNT, SECTION_PAGE_COUNT, ShowMoreRow, SIDEBAR_VIRTUALIZE_THRESHOLD, SidebarSnoozedRow, ThreadSidebarVirtualList, topOfPinnedRunOrderKey, virtualItemsAreEqual, windowRows, type Goat2SidebarProvider, type SidebarVirtualModel } from "./ThreadSidebarVirtualList.tsx";
import { useWebT } from "../i18n/index.ts";
export { SECTION_INITIAL_COUNT, SECTION_PAGE_COUNT, SIDEBAR_VIRTUALIZE_THRESHOLD, topOfPinnedRunOrderKey, windowRows, type Goat2SidebarProvider };
import { jobsCode } from "../external-jobs/jobsCode.ts";
import { jobCardId } from "../external-jobs/model.ts";
import { SidebarEmptyList } from "./SidebarEmptyList.tsx";
import "./sidebar.css";

const DND_MODIFIERS = [restrictToVerticalAxis, restrictToFirstScrollableAncestor];

/** How long a taken pinned drop holds its order for cards that never carry its keys (review cc-03 P3). */
const PIN_DROP_SETTLE_MS = 10_000;

/** A pinned drop still being written (v1 optimisticDrop): the shown order and the keys it writes. */
interface PinDrop { readonly order: ReadonlyArray<string>; readonly assigned: ReadonlyMap<string, string>; }

export interface ThreadSidebarListProps {
  readonly cards: Readonly<Record<string, Goat2SidebarCard>>;
  readonly activeThreadId: string | null;
  /** The external job open in the main pane, and what a press on a job row does (external-jobs/). */
  readonly openJobId?: string | null;
  readonly onOpenJob?: (jobId: string) => void;
  readonly foldOpen: boolean;
  readonly onFoldOpenChange: (open: boolean) => void;
  readonly snoozedOpen: boolean;
  readonly onSnoozedOpenChange: (open: boolean) => void;
  readonly onOpenThread: (threadId: string) => void;
  readonly onPin: (threadId: string, orderKey: string | null) => void;
  readonly onUnpin: (threadId: string) => void;
  readonly onReorderPinned: (threadId: string, orderKey: string) => Promise<boolean>;
  readonly onRename: (threadId: string, title: string) => void;
  readonly onSettle: (threadId: string) => void;
  readonly onUnsettle: (threadId: string) => void;
  readonly onSnooze: (threadId: string, snoozedUntil: string) => void;
  readonly onUnsnooze: (threadId: string) => void;
  readonly onSetAutoSettle: (threadId: string, enabled: boolean) => void;
  readonly onArchive: (threadId: string) => void;
  readonly onRegenerateTitle: (threadId: string) => void;
  readonly onDelete: (threadId: string) => void;
  readonly onOpenProjectSettings?: (projectId: string | null) => void;
  readonly onNewThreadInProject?: (projectId: string | null, logicalProjectKey: string) => void;
  readonly onAddProject?: () => void;
  readonly onError: (message: string) => void;
  readonly onMarkThreadsRead: (threadIds: readonly string[]) => Promise<ReadonlySet<string>>;
  readonly onMarkUnread?: ((threadId: string) => void) | undefined;
  readonly providers: ReadonlyArray<Goat2SidebarProvider> | null;
  readonly projects?: ReadonlyArray<WireProject>;
  readonly sidebarView?: "activity" | "projects" | undefined;
}

// Keys and own ranks per shell object (shells are cached per card, so an unchanged card keeps both): the list derives
// them for every thread on every update, and 10,000 threads made that a large share of each commit (mesh-30).
const keyCache = new WeakMap<object, string>();
const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => {
  const hit = keyCache.get(thread);
  if (hit !== undefined) return hit;
  const key = scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
  keyCache.set(thread, key);
  return key;
};
const rankCache = new WeakMap<object, ThreadPriorityRank | null>();
const markableCache = new WeakMap<object, boolean>();
const clearableCache = new WeakMap<object, { readonly attention: ReturnType<typeof liftedChildAttention>; readonly yes: boolean }>();
const ownRank = (thread: Goat2EnvironmentThreadShell): ThreadPriorityRank | null => { // no snooze: never woke (resolveCardWokeAt), no clock read
  const cached = rankCache.get(thread); // the cache holds a rank or null, never undefined
  if (cached !== undefined && ((thread.snoozedUntil == null && !(thread as { readonly lastSnoozeWakeAt?: string | null }).lastSnoozeWakeAt) || resolveCardWokeAt(thread, new Date().toISOString()) === null)) return cached;
  const rank = resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false });
  rankCache.set(thread, rank);
  return rank;
};
const ACK_WOKE = (threadRef: ScopedThreadRef, visitedAt: string) => {
  uiStateActions.markThreadVisited(scopedThreadKey(threadRef), visitedAt);
};

let sidebarCommits = 0;
// A module counter bumped in a module function: React Compiler cannot compile an update of a global.
const nextSidebarCommit = () => ++sidebarCommits;
const noop = () => {};
const returnFalse = () => false;
const threadIdOf = (ref: ScopedThreadRef) => ref.threadId as string;
const NO_PROJECTS: ReadonlyArray<WireProject> = [];

export function ThreadSidebarList(props: ThreadSidebarListProps) {
  return <ThreadSidebarListShown {...useListProps(props)} />;
}

const ThreadSidebarListShown = memo(function ThreadSidebarListShown(props: ShownProps) {
  const { cards, activeThreadId, localNodeId } = props;
  const tl = useWebT();
  const { layout: rowLayout, detailLine, slots: rowSlots } = useEffectiveSidebarRows();
  const openedChild = openSubagent(cards, activeThreadId);
  const openChildShell = openedChild ? cardShell(openedChild.child, cards, localNodeId) : null;
  const shellsData = deriveSidebarShells(cards, keyOf, { localNodeId });
  const { shells, cardByKey, shellByKey, remoteHues } = shellsData;
  // mesh-30 (PRD perf.md #14, test-only): the commit that rendered this card map, with how many cards it shows: every
  // thread it lists, as a row or inside a fold's or the settled shelf's count (its shells; side chats live in their main
  // thread), so the gate can time cards on screen (host/perfHook.ts; nothing runs without the measuring page's hook).
  useLayoutEffect(() => {
    goat2PerfHook()?.("cards_committed", { cards: shells.length, commit: nextSidebarCommit() });
    if (shellsData.delta === undefined) pruneProjectCache(cards, tl("sidebar.projects.noProject"), (card) => card.engine.cwd);
  }, [cards, shellsData.delta, tl]);
  const routeOwnerId = openedChild?.ownerId ?? activeThreadId;
  const activeCard = routeOwnerId ? cards[routeOwnerId] : undefined;
  const activeKey = activeCard ? scopedThreadKey(scopeThreadRef(cardEnvironmentId(activeCard), activeCard.id as never)) : null;
  const selectedCard = activeThreadId ? cards[activeThreadId] : undefined;
  const selectedKey = selectedCard ? scopedThreadKey(scopeThreadRef(cardEnvironmentId(selectedCard), selectedCard.id as never)) : null;
  // The header's project scope (v1 projectScopeKeys) arranges finished history; active work stays listed
  // (v1 isInSidebarProjectScope). Search combines v1's title matches with live host message matches (Sidebar.tsx:972-978, 1095-1140).
  const search = useThreadSidebarSearch();
  // The archived view searches archived titles itself, so the live list does not search while it is open.
  const archivedOnly = useSidebarArchivedOnly();
  const isSearching = !archivedOnly && search.query.trim().length > 0;
  const [shownMessageOrder, setShownMessageOrder] = useState<ShownOrder | null>(null);
  const hostClient = useOptionalHostClient();
  const threadParent = useThreadParent(hostClient, cards, cardByKey, localNodeId, props.onError, props.onOpenThread);
  const pager = hostClient?.projectPages;
  const pages = useSidebarPages(pager);
  const launchPages = useSidebarLaunchPages(pager);
  const heldUnread = heldUnreadOf(launchPages);
  const budgets = useProjectBudgets();
  const threadGroups = useKeptThreadGroups(hostClient); // P15-6 (#5498): projects view sections, "Move to section"
  const projectGroupingSettings = useClientSettings(selectProjectGroupingSettings);
  const projectSortOrder = useClientSettings((s) => s.sidebarProjectSortOrder);
  const sidebarThreadSortOrder = useClientSettings((s) => s.sidebarThreadSortOrder);
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const projectsSidebarEnabled = useClientSettings((s) => s.projectsSidebarEnabled);
  const extraGroupMode = useSidebarExtraGroupMode();
  const baseSidebarView = props.sidebarView ?? (projectsSidebarEnabled ? "projects" : "activity");
  const effectiveGroupMode = resolveSidebarGroupMode(baseSidebarView === "projects", extraGroupMode);
  const isGroupedNonActivity = effectiveGroupMode !== "goat";
  const hostProjects = environmentProjectsOf(props.projects ?? NO_PROJECTS);
  const projectGroups = sidebarProjectGroupsOf(hostProjects, {
    grouping: projectGroupingSettings,
    sortOrder: projectSortOrder,
    cards,
  });
  const projectLookup = sidebarProjectLookupOf(hostProjects, projectGroups);
  // Threads on other machines and local project-less repo matches join the scope of the project they show under.
  const baseScopedKeys = scopedProjectKeysOf(projectGroups, search.scopeKeys);
  const chosenKeys = remoteScopedProjectKeysOf(baseScopedKeys, projectGroups, shellsData.shells, cardByKey, keyOf, projectGroupingSettings);
  const chosenAdmitted = admittedLocalThreadKeysOf(baseScopedKeys, projectGroups, shellsData.shells, cardByKey, keyOf, projectGroupingSettings);
  const rowProject = (thread: EnvironmentThreadShell, card: Goat2SidebarCard) => {
    const remoteRef = card.machine ? remoteCardGroupOf(card, projectGroups, projectGroupingSettings)?.memberProjectRefs[0] : undefined;
    const projectDisplayName = cardProjectLabel(card);
    return rowProjectOf(projectLookup, remoteRef?.environmentId ?? thread.environmentId, remoteRef ? remoteRef.projectId : card.machine ? null : card.projectId ?? null, {
      project: projectOf(card, projectDisplayName || tl("sidebar.projects.noProject"), card.engine.cwd),
      projectDisplayName,
    });
  };
  const { widensScope } = useRenderPhase(() => resolveSidebarRouteReveal({
    reveal: threadSidebarRouteReveal, routeKey: activeKey, isSearching, scopedProjectKeys: chosenKeys, admittedThreadKeys: chosenAdmitted, findThread: (key) => shellByKey.get(key),
  }));
  const scopedKeys = widensScope ? null : chosenKeys;
  const admittedThreadKeys = widensScope ? null : chosenAdmitted;
  // FLEET-WIRE-1/3 (#4495, #4502): the status view's host counts and other machines' live head rows, over the whole list
  // only: a project scope narrows the rows, the host counts its whole machine and a live head carries no project.
  const { hostCountedMachines, liveHeadRows } = useStatusFleet(effectiveGroupMode === "status" && scopedKeys === null ? hostClient : null, cards);
  const projectScopeKey = scopedKeys === null ? null : JSON.stringify([[...scopedKeys].sort(), admittedThreadKeys ? [...admittedThreadKeys].sort() : []]);
  const scopedProjectIds = widensScope ? undefined : scopedProjectIdsOf(projectGroups, search.scopeKeys);
  const memberPages = scopedKeys === null ? pages : pages.filter(page => scopedKeys.has(pageScope(page)));
  const launchHeld = pager?.foldJobs === true || launchPages.some((page) => page.remaining > 0);
  const threadSearch = usePagedThreadSearch(memberPages.some((page) => page.remaining > 0) || launchHeld ? pager : undefined,
    archivedOnly ? "" : search.query, scopedProjectIds, memberPages, shellsData.shells, scopedKeys, launchHeld);
  useEffect(() => { if (widensScope) clearThreadSidebarScope(); }, [widensScope]);
  // The reveal is spent once the open thread is listed (v1 completes it when the open row mounts), so a scope the person
  // chooses afterwards is never widened again by the same route; a route whose card has not arrived yet keeps it pending.
  useEffect(() => {
    if (isSearching || threadSidebarRouteReveal.pendingKey !== activeKey) return;
    if (activeKey !== null && shellByKey.has(activeKey)) completeSidebarRouteReveal(threadSidebarRouteReveal);
  });
  // Reading a Priority row keeps it there while the list stays mounted (v1 holds); Mark all read and Clear read
  // release rows (v1 markPriorityRead); a released row that ranks again can be held again.
  const holds = useRef(new Map<string, EnvironmentThreadShell["settledOverride"]>());
  const releasedKeys = useRef(new Set<string>());
  const [pinDrop, setPinDrop] = useState<PinDrop | null>(null);
  // Rows a read plan released stay released until every read of that plan has settled (their folded children may still
  // rank them while being read); a failed read restores its row through markPriorityRead.
  const releasingKeys = useRef(new Map<string, number>());
  const [releaseVersion, setReleaseVersion] = useState(0);
  const partitionCacheRef = useRef<SidebarPartitionResult | null>(null);

  // The partition reuses the previous one and the hold refs, and reads the clock: derived on every render, as before
  // this component compiled.
  const partition = useRenderPhase(() => {
    const next = deriveSidebarPartition({
      previous: partitionCacheRef.current,
      shellsData,
      scopedKeys, admittedThreadKeys,
      projectScopeKey,
      sidebarThreadSortOrder,
      releaseVersion,
      heldUnread,
      holds,
      releasedKeys,
      releasingKeys,
      keyOf,
      ownRank,
    });
    partitionCacheRef.current = next;
    return next;
  });

  const {
    now, nowMs, visible, attentionByOwnerKey, sectionByKey,
    priorityRows, sortedPins, snoozedRows, activeRows, threads, urgentKeys,
  } = partition;
  const launchRows = useLaunchRows(partition, effectiveGroupMode === "project" && !isSearching && !archivedOnly, cardByKey, keyOf, pager, launchPages);
  const { fold, launchSummaryByParentKey } = launchRows;
  const childAttentionOf = (key: string) => attentionByOwnerKey.get(key) ?? liftedChildAttention(fold.liftByKey.get(key));
  const activeRootKey = launchRootKey(fold, activeKey);

  const threadByMatchKey = isSearching
    ? new Map(
        visible.map((thread) => [
          threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
          thread,
        ] as const),
      )
    : new Map<string, EnvironmentThreadShell>();
  const rankedServerMatches =
    !isSearching || threadSearch.matches.length === 0
      ? []
      : rankMessageMatches(
          threadSearch.matches,
          (match) => {
            const thread = threadByMatchKey.get(threadSearchMatchKey(match));
            return thread ? threadSearchSubject(thread, null) : undefined;
          },
          foldSearchQuery(search.query),
          nowMs,
          { picks: false },
        );
  const serverMatchByKey = new Map(
    rankedServerMatches.map((match) => [threadSearchMatchKey(match), match] as const),
  );
  const messageOrder = nextShownOrder(
    shownMessageOrder,
    threadSearch.query,
    [...serverMatchByKey.keys()],
    Number.POSITIVE_INFINITY,
  );
  if (messageOrder !== shownMessageOrder) setShownMessageOrder(messageOrder);
  const { titleMatches: threadTitleResults, contentMatches: threadContentResults } = isSearching
    ? searchSidebarThreads(visible, search.query, new Set(messageOrder.keys))
    : { titleMatches: [], contentMatches: [] };
  const searchResults = isSearching ? [...threadTitleResults, ...threadContentResults] : [];
  // v1 Sidebar.tsx:1127-1137: only rows listed for their messages show a message excerpt.
  const threadSearchMatchByKey = new Map(
    threadContentResults.flatMap((thread) => {
      const matchKey = threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id });
      const match = serverMatchByKey.get(matchKey);
      return match ? [[matchKey, match] as const] : [];
    }),
  );
  const openKeyOf = (thread: EnvironmentThreadShell) => threadKey(thread.id as string, cardByKey.get(keyOf(thread))?.machine);
  const searchResultIds = searchResults.map(openKeyOf);
  const searchResultFinds = new Map(
    threadContentResults.flatMap((thread) => {
      const match = threadSearchMatchByKey.get(threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }));
      return match ? [[openKeyOf(thread), findForMessageMatch(match, threadSearch.query)] as const] : [];
    }),
  );
  const searchResultsKey = `${searchResultIds.join("\n")}\0${threadSearch.query}\0${[...searchResultFinds.entries()].map(([id, f]) => `${id}:${f.query}:${f.start?.entryId ?? ""}`).join("|")}`;
  useLayoutEffect(() => { if (!archivedOnly) publishThreadSidebarResults(searchResultIds, searchResultFinds); }, [searchResultsKey, archivedOnly]);

  // Grouped views without a Priority section (Project, Status, None) isolate ALL non-snoozed pinned roots into Pinned
  // via partition.allSortedPins (maintained incrementally in sidebarPartitionCache.ts with O(1) read here).
  const activeSortedPins = isGroupedNonActivity ? partition.allSortedPins : sortedPins;
  // v1 setOptimisticDrop (Sidebar.tsx:1840-1858): a dropped order holds until every written key is on its card (or
  // the thread left Pinned), and drops back when a write is refused.
  const pinDropLanded =
    pinDrop !== null &&
    [...pinDrop.assigned].every(([key, orderKey]) => {
      const row = activeSortedPins.find((thread) => keyOf(thread) === key);
      return row === undefined || row.pinOrderKey === orderKey;
    });
  const pinnedRows = pinDrop !== null && !pinDropLanded ? heldPinOrder(activeSortedPins, pinDrop.order) : activeSortedPins;
  // v1 Sidebar.tsx:467-469: a closed shelf still lists the open thread.
  const visibleSnoozed = props.snoozedOpen ? snoozedRows : snoozedRows.filter((thread) => keyOf(thread) === activeRootKey);

  const shelf = useSettledPaging({
    threads, fold, activeRootKey, projectScopeKey, scopedKeys, open: props.foldOpen,
    enabled: !isSearching && !archivedOnly && !isGroupedNonActivity, pages, pager, sort: sidebarThreadSortOrder,
  });
  const [priorityCount, setPriorityCount] = useState(SECTION_INITIAL_COUNT);
  const [pinnedCount, setPinnedCount] = useState(SECTION_INITIAL_COUNT);
  const [draggingPinKey, setDraggingPinKey] = useState<string | null>(null);
  // v1 Sidebar.tsx:1461-1469: while a pinned row's drag is past the list's edge it carries its thread (the ghost) and
  // every row drops its sort transform.
  const [pinContextDrag, setPinContextDrag] = useState(false);
  const settledOrder = props.foldOpen ? shelf.listed : shelf.rendered;
  const { groups, remaining, summaries, jobs } = useSidebarLaunchGroups({ client: hostClient, fold, launchSummaryByParentKey, activeKey, cardByKey, held: launchRows });
  const shownChildrenOf = groups.shownChildren;
  // PERF-P0-05: the launched threads folded out of sight keep the cards the list has through their routine frames.
  usePublishFoldedOutOfSight({ roots: fold.roots, childrenByParentKey: fold.childrenByParentKey, isExpanded: groups.isExpanded, shownChildrenOf, keyOf, machineOf: (key) => cardByKey.get(key)?.machine, searching: isSearching });
  const foldedSectionOf = (child: EnvironmentThreadShell): SidebarSection => {
    const childCard = cardByKey.get(keyOf(child));
    return childCard !== undefined && cardSnoozed(childCard, nowMs) ? "snoozed" : child.pinnedAt != null ? "pinned" : ownRank(child) !== null ? "priority" : "settled";
  };
  // Skip building even a candidate if the fully expanded forest would fit.
  const rootCount = priorityRows.length + pinnedRows.length + activeRows.length + visibleSnoozed.length + settledOrder.length;
  const candidate = !isSearching && !archivedOnly && !isGroupedNonActivity && rootCount + fold.folded.length >= SIDEBAR_VIRTUALIZE_THRESHOLD
    ? buildSidebarVirtualItems({
        priorityRows, pinnedRows, activeRows, snoozedRows, visibleSnoozed,
        snoozedOpen: props.snoozedOpen,
        settledRows: shelf.rendered, settledControls: shelf.controls, settledOrder,
        settledCount: shelf.count, foldOpen: props.foldOpen, keyOf, openKey: openKeyOf,
        launch: { layout: rowLayout, childrenByParentKey: fold.childrenByParentKey, shownChildren: shownChildrenOf, sectionOf: foldedSectionOf, remaining, isExpanded: groups.isExpanded, pageOf: (key) => summaries.get(key)?.page },
        isUnread: (key) => cardByKey.get(key)?.unread === true,
      })
    : null;
  const previousVirtualModel = useRef<SidebarVirtualModel | null>(null);
  const virtualModel = useRenderPhase(() => {
    const next = candidate && candidate.orderedThreadIds.length >= SIDEBAR_VIRTUALIZE_THRESHOLD ? candidate : null;
    const previous = previousVirtualModel.current;
    if (next && previous && next.items.length === previous.items.length && next.items.every((item, index) => { const old = previous.items[index]; return old !== undefined && virtualItemsAreEqual(old, item); }) && next.orderedThreadIds.every((id, index) => id === previous.orderedThreadIds[index])) return previous;
    previousVirtualModel.current = next;
    return next;
  });
  const virtualized = virtualModel !== null;
  const priorityWindow = windowRows(priorityRows, priorityCount, SECTION_PAGE_COUNT, keyOf, activeRootKey);
  const pinnedWindow = windowRows(pinnedRows, pinnedCount, SECTION_PAGE_COUNT, keyOf, activeRootKey);
  // A landed drop has nothing left to hold: let it go in the render that sees it land.
  if (pinDropLanded) setPinDrop(null);
  // One motion instance for the list's lifetime (declared before finishPinDrag, which releases it).
  const motion = useRef<ReturnType<typeof createSidebarListMotion> | null>(null);
  // v1 Sidebar.tsx:1428-1431 (modifiers); the pointer sensor's options are in usePinnedRowsDnd.
  const finishPinDrag = (started: boolean) => {
    if (started) motion.current?.release();
  };
  // The same keys keep the same sortable ids and collision function, and the sensors never change (PERF-P0-05):
  // dnd-kit's SortableContext and DndContext hand every row a new context value when any of them changes.
  const pinnedSortableKeys = (isGroupedNonActivity || virtualized ? pinnedRows : pinnedWindow.shown).map(keyOf).join("\n");
  const { dndSensors, pinnedSortable, pinnedCollision, threadContextDrag } = usePinnedRowsDnd(pinnedSortableKeys, finishPinDrag, setPinContextDrag);
  // v1 handleThreadDragStart (Sidebar.tsx:1607-1614): the context half learns the row and its list's edges. Every
  // sidebar view marks its list [data-goat2-thread-list]; the virtualized one scrolls inside it.
  const handlePinnedDragStart = (event: DragStartEvent) => {
    const key = String(event.active.id);
    setDraggingPinKey(key);
    const origin = event.activatorEvent.target instanceof Element ? event.activatorEvent.target : null;
    threadContextDrag.begin({ key, title: cardByKey.get(key)?.title ?? "", list: origin?.closest("[data-goat2-thread-list]") ?? null, origin });
  };
  const clearPinnedDrag = () => {
    setDraggingPinKey(null);
    setPinContextDrag(false);
  };
  // v1 handleThreadDragEnd, plan "reorder-pinned" (Sidebar.tsx:1796-1945, planPinnedReorder): the moved row gets a
  // key between its new neighbours, or the shown pins get spread keys when there is no room; the writes go one by one
  // and stop at the first refusal.
  const handlePinnedDragEnd = (event: DragEndEvent) => {
    clearPinnedDrag();
    const moved = String(event.active.id);
    const over = event.over === null ? null : String(event.over.id);
    if (over === null || over === moved || pinDrop !== null) return;
    const from = pinnedSortable.indexOf(moved);
    const to = pinnedSortable.indexOf(over);
    if (from < 0 || to < 0) return;
    const order = arrayMove(pinnedSortable, from, to);
    const keysById = new Map(pinnedRows.map((thread) => [keyOf(thread), thread.pinOrderKey ?? null]));
    const assignments = planPinnedReorder({ orderedIds: order, keysById, movedId: moved });
    if (assignments.length === 0 || !pinnedReorderAllowed(hostClient, assignments.map(({ id }) => cardByKey.get(id)?.machine))) return;
    // A remote pin is reordered on its machine by its machine-scoped key (host_status remoteMoreThreadCommands).
    const threadIdByKey = new Map(pinnedRows.map((thread) => [keyOf(thread), threadKey(thread.id, cardByKey.get(keyOf(thread))?.machine)]));
    const drop: PinDrop = { order, assigned: new Map(assignments.map(({ id, orderKey }) => [id, orderKey])) };
    setPinDrop(drop);
    void (async () => {
      for (const { id, orderKey } of assignments) {
        const threadId = threadIdByKey.get(id);
        if (threadId === undefined) continue;
        if (!(await props.onReorderPinned(threadId, orderKey))) {
          setPinDrop((current) => (current === drop ? null : current));
          return;
        }
      }
      // Every write was taken. If a card never carries its key (another screen reordered at the same time), the
      // held order lets go after a moment instead of holding the list, and every later drag, until a reload.
      setTimeout(() => setPinDrop((current) => (current === drop ? null : current)), PIN_DROP_SETTLE_MS);
    })();
  };

  const canStopTaskChild = (card: Goat2SidebarCard) => card.parent != null && card.fenced == null && card.workspace?.preparation !== "failed" && (card.status === "running" || card.status === "queued" || card.status === "needs_you");
  const navigate = useNavigate();
  // section: started from a top section row (#6109), whose own editor shows it instead of the project row's.
  const [renaming, setRenaming] = useState<{ key: string; title: string; section?: true } | null>(null);
  const forkingRef = useRef(false);
  const stoppingDelegatedChildKeyRef = useRef<string | null>(null);
  const [stoppingDelegatedChildKey, setStoppingDelegatedChildKey] = useState<string | null>(null);

  // v1 Sidebar.tsx:2331-2422 (onStopDelegatedChild / onDelegatedChildContextMenu).
  const delegatedChildKey = (ref: ScopedThreadRef) => threadKey(threadIdOf(ref),
    ref.environmentId === GOAT2_ENVIRONMENT_ID ? null : { nodeId: ref.environmentId });
  const stopDelegatedChild = (threadRef: ScopedThreadRef) => {
    const childId = delegatedChildKey(threadRef);
    const childCard = cards[childId];
    if (stoppingDelegatedChildKeyRef.current !== null || !childCard || !canStopTaskChild(childCard)) return;
    const key = scopedThreadKey(threadRef);
    stoppingDelegatedChildKeyRef.current = key;
    setStoppingDelegatedChildKey(key);
    void stopDelegatedChildThread({ client: hostClient, threadId: childId }).finally(() => {
      stoppingDelegatedChildKeyRef.current = null;
      setStoppingDelegatedChildKey(null);
    });
  };
  const openDelegatedChildMenu = (threadRef: ScopedThreadRef, position: { x: number; y: number }) => {
    const childCard = cards[delegatedChildKey(threadRef)];
    const childShell = childCard ? cardShell(childCard, cards, localNodeId) : null;
    if (!childShell || !childCard) return;
    const childOpenKey = threadKey(childCard.id, childCard.machine);
    const items = delegatedChildMenuItems(childShell, { isStopping: stoppingDelegatedChildKeyRef.current !== null, canStop: canStopTaskChild(childCard) });
    void showContextMenuFallback(items, position).then((picked) => {
      if (picked === "open") props.onOpenThread(childOpenKey);
      else if (picked === "stop") stopDelegatedChild(threadRef);
      else if (picked === "archive") props.onArchive(childOpenKey);
      else if (picked === "delete") props.onDelete(childOpenKey);
    });
  };
  const delegatedHandlersRef = useLatestRef({ stop: stopDelegatedChild, contextMenu: openDelegatedChildMenu });
  const [delegatedHandlers] = useState(() => ({
    stop: (ref: ScopedThreadRef) => delegatedHandlersRef.current.stop(ref),
    contextMenu: (ref: ScopedThreadRef, position: { x: number; y: number }) =>
      delegatedHandlersRef.current.contextMenu(ref, position),
  }));

  const openProjectSettings = (projectId: string | null) => {
    if (props.onOpenProjectSettings) props.onOpenProjectSettings(projectId);
    else void navigate({ to: "/settings/projects", search: projectId ? { projectId } : {} });
  };
  const [newSectionMember, setNewSectionMember] = useState<string | null>(null);
  const openMenu = (key: string, position: { x: number; y: number }, from: boolean | "section" = false) => {
    const card = cardByKey.get(key);
    if (!card) return;
    const job = jobs.active.find((entry) => jobCardId(entry.id) === card.id);
    if (job) return hostClient ? void jobsCode()?.openJobMenu({ client: hostClient, job, position, open: () => props.onOpenJob?.(job.id) }) : undefined;
    if (hostClient && cloudCode()?.openCloudMenu(hostClient, card, position, { ...props, shells, onRenameStart: () => setRenaming({ key, title: card.title, ...(from === "section" ? { section: true as const } : {}) }) })) return;
    openSidebarThreadMenu({
      card, position, fromSearch: from === true, isActiveThread: key === selectedKey, threadsBelow: hasThreadsBelow(card, cards), projectGroups, scopeKeys: search.scopeKeys,
      setScopeKeys: setThreadSidebarScopeKeys, hostClient, forkingRef,
      threadParent: threadParent.menu(key, card),
      onNewTopSection: setNewSectionMember,
      threadSections: threadGroups && hostClient ? { groups: threadGroups, port: hostClient } : null,
      onOpenThread: props.onOpenThread,
      pinOrderKey: () => topOfPinnedRunOrderKey(shells.filter((t) => t.pinnedAt != null).map((t) => t.pinOrderKey)),
      onPin: props.onPin, onUnpin: props.onUnpin, onSettle: props.onSettle, onUnsettle: props.onUnsettle,
      onSnooze: props.onSnooze, onUnsnooze: props.onUnsnooze, onSetAutoSettle: props.onSetAutoSettle,
      onRenameStart: () => setRenaming({ key, title: card.title, ...(from === "section" ? { section: true as const } : {}) }),
      onRegenerateTitle: props.onRegenerateTitle, onMarkUnread: props.onMarkUnread,
      onDelete: props.onDelete, onArchive: props.onArchive,
      onError: props.onError,
      onOpenProjectSettings: openProjectSettings,
    });
  };

  // Committed values for the stable row callbacks (handlers read them, never render).
  const cardByKeyRef = useLatestRef(cardByKey);
  const remoteCommandsRef = useLatestRef<boolean | null>(useRemoteThreadCommandsFlag());
  const openMenuRef = useLatestRef(openMenu);
  const { onOpenThread, onRename, onSettle, onUnsettle, onSnooze, onUnsnooze, onUnpin } = props;
  // Stable row callbacks (perf.md #12): useListProps already wraps props.on* stably, so memoized SortableThreadRow
  // instances keep referential equality across unrelated row updates instead of re-rendering every row per card frame.
  const handleOpenThreadRef = (ref: ScopedThreadRef) => {
    onOpenThread(threadKey(threadIdOf(ref), ref.environmentId === GOAT2_ENVIRONMENT_ID ? null : { nodeId: ref.environmentId }));
  };
  const { handleThreadClick, handleStartRename, handleCommitRename, handleRowContextMenu, handleSettle, handleUnsettle, handleSnooze, handleUnsnooze, handleUnpin } =
    useSidebarRowActions({ onOpenThread, onRename, onSettle, onUnsettle, onSnooze, onUnsnooze, onUnpin }, { cardByKeyRef, remoteCommandsRef, openMenuRef, setRenaming });
  const handleRenameTitleChange = (title: string) => setRenaming((r) => (r ? { ...r, title } : r));
  const handleCancelRename = () => setRenaming(null);
  const providerEntries = providerEntriesOf(props.providers);

  const PastJobs = jobsCode()?.PastExternalJobs;
  const { control, more } = useLaunchControls(summaries, groups, remaining);
  const renderRow = (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string, parentVariant?: "card" | "slim", depth = 0): ReactNode => {
    const rowVariant = resolveSidebarRowVariant(section, parentVariant, rowLayout);
    const key = keyOf(thread);
    // deriveSidebarShells files every shell's card under its key; a shell without one has nothing to show.
    const card = cardByKey.get(key);
    if (card === undefined) return null;
    const job = jobs.active.find((entry) => jobCardId(entry.id) === card.id);
    const jobUi = jobsCode();
    if (job && jobUi) {
      return (
        <jobUi.ExternalJobRow key={key} client={hostClient} job={job} thread={thread} card={card} rowKey={key} projectName={rowProject(thread, card).projectDisplayName || job.repo?.split("/").pop() || null}
          active={props.openJobId === job.id} slim={rowVariant === "slim"} detailLine={detailLine} navigationParent={parentKey} childAttention={childAttentionOf(key)}
          expanded={groups.isExpanded(key)} launchGroup={control(key, depth, virtualized ? undefined : (child) => renderRow(child, foldedSectionOf(child), key, rowVariant, depth + 1))}
          onOpen={() => props.onOpenJob?.(job.id)} onMenu={(position) => openMenu(key, position)} />
      );
    }
    const isSnoozed = cardSnoozed(card, nowMs);
    const variantAction = isSnoozed
      ? "unsnooze"
      : section === "settled" || thread.settledOverride === "settled"
        ? "unsettle"
        : "settle";
    // Only top-level pinned rows sort (v1 draggableThreadKeys); a launched child keeps its launcher's place.
    const reorderablePin = section === "pinned" && parentKey === undefined;
    const snoozeWakeLabelText = isSnoozed && thread.snoozedUntil != null
      ? snoozeWakeLabel(thread.snoozedUntil, { now })
      : null;
    return (
      <SidebarRowItem key={key} hoverCard={card} hoverKey={key} hoverDragging={draggingPinKey !== null} onOpenHoverThread={props.onOpenThread}
          sortableId={key}
          onThreadParentDrag={threadParent.drag}
          sortableDisabled={!reorderablePin}
          contextDrag={pinContextDrag}
          thread={thread}
          section={isSnoozed ? "snoozed" : section}
          reorderable={reorderablePin}
          dropPending={pinDrop !== null}
          openSubagent={openedChild?.ownerId === threadKey(card.id, card.machine) ? openChildShell : null}
          childAttention={childAttentionOf(key)}
          launchGroup={control(key, depth, virtualized ? undefined : (child) => renderRow(child, foldedSectionOf(child), key, rowVariant, depth + 1))}
          onOpenDelegatedChild={handleOpenThreadRef}
          onStopDelegatedChild={delegatedHandlers.stop}
          onDelegatedChildContextMenu={delegatedHandlers.contextMenu}
          isStoppingOpenSubagent={openedChild?.ownerId === threadKey(card.id, card.machine) && openChildShell !== null && stoppingDelegatedChildKey === keyOf(openChildShell)}
          variant={rowVariant}
          detailLine={detailLine && rowVariant === "card"}
          rowSlots={rowVariant === "card" ? rowSlots : undefined}
          navigationParent={parentKey ?? (section === "settled" || section === "snoozed" ? `shelf:${section}` : undefined)}
          variantAction={variantAction}
          settlementSupported={variantAction !== "settle" || !cardRunGoing(card)}
          snoozeSupported
          pinningSupported
          isPinned={thread.pinnedAt != null}
          dropVerb={null}
          dragOverPinned={false}
          sweepAction={null}
          snoozeWakeLabelText={snoozeWakeLabelText}
          wokeAt={resolveCardWokeAt(thread as Goat2EnvironmentThreadShell, now)}
          isActive={key === activeKey}
          isRouteThread={key === selectedKey}
          readOpensPullRequestsInRightPanel={returnFalse}
          jumpLabel={null}
          currentEnvironmentId={GOAT2_ENVIRONMENT_ID}
          environmentLabel={card.machine?.name ?? null}
          environmentHueClassName={remoteHues.hueFor(thread.environmentId)}
          environmentMachine="server"
          {...rowProject(thread, card)} {...cloudRowOrigin(card)}
          providerEntryByInstanceId={providerEntries}
          timestampFormat={timestampFormat}
          onThreadClick={handleThreadClick}
          onThreadActivate={handleOpenThreadRef}
          onStartRename={handleStartRename}
          onRenameTitleChange={handleRenameTitleChange}
          onCommitRename={handleCommitRename}
          onCancelRename={handleCancelRename}
          isRenaming={renaming?.key === key && !renaming.section}
          renamingTitle={renaming?.key === key && !renaming.section ? renaming.title : ""}
          onContextMenu={handleRowContextMenu}
          onSettle={handleSettle}
          onActionSweepStart={noop}
          onUnsettle={handleUnsettle}
          onSnooze={handleSnooze}
          onUnsnooze={handleUnsnooze}
          onUnpin={handleUnpin}
          onAcknowledgeWoke={ACK_WOKE}
        />
    );
  };

  const renderedRoots = [...priorityWindow.shown, ...pinnedWindow.shown, ...activeRows, ...shelf.rendered, ...visibleSnoozed];
  const itemsKey = renderedRoots.map(keyOf).join("\n") + (props.foldOpen ? "+" : "-");
  // One motion instance for the list's lifetime (a ref callback held in state: it reads only the anchor and the motion
  // ref, both fixed for the list's lifetime), so each update animates from the last layout.
  const [launchAnchor] = useState(createLaunchScrollAnchor);
  const [attachList] = useState(() => (node: HTMLUListElement | null) => {
    if (!node) return;
    launchAnchor.restorePlain(node);
    const created = createSidebarListMotion(node);
    motion.current = created;
    created.update(false);
    return () => {
      created.dispose();
      if (motion.current === created) motion.current = null;
    };
  });
  useLayoutEffect(() => {
    motion.current?.update(true);
  }, [itemsKey]);

  // v1 Priority read actions: the rows' own unread completions plus unread work folded under them. The plans are built
  // when the person picks an action; the header only asks whether each would do anything, row by row with v1's own
  // selectors, stopping at the first row that would (the full plans over thousands of rows on every update were a large
  // share of each commit, mesh-30).
  const withFolded = (plan: ThreadPriorityReadPlan<EnvironmentThreadShell>) =>
    withFoldedUnseen(plan, {
      rows: priorityRows,
      unseenUnder: (key) => foldedUnseenUnder(fold, key),
      canOperate: () => true,
      liftedOnly: (row) => ownRank(row) === null,
    });
  const markReadTargetsOf = (threads: readonly EnvironmentThreadShell[]) =>
    selectPriorityMarkReadTargets({ threads, localLastVisitedAtByKey: {}, canOperate: () => true });
  const wokeAtMapOf = (threads: readonly EnvironmentThreadShell[], visitedById: Readonly<Record<string, string>>) =>
    new Map(threads.map((row) => [keyOf(row), effectiveWokeAt(row as Goat2EnvironmentThreadShell, now, visitedById)]));
  const clearOf = (threads: readonly EnvironmentThreadShell[], visitedById: Readonly<Record<string, string>>) =>
    selectPriorityClear({
      threads,
      localLastVisitedAtByKey: {},
      wokeAtByKey: wokeAtMapOf(threads, visitedById),
      attentionByOwnerKey: new Map(threads.filter((row) => childAttentionOf(keyOf(row))).map((row) => [keyOf(row), true])),
      canOperate: () => true,
    });
  // A job's row stands for all its threads, loaded or not: the host marks them read in one call.
  const unreadJobRows = priorityRows.filter((row) => jobs.active.some((job) => job.counts.unread > 0 && jobCardId(job.id) === row.id));
  // Rows marked read leave Priority (a hold would keep them); a failed read restores its row.
  const markReadPlan = () => {
    const targets = [...markReadTargetsOf(priorityRows), ...unreadJobRows];
    return withFolded({ markRead: targets, releaseKeys: targets.map(keyOf) });
  };
  const clearPlan = () => withFolded(clearOf(priorityRows, useUiStateStore.getState().threadLastVisitedAtById));
  // withFoldedUnseen visits every row's folded unread work and releases a row held only by it, so: Mark all read does
  // something when a row is a target or has folded unread work; Clear read when a row is released or held only by it.
  const heldUnder = (row: EnvironmentThreadShell) => heldUnreadUnder(fold, heldUnread, keyOf(row), keyOf);
  const hasFoldedUnseen = (row: EnvironmentThreadShell) => foldedUnseenUnder(fold, keyOf(row)).length > 0 || heldUnder(row).length > 0;
  // Per row, cached by shell (and, for Clear read, the child-attention flag v1's plan reads): an unchanged row is not asked
  // again on the next update (mesh-30).
  const markable = (row: EnvironmentThreadShell) => {
    const hit = markableCache.get(row);
    if (hit !== undefined) return hit;
    const yes = markReadTargetsOf([row]).length > 0;
    markableCache.set(row, yes);
    return yes;
  };
  const clearable = (row: EnvironmentThreadShell) => {
    const attention = childAttentionOf(keyOf(row));
    const hit = clearableCache.get(row);
    if (hit !== undefined && hit.attention === attention) return hit.yes;
    const yes = clearOf([row], {}).releaseKeys.length > 0;
    clearableCache.set(row, { attention, yes });
    return yes;
  };
  const canMarkAllRead = unreadJobRows.length > 0 || priorityRows.some((row) => markable(row) || hasFoldedUnseen(row));
  const canClearRead = priorityRows.some((row) => clearable(row) || (hasFoldedUnseen(row) && ownRank(row) === null));
  const runRead = (base: ThreadPriorityReadPlan<EnvironmentThreadShell>) => {
    const heldRows = priorityRows.flatMap((row) => { const keys = heldUnder(row); return keys.length > 0 ? [{ row, key: keyOf(row), launchers: keys.flatMap((key) => cardByKey.get(key) ?? []) }] : []; });
    const plan = { ...base, releaseKeys: [...new Set([...base.releaseKeys, ...heldRows.flatMap(({ row, key }) => (ownRank(row) === null ? [key] : []))])] };
    runPriorityRead(plan, {
      releasingKeys: releasingKeys.current,
      releasedKeys: releasedKeys.current,
      ranks: () => partitionCacheRef.current?.rankOf,
      keyOf,
      storeKeyOf: (thread) => threadKey(thread.id as string, cardByKeyRef.current.get(keyOf(thread))?.machine),
      takePendingCards: props.takePendingCards,
      redraw: () => setReleaseVersion((v) => v + 1),
      markThreadsRead: props.onMarkThreadsRead,
    }, heldRows.length > 0 ? readHeldUnread(heldRows, pager, props.onMarkThreadsRead) : undefined);
  };
  // Unread is the --signal-unread dot (DESIGN.md §4.3); virtualized rows use data-goat2-unread in sidebar.css (O(1)),
  // grouped views emit bounded rules only for their windowed rows, and Activity non-virtualized mode checks only drawn rows.
  const unreadRules = (() => {
    if (archivedOnly || isGroupedNonActivity || virtualized) return "";
    const unreadKeys: string[] = [];
    const seen = new Set<string>();
    const visit = (thread: EnvironmentThreadShell) => {
      const key = keyOf(thread);
      if (seen.has(key)) return;
      seen.add(key);
      if (cardByKey.get(key)?.unread === true) unreadKeys.push(key);
      if (fold.childrenByParentKey.has(key) && groups.isExpanded(key)) {
        for (const child of shownChildrenOf(key)) visit(child);
      }
    };
    for (const root of renderedRoots) visit(root);
    if (unreadKeys.length === 0) return "";
    return unreadKeys
      .map((key) => ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(key) + '"] { --sidebar-unread-dot: block; }')
      .join("\n");
  })();
  const searchHighlightedIndex = activeResultIndex(search);
  const renderSearchResult = (thread: EnvironmentThreadShell, index: number) => {
    const key = keyOf(thread);
    const card = cardByKey.get(key);
    if (card === undefined) return null;
    return (
      <Fragment key={key}>
      <SidebarSearchResultRow
        isSettled={thread.pinnedAt == null && ownRank(thread) === null}
        thread={thread}
        {...rowProject(thread, card)} {...cloudRowOrigin(card)}
        environmentLabel={card.machine ? (card.machine.name.trim() || card.machine.nodeId) : null}
        environmentMachine="server"
        providerEntryByInstanceId={providerEntries}
        isHighlighted={searchHighlightedIndex === index}
        isRouteActive={key === activeKey}
        resultId={`sidebar-thread-search-result-${index}`}
        searchMatch={threadSearchMatchByKey.get(threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id })) ?? null}
        searchQuery={search.query}
        searchMatchQuery={threadSearch.query}
        onHighlight={() => setThreadSidebarHighlight(threadKey(thread.id as string, card.machine))}
        onSelect={() => openSidebarSearchResult(threadKey(thread.id as string, card.machine), props.onOpenThread, searchResultFinds.get(threadKey(thread.id as string, card.machine)) ?? null)}
        onContextMenu={(_ref, position) => openMenu(key, position, true)}
        onFileDropThreads={noop}
      />
      {!searchResults.some((t) => keyOf(t) === (openChildShell ? keyOf(openChildShell) : null)) && openedChild?.ownerId === threadKey(card.id, card.machine) && openChildShell ? <SidebarOpenSubagent thread={openChildShell} onOpen={handleOpenThreadRef} onStop={delegatedHandlers.stop} onContextMenu={delegatedHandlers.contextMenu} isStopping={stoppingDelegatedChildKey === keyOf(openChildShell)} /> : null}
      </Fragment>
    );
  };
  const usesOwnScroller = isSearching
    ? searchResults.length >= SIDEBAR_VIRTUALIZE_THRESHOLD
    : !archivedOnly && !isGroupedNonActivity && virtualModel !== null;
  const listContent = isSearching ? (
        <DeferredSidebarSearchResults
          searchResults={searchResults} titleTail={threadSearch.titleTail}
          keyOf={keyOf}
          highlightedIndex={searchHighlightedIndex}
          renderResult={renderSearchResult}
          extraData={{ searchHighlightedIndex, activeKey, query: search.query, matchQuery: threadSearch.query, searchResultsKey, providerEntries }}
          isPending={threadSearch.isPending}
          failed={threadSearch.failed}
          hasMore={threadSearch.hasMore}
          unavailableHosts={threadSearch.unavailableHosts}
          allHostsFailed={threadSearch.allHostsFailed}
          indexProgress={threadSearch.indexProgress}
          retryingHosts={threadSearch.retryingHosts}
          onRetryFailedPeers={threadSearch.retryFailedPeers}
          onRetryAll={threadSearch.retrySearch}
        />
      ) : (
      <SortableContext items={pinnedSortable} strategy={verticalListSortingStrategy}>
        {archivedOnly ? (
          <DeferredSidebarArchivedView
            hostClient={hostClient}
            fallbackCards={cards}
            activeThreadId={activeThreadId}
            scopedKeys={scopedKeys}
            projectLookup={projectLookup}
            sidebarThreadSortOrder={sidebarThreadSortOrder}
            query={search.query}
            highlightedIndex={activeResultIndex(search)}
            onOpenThread={props.onOpenThread}
            onError={props.onError}
          />
        ) : effectiveGroupMode === "project" ? (
          <ThreadSidebarProjectsView
            shortcutThreads={visible}
            shortcuts={{
              providers: providerEntries,
              projectName: (thread, card) => rowProject(thread, card).projectDisplayName,
              open: props.onOpenThread,
              menu: openMenu,
              renaming: renaming?.section ? renaming : null, childAttention: childAttentionOf,
              rename: { Input: ThreadRenameInput, change: handleRenameTitleChange, cancel: handleCancelRename, commit: (thread, title) => handleCommitRename(scopeThreadRef(thread.environmentId, thread.id), title) },
            }}
            pager={pager} pages={pages} budgets={budgets}
            roots={fold.roots}
            pinnedRows={pinnedRows}
            snoozedRows={snoozedRows}
            snoozedOpen={props.snoozedOpen}
            onSnoozedOpenChange={props.onSnoozedOpenChange}
            urgentKeys={urgentKeys}
            projectGroups={projectGroups}
            grouping={projectGroupingSettings}
            scopedKeys={scopedKeys}
            activeScopeKeys={search.scopeKeys}
            cardByKey={cardByKey}
            activeRootKey={activeRootKey}
            sidebarThreadSortOrder={sidebarThreadSortOrder}
            nowMs={nowMs}
            keyOf={keyOf}
            sectionOf={(thread) => sectionByKey.get(keyOf(thread)) ?? "settled"}
            renderRow={renderRow}
            onNewThreadInProject={props.onNewThreadInProject}
            onOpenProjectSettings={openProjectSettings}
            onAddProject={props.onAddProject}
            onError={props.onError}
            activeThreadId={activeThreadId}
            threadGroups={threadGroups}
            orchestration={hostClient}
            onOpenBoard={openOrchestrationBoard}
          />
        ) : effectiveGroupMode === "status" ? (
          <DeferredSidebarStatusView
            pager={pager} pages={memberPages}
            roots={fold.roots}
            pinnedRows={pinnedRows}
            snoozedRows={snoozedRows}
            snoozedOpen={props.snoozedOpen}
            onSnoozedOpenChange={props.onSnoozedOpenChange}
            rankOf={partition.rankOf}
            cardByKey={cardByKey}
            activeRootKey={activeRootKey}
            sidebarThreadSortOrder={sidebarThreadSortOrder}
            nowMs={nowMs}
            keyOf={keyOf}
            sectionOf={(thread) => sectionByKey.get(keyOf(thread)) ?? "settled"}
            renderRow={renderRow}
            hostCountedMachines={hostCountedMachines}
            liveHeadRows={liveHeadRows} onOpenLiveHead={props.onOpenThread} activeThreadKey={activeThreadId}
          />
        ) : effectiveGroupMode === "none" ? (
          <DeferredSidebarFlatView
            pager={pager} pages={memberPages}
            roots={fold.roots}
            pinnedRows={pinnedRows}
            snoozedRows={snoozedRows}
            snoozedOpen={props.snoozedOpen}
            onSnoozedOpenChange={props.onSnoozedOpenChange}
            rankOf={partition.rankOf}
            cardByKey={cardByKey}
            activeRootKey={activeRootKey}
            sidebarThreadSortOrder={sidebarThreadSortOrder}
            nowMs={nowMs}
            keyOf={keyOf}
            sectionOf={(thread) => sectionByKey.get(keyOf(thread)) ?? "settled"}
            renderRow={renderRow}
          />
        ) : virtualModel !== null ? (
          <ThreadSidebarVirtualList
            rowLayout={rowLayout}
            items={virtualModel.items}
            orderedThreadIds={virtualModel.orderedThreadIds}
            activeKey={activeKey}
            draggingPinKey={draggingPinKey}
            renamingKey={renaming?.key ?? null}
            canMarkAllRead={canMarkAllRead}
            onMarkAllRead={() => runRead(markReadPlan())}
            canClearRead={canClearRead}
            onClearRead={() => runRead(clearPlan())}
            onToggleSnoozed={() => props.onSnoozedOpenChange(!props.snoozedOpen)}
            onToggleFold={() => props.onFoldOpenChange(!props.foldOpen)}
            renderThreadRow={renderRow}
            launchAnchor={launchAnchor}
            onShowMore={more}
            extraData={{ rowLayout, detailLine, rowSlots, summaries, launchPages, openJobId: props.openJobId, activeKey, openedChildKey: openedChild ? threadKey(openedChild.child.id, openedChild.child.machine) : null, stoppingDelegatedChildKey, renaming, pinDrop, pinContextDrag, canMarkAllRead, canClearRead, providerEntries, timestampFormat, remoteHueKey: remoteHues.key }}
          />
        ) : (
        <ul ref={attachList} role="presentation" data-goat2-thread-list="" data-sidebar-view="activity" className="relative flex min-w-0 flex-1 flex-col gap-px px-1">
          {/* Pinned sits at the very top, BEFORE Priority (PRD §8.4). */}
          {pinnedRows.length > 0 ? (
            <li key="pinned-header" data-sidebar-unparent-target="" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2"><span className="text-xs font-medium text-sidebar-muted-foreground">{tl("sidebar.list.pinned")}</span></li>
          ) : null}
          {pinnedWindow.shown.map((thread) => renderRow(thread, "pinned"))}
          {pinnedWindow.hidden > 0 ? <ShowMoreRow id="pinned:more" count={pinnedWindow.next} onClick={() => setPinnedCount((n) => n + SECTION_PAGE_COUNT)} /> : null}
          {priorityRows.length > 0 ? (
            <SidebarPriorityHeader
              key="priority-header"
              count={priorityRows.length}
              canMarkAllRead={canMarkAllRead}
              onMarkAllRead={() => runRead(markReadPlan())}
              canClearRead={canClearRead}
              onClearRead={() => runRead(clearPlan())}
            />
          ) : null}
          {priorityWindow.shown.map((thread) => renderRow(thread, "priority"))}
          {priorityWindow.hidden > 0 ? <ShowMoreRow id="priority:more" count={priorityWindow.next} onClick={() => setPriorityCount((n) => n + SECTION_PAGE_COUNT)} /> : null}
          {activeRows.map((thread) => renderRow(thread, "active"))}
          <SidebarSectionHeader
            key="settled-shelf-header"
            marker="settled-header"
            className="mt-auto"
            hostsUndoNotice
            label={tl("sidebar.list.threads")}
            count={shelf.count}
            toggle={{ expanded: props.foldOpen, onToggle: () => props.onFoldOpenChange(!props.foldOpen) }}
          />
          {shelf.rendered.map((thread) => renderRow(thread, "settled"))}
          {shelf.controls}
          {snoozedRows.length > 0 ? (
            <SidebarSnoozedRow
              key="snoozed-shelf-header"
              count={snoozedRows.length}
              expanded={props.snoozedOpen}
              onToggle={() => props.onSnoozedOpenChange(!props.snoozedOpen)}
            />
          ) : null}
          {visibleSnoozed.map((thread) => renderRow(thread, "snoozed"))}
        </ul>
        )}
      </SortableContext>
      );
  return (
    <TooltipProvider delay={100} closeDelay={0} timeout={400}>
    <SidebarOrganizeUiScope>
    <InThreadSidebar value={true}>
    <FillWindow pager={pager} needed={shelf.needed} sort={sidebarThreadSortOrder} />
    <DndContext
      sensors={dndSensors}
      collisionDetection={pinnedCollision}
      modifiers={DND_MODIFIERS}
      autoScroll={SidebarPointerSensor.autoScrollOptions}
      onDragStart={handlePinnedDragStart}
      onDragCancel={clearPinnedDrag}
      onDragEnd={handlePinnedDragEnd}
    >
      {unreadRules ? <style data-goat2-unread-rows="">{unreadRules}</style> : null}
      {/* MUX-2: Sort/Filter lives in the Priority (N) header; a view without that header keeps it reachable here. */}
      {!isSearching && (archivedOnly || isGroupedNonActivity || priorityRows.length === 0) ? (
        <SidebarOrganizeRow
          label={archivedOnly ? tl("sidebar.organize.archivedOnly")
            : effectiveGroupMode === "goat" ? tl("ux.sidebar.priority", { count: 0 })
            : tl(effectiveGroupMode === "project" ? "sidebar.organize.group.project" : effectiveGroupMode === "status" ? "sidebar.organize.group.status" : "sidebar.organize.group.none")}
        />
      ) : null}
      {!isSearching && !archivedOnly && !isGroupedNonActivity && rootCount + shelf.count + snoozedRows.length === 0
        ? <SidebarEmptyList client={hostClient} /> : null}
      {usesOwnScroller ? (
        listContent
      ) : (
        <div
          data-thread-sidebar-scroll=""
          onClickCapture={(event) => launchAnchor.capture(event.target, event.currentTarget)}
          className="flex min-h-0 min-w-0 flex-1 flex-col overflow-x-hidden overflow-y-auto"
        >
          {listContent}
        </div>
      )}
    </DndContext>
    {isSearching || archivedOnly ? null : PastJobs ? <PastJobs client={hostClient} openJobId={props.openJobId ?? null} onOpenJob={(id) => props.onOpenJob?.(id)} /> : null}
    {isSearching || isGroupedNonActivity || archivedOnly ? <SidebarThreadUndoNotice className="mx-0.5 mt-1 shrink-0 bg-sidebar surface-grain" /> : null}
    {/* v1's Custom snooze dialog, mounted once for every sidebar row's context menu. */}
    <CustomSnoozeDialogHost />
    {threadParent.picker}
    {newSectionMember !== null && <DeferredTopSectionDialog member={newSectionMember} close={() => setNewSectionMember(null)} />}
    <OrchestrationBoardHost client={hostClient} onOpenThread={props.onOpenThread} onError={props.onError} />
    </InThreadSidebar>
    </SidebarOrganizeUiScope>
    </TooltipProvider>
  );
});
