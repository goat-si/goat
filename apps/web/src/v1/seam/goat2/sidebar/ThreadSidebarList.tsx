// GOAT 2 seam (lane F, wp8 / thread sidebar, structure/72): the thread sidebar's list drawn with v1's SortableThreadRow,
// SidebarLaunchGroup, Priority holds, Snoozed & Threads shelves, and createSidebarListMotion. Cards become v1 shells in cardShell.ts.
import { useListProps, type ShownProps } from "./useSidebarListProps.ts";
export { VISIBLE_CARDS_INTERVAL_MS } from "./useSidebarListProps.ts";
import { goat2PerfHook } from "../../../../host/perfHook.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { cardSnoozed } from "../../../../host/cardSnooze.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { Fragment, memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useRenderPhase } from "../../../../lib/renderPhase.ts";
import { usePublishFoldedOutOfSight } from "./useFoldedOutOfSight.ts";
import { DndContext, closestCenter, useSensor, useSensors, type CollisionDetection, type DragEndEvent } from "@dnd-kit/core";
import { SortableContext, arrayMove, verticalListSortingStrategy } from "@dnd-kit/sortable";
import { restrictToFirstScrollableAncestor, restrictToVerticalAxis } from "@dnd-kit/modifiers";
import * as Schema from "effect/Schema";
import { OrchestrationProjectShell, type ScopedThreadRef } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { foldedUnseenUnder, launchRootKey, liftedChildAttention } from "@goat/client-runtime/state/launch-fold";
import { markPriorityRead, resolveThreadPriorityRank, selectPriorityClear, selectPriorityMarkReadTargets, withFoldedUnseen, type ThreadPriorityRank, type ThreadPriorityReadPlan } from "@goat/client-runtime/state/thread-list-priority";
import { SidebarSearchResultRow, SortableThreadRow } from "../../../components/sidebar/SidebarThreadRow.tsx";
import { SidebarOpenSubagent } from "../../../components/sidebar/SidebarOpenSubagent.tsx";
import { useLaunchGroupShowMore } from "./launchGroupShowMore.ts";
import { planPinnedReorder } from "@goat/client-runtime/state/thread-sort";
import { snoozeWakeLabel, type SnoozePreset } from "@goat/client-runtime/state/thread-settled";
import { nextShownOrder, threadSearchMatchKey, threadSearchSubject, type ShownOrder } from "@goat/client-runtime/state/thread-search";
import { foldSearchQuery, rankMessageMatches } from "@goat/shared/paletteSearch";
import { projectSettledLaunchShelf } from "../../../components/sidebar/settledLaunchShelf.ts";
import { SidebarSectionHeader } from "../../../components/sidebar/SidebarListMarkers.tsx";
import { SidebarPriorityHeader } from "../../../components/sidebar/SidebarPriorityHeader.tsx";
import { searchSidebarThreads, type SidebarSection } from "../../../components/Sidebar.logic.ts";
import { completeSidebarRouteReveal, resolveSidebarRouteReveal } from "../../../components/sidebar/routeReveal.ts";
import { findForMessageMatch } from "../../../components/chat/threadFindStore.ts";
import { selectProjectGroupingSettings } from "../../../logicalProject.ts";
import { useThreadSearch } from "../../state/queries.ts";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { useSidebarArtifactFeed } from "./SidebarProjectArtifacts.tsx";
import { activeResultIndex, clearThreadSidebarScope, openSidebarSearchResult, publishThreadSidebarResults, setThreadSidebarHighlight, setThreadSidebarScopeKeys, threadSidebarRouteReveal, useThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { environmentProjectsOf, remoteCardGroupOf, remoteScopedProjectKeysOf, rowProjectOf, scopedProjectIdsOf, scopedProjectKeysOf, sidebarProjectGroupsOf, sidebarProjectLookupOf } from "./sidebarProjects.ts";
import { createSidebarListMotion } from "../../../components/Sidebar.motion.ts";
import { SIDEBAR_DRAG_DISTANCE, SidebarPointerSensor } from "../../../components/Sidebar.pointer.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardEnvironmentId, cardShell, effectiveWokeAt, projectFolderOf, resolveCardWokeAt, type Goat2EnvironmentThreadShell, type Goat2SidebarCard } from "./cardShell.ts";
import { useUiStateStore } from "../../uiStateStore.ts";
import { Goat2SidebarLaunchGroup } from "./Goat2SidebarLaunchGroup.tsx";
import { shownLaunchChildrenWithAttention } from "./launchFoldFamilies.ts";
import { deriveSidebarPartition, deriveSidebarShells, type SidebarPartitionResult } from "./sidebarPartitionCache.ts";
import { resolveSidebarRowVariant, useSidebarRowLayout } from "./sidebarRowLayout.ts";
import { InThreadSidebar } from "./inThreadSidebar.ts";
import { showContextMenuFallback } from "../../../contextMenuFallback.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { CustomSnoozeDialogHost } from "../../../components/CustomSnoozeDialog.tsx";
import { TooltipProvider } from "../../../components/ui/tooltip.tsx";
import { useClientSettings } from "../../hooks/useSettings.ts";
import { useNavigate } from "../../npm/tanstack-react-router";
import { delegatedChildMenuItems, openSidebarThreadMenu, pinnedReorderAllowed, stopDelegatedChildThread } from "./threadMenu.ts";
import { remoteActionDetail } from "../../../../host/remoteAction.ts";
import { useRemoteThreadCommands } from "../../../../host/remoteThreadCommands.ts";
import { openSubagent } from "./subagentIndex.ts";
import { ThreadSidebarProjectsView } from "./ThreadSidebarProjectsView.tsx";
import { ThreadSidebarArchivedView, ThreadSidebarFlatView, ThreadSidebarStatusView } from "./ThreadSidebarGroupedViews.tsx";
import { useStatusFleet } from "./sidebarLiveHeads.ts";
import { resolveSidebarGroupMode, useSidebarArchivedOnly, useSidebarExtraGroupMode } from "./sidebarOrganizeState.ts";
import { SidebarRowItem, useClosedLaunchGroups } from "./SidebarRowItem.tsx";
import { SidebarThreadUndoNotice } from "../../components/sidebar/SidebarThreadUndoNotice.tsx";
import { buildSidebarVirtualItems, providerEntriesOf, SECTION_INITIAL_COUNT, SECTION_PAGE_COUNT, ShowMoreRow, SIDEBAR_VIRTUALIZE_THRESHOLD, SidebarSnoozedRow, ThreadSidebarVirtualList, topOfPinnedRunOrderKey, windowRows, type Goat2SidebarProvider } from "./ThreadSidebarVirtualList.tsx";
import { SidebarSearchResults } from "./SidebarSearchResults.tsx";
import { useWebT } from "../../../../i18n/index.ts";
export { SECTION_INITIAL_COUNT, SECTION_PAGE_COUNT, SIDEBAR_VIRTUALIZE_THRESHOLD, topOfPinnedRunOrderKey, windowRows, type Goat2SidebarProvider };
import "./sidebar.css";

const DND_MODIFIERS = [restrictToVerticalAxis, restrictToFirstScrollableAncestor];

const SEARCH_ENVIRONMENT_IDS = [GOAT2_ENVIRONMENT_ID] as const;
/** How long a taken pinned drop holds its order for cards that never carry its keys (review cc-03 P3). */
const PIN_DROP_SETTLE_MS = 10_000;

/** A pinned drop still being written (v1 optimisticDrop): the shown order and the keys it writes. */
interface PinDrop { readonly order: ReadonlyArray<string>; readonly assigned: ReadonlyMap<string, string>; }

/** The pinned rows in a dropped order; rows the drop did not list (pinned since) keep their place after it. */
export function heldPinOrder<T extends Pick<EnvironmentThreadShell, "environmentId" | "id">>(rows: ReadonlyArray<T>, order: ReadonlyArray<string>): T[] {
  const at = new Map(order.map((key, index) => [key, index]));
  const listed = rows.filter((row) => at.has(keyOf(row))).sort((a, b) => at.get(keyOf(a))! - at.get(keyOf(b))!);
  return [...listed, ...rows.filter((row) => !at.has(keyOf(row)))];
}

// v1 Sidebar.tsx:289-290.
const SETTLED_TAIL_INITIAL_COUNT = 10;
const SETTLED_TAIL_PAGE_COUNT = 25;

export interface ThreadSidebarListProps {
  readonly cards: Readonly<Record<string, Goat2SidebarCard>>;
  readonly activeThreadId: string | null;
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
  readonly onMarkRead: (threadId: string) => Promise<boolean>;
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
  if (rankCache.has(thread) && ((thread.snoozedUntil == null && !(thread as { readonly lastSnoozeWakeAt?: string | null }).lastSnoozeWakeAt) || resolveCardWokeAt(thread, new Date().toISOString()) === null)) return rankCache.get(thread)!;
  const rank = resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false });
  rankCache.set(thread, rank);
  return rank;
};
const ACK_WOKE = (threadRef: ScopedThreadRef, visitedAt: string) => {
  useUiStateStore.getState().markThreadVisited(scopedThreadKey(threadRef), visitedAt);
};
const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const projectCache = new Map<string, EnvironmentProject>();
function projectOf(card: Goat2SidebarCard): EnvironmentProject {
  const envId = cardEnvironmentId(card);
  const folder = projectFolderOf(card) || "goat2";
  const cacheKey = envId + "\n" + folder + "\n" + card.engine.cwd;
  const hit = projectCache.get(cacheKey);
  if (hit) return hit;
  const project = {
    ...decodeProject({ id: folder, title: folder, workspaceRoot: card.engine.cwd || "/", defaultModelSelection: null, scripts: [], createdAt: card.updatedAt, updatedAt: card.updatedAt }),
    environmentId: envId,
  };
  projectCache.set(cacheKey, project);
  return project;
}

let sidebarCommits = 0;
// A module counter bumped in a module function: React Compiler cannot compile an update of a global.
const nextSidebarCommit = () => ++sidebarCommits;
const noop = () => {};
const returnFalse = () => false;
const threadIdOf = (ref: ScopedThreadRef) => ref.threadId as string;
const NO_PROJECTS: ReadonlyArray<WireProject> = [];

// Row shortcuts act on the bare thread id, which this host resolves to ITS thread (a local one with the same id wins):
// a remote row says why instead, like rename (the host forwards none of these; REMOTE_THREAD_OPS). A host with
// remoteThreadCommands forwards these to the row's machine (HostClient adds it): only an older host refuses.
function refusedRemote(
  remoteCommandsRef: { readonly current: boolean },
  cardByKeyRef: { readonly current: ReadonlyMap<string, Goat2SidebarCard> },
  ref: ScopedThreadRef,
  action: string,
): boolean {
  const machine = remoteCommandsRef.current ? undefined : cardByKeyRef.current.get(scopedThreadKey(ref))?.machine;
  if (machine) toastManager.add({ type: "error", title: remoteActionDetail(action, machine) });
  return Boolean(machine);
}

// The row's machine-scoped key: HostClient sends it to the row's own machine (a bare id would let a local thread with
// the same id win).
function rowThreadKey(cardByKeyRef: { readonly current: ReadonlyMap<string, Goat2SidebarCard> }, ref: ScopedThreadRef): string {
  return threadKey(threadIdOf(ref), cardByKeyRef.current.get(scopedThreadKey(ref))?.machine);
}

export function ThreadSidebarList(props: ThreadSidebarListProps) {
  return <ThreadSidebarListShown {...useListProps(props)} />;
}

const ThreadSidebarListShown = memo(function ThreadSidebarListShown(props: ShownProps) {
  const { cards, activeThreadId, localNodeId } = props;
  const tl = useWebT();
  const rowLayout = useSidebarRowLayout();
  const threadLastVisitedAtById = useUiStateStore((s) => s.threadLastVisitedAtById);
  const openedChild = openSubagent(cards, activeThreadId);
  const openChildShell = openedChild ? cardShell(openedChild.child, cards, localNodeId) : null;
  const shellsData = deriveSidebarShells(cards, keyOf, { localNodeId });
  const { shells, cardByKey, shellByKey, remoteHues } = shellsData;
  // mesh-30 (PRD perf.md #14, test-only): the commit that rendered this card map, with how many cards it shows: every
  // thread it lists, as a row or inside a fold's or the settled shelf's count (its shells; side chats live in their main
  // thread), so the gate can time cards on screen (host/perfHook.ts; nothing runs without the measuring page's hook).
  useLayoutEffect(() => {
    goat2PerfHook()?.("cards_committed", { cards: shells.length, commit: nextSidebarCommit() });
  }, [cards]);
  const routeOwnerId = openedChild?.ownerId ?? activeThreadId;
  const activeCard = routeOwnerId ? cards[routeOwnerId] : undefined;
  const activeKey = activeCard ? scopedThreadKey(scopeThreadRef(cardEnvironmentId(activeCard), activeCard.id as never)) : null;
  const selectedCard = activeThreadId ? cards[activeThreadId] : undefined;
  const selectedKey = selectedCard ? scopedThreadKey(scopeThreadRef(cardEnvironmentId(selectedCard), selectedCard.id as never)) : null;
  // The header's project scope (v1 projectScopeKeys) arranges finished history; active work stays listed
  // (v1 isInSidebarProjectScope). Search combines v1's title matches with live host message matches (Sidebar.tsx:972-978, 1095-1140).
  const search = useThreadSidebarSearch();
  const isSearching = search.query.trim().length > 0;
  const [shownMessageOrder, setShownMessageOrder] = useState<ShownOrder | null>(null);
  const hostClient = useOptionalHostClient();
  const artifactFeed = useSidebarArtifactFeed(hostClient, cards); // GOAT Artifacts P1-D: the "Artifacts (N)" rows
  const projectGroupingSettings = useClientSettings(selectProjectGroupingSettings);
  const projectSortOrder = useClientSettings((s) => s.sidebarProjectSortOrder);
  const sidebarThreadSortOrder = useClientSettings((s) => s.sidebarThreadSortOrder);
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const projectsSidebarEnabled = useClientSettings((s) => s.projectsSidebarEnabled);
  const extraGroupMode = useSidebarExtraGroupMode();
  const archivedOnly = useSidebarArchivedOnly();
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
  // Threads on other machines join the scope of the project they show under (remoteCardGroupOf).
  const chosenKeys = remoteScopedProjectKeysOf(scopedProjectKeysOf(projectGroups, search.scopeKeys), projectGroups, shellsData.shells, cardByKey, keyOf);
  // A row names its project as v1 does (Sidebar.tsx:2829-2836): the host's project and its group's display name. A card
  // whose project the host does not know keeps the folder name (GOAT 2: most cards carry no projectId yet; v1 shows none).
  // A thread on another machine names the project here it shows under.
  const rowProject = (thread: EnvironmentThreadShell, card: Goat2SidebarCard) => {
    const remoteRef = card.machine ? remoteCardGroupOf(card, projectGroups)?.memberProjectRefs[0] : undefined;
    return rowProjectOf(projectLookup, remoteRef?.environmentId ?? thread.environmentId, remoteRef ? remoteRef.projectId : card.machine ? null : card.projectId ?? null, {
      project: projectOf(card),
      projectDisplayName: projectFolderOf(card) || null,
    });
  };
  // History, links and the inbox can open a thread the scope hides: a route change widens the scope so the open
  // thread is listed (v1 Sidebar.tsx:936-955 resolveSidebarRouteReveal), and the widening is written back.
  // The route reveal is module state written outside React: resolved on every render.
  const { widensScope } = useRenderPhase(() => resolveSidebarRouteReveal({
    reveal: threadSidebarRouteReveal,
    routeKey: activeKey,
    isSearching,
    scopedProjectKeys: chosenKeys,
    findThread: (key) => shellByKey.get(key),
  }));
  const scopedKeys = widensScope ? null : chosenKeys;
  // FLEET-WIRE-1/3 (#4495, #4502): the status view's host counts and other machines' live head rows, over the whole list
  // only: a project scope narrows the rows, the host counts its whole machine and a live head carries no project.
  const { hostCountedMachines, liveHeadRows } = useStatusFleet(effectiveGroupMode === "status" && scopedKeys === null ? hostClient : null, cards);
  const projectScopeKey = scopedKeys === null ? null : JSON.stringify([...scopedKeys].sort());
  const scopedProjectIds = widensScope ? undefined : scopedProjectIdsOf(projectGroups, search.scopeKeys);
  const threadSearch = useThreadSearch(SEARCH_ENVIRONMENT_IDS, isSearching ? search.query : "", scopedProjectIds ? { projectIds: scopedProjectIds } : undefined);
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
      scopedKeys,
      projectScopeKey,
      sidebarThreadSortOrder,
      releaseVersion,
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
    now,
    nowMs,
    visible,
    attentionByOwnerKey,
    fold,
    dotStateByKey,
    sectionByKey,
    priorityRows,
    sortedPins,
    snoozedRows,
    activeRows,
    threads,
    urgentKeys,
  } = partition;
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
  const searchOpenKey = (thread: EnvironmentThreadShell) => threadKey(thread.id as string, cardByKey.get(keyOf(thread))?.machine);
  const searchResultIds = searchResults.map(searchOpenKey);
  const searchResultFinds = new Map(
    threadContentResults.flatMap((thread) => {
      const match = threadSearchMatchByKey.get(threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }));
      return match ? [[searchOpenKey(thread), findForMessageMatch(match, threadSearch.query)] as const] : [];
    }),
  );
  const searchResultsKey = `${searchResultIds.join("\n")}\0${threadSearch.query}\0${[...searchResultFinds.entries()].map(([id, f]) => `${id}:${f.query}:${f.start?.entryId ?? ""}`).join("|")}`;
  useLayoutEffect(() => { publishThreadSidebarResults(searchResultIds, searchResultFinds); }, [searchResultsKey]);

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

  // v1 Sidebar.tsx:388-396,946-947: the settled tail starts over at its first page when the project scope changes, and
  // (owner rule 2026-12-05; GOAT 1 keeps it, Sidebar.tsx:534) when the Threads shelf closes. New threads leave it alone.
  const [settledTail, setSettledTail] = useState({ scopeKey: projectScopeKey, count: SETTLED_TAIL_INITIAL_COUNT });
  if (settledTail.scopeKey !== projectScopeKey || (!props.foldOpen && settledTail.count !== SETTLED_TAIL_INITIAL_COUNT)) {
    setSettledTail({ scopeKey: projectScopeKey, count: SETTLED_TAIL_INITIAL_COUNT });
  }
  const tailCount = settledTail.scopeKey === projectScopeKey ? settledTail.count : SETTLED_TAIL_INITIAL_COUNT;
  const shelf = projectSettledLaunchShelf({
    roots: threads,
    fold,
    all: threads,
    isListed: () => true,
    unloadedCount: () => 0,
    visibleCount: tailCount,
    routeKey: activeRootKey,
    expanded: props.foldOpen,
  });
  const hiddenCount = props.foldOpen ? Math.max(0, shelf.listed.length - shelf.visible.length) : 0;
  const [priorityCount, setPriorityCount] = useState(SECTION_INITIAL_COUNT);
  const [pinnedCount, setPinnedCount] = useState(SECTION_INITIAL_COUNT);
  const [draggingPinKey, setDraggingPinKey] = useState<string | null>(null);
  const virtualSettledRows = props.foldOpen ? shelf.listed : shelf.rendered;
  const virtualized =
    priorityRows.length + pinnedRows.length + activeRows.length + visibleSnoozed.length + virtualSettledRows.length >=
    SIDEBAR_VIRTUALIZE_THRESHOLD;
  const priorityWindow = windowRows(priorityRows, priorityCount, SECTION_PAGE_COUNT, keyOf, activeRootKey);
  const pinnedWindow = windowRows(pinnedRows, pinnedCount, SECTION_PAGE_COUNT, keyOf, activeRootKey);
  useEffect(() => {
    if (pinDropLanded) setPinDrop(null);
  }, [pinDropLanded]);
  // One motion instance for the list's lifetime (declared before finishPinDrag, which releases it).
  const motion = useRef<ReturnType<typeof createSidebarListMotion> | null>(null);
  // v1 Sidebar.tsx:1479-1492 (pointerSensorOptions without the context drag) and 1428-1431 (modifiers).
  const finishPinDrag = useCallback((started: boolean) => {
    if (started) motion.current?.release();
  }, []);
  // One options object (finishPinDrag never changes): useSensor memoizes on it, and new sensors give DndContext new
  // activators, which re-rendered every row.
  const pointerSensorOptionsRef = useRef({ distance: SIDEBAR_DRAG_DISTANCE, onAttach: noop, onFinish: finishPinDrag });
  const pointerSensorOptions = useRenderPhase(() => pointerSensorOptionsRef.current);
  const dndSensors = useSensors(useSensor(SidebarPointerSensor, pointerSensorOptions));
  // The same keys keep the same array and collision function (PERF-P0-05): dnd-kit's SortableContext and DndContext
  // hand every row a new context value when either changes, which re-rendered every row on each card frame.
  const pinnedSortableKeys = (isGroupedNonActivity || virtualized ? pinnedRows : pinnedWindow.shown).map(keyOf).join("\n");
  const pinnedSortable = useMemo(() => (pinnedSortableKeys === "" ? [] : pinnedSortableKeys.split("\n")), [pinnedSortableKeys]);
  // Only another shown pinned row is a target: every other row is a sortable that never drags (GOAT 2 has no drag
  // into or out of Pinned yet).
  const pinnedCollision = useCallback<CollisionDetection>((args) => {
    const pinnedSortableSet = new Set(pinnedSortable);
    return closestCenter({ ...args, droppableContainers: args.droppableContainers.filter((c) => pinnedSortableSet.has(String(c.id))) });
  }, [pinnedSortable]);
  // v1 handleThreadDragEnd, plan "reorder-pinned" (Sidebar.tsx:1796-1945, planPinnedReorder): the moved row gets a
  // key between its new neighbours, or the shown pins get spread keys when there is no room; the writes go one by one
  // and stop at the first refusal.
  const handlePinnedDragEnd = (event: DragEndEvent) => {
    setDraggingPinKey(null);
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

  // v1 useLaunchGroups (lifted): expansion remembered across sessions, the open thread's groups opened (and written so
  // they stay open), a collapse on the open thread's path held until the route changes; "+N more" until a collapse.
  const groups = useLaunchGroupShowMore(fold, activeKey);
  const shownChildrenOf = (parentKey: string) => shownLaunchChildrenWithAttention(fold.childrenByParentKey.get(parentKey) ?? [], { expanded: groups.isExpanded(parentKey), baseShown: groups.shownChildren(parentKey), stateByKey: fold.stateByKey, keyOf });
  // PERF-P0-05: the launched threads folded out of sight keep the cards the list has through their routine frames.
  usePublishFoldedOutOfSight({ roots: fold.roots, childrenByParentKey: fold.childrenByParentKey, isExpanded: groups.isExpanded, shownChildrenOf, keyOf, machineOf: (key) => cardByKey.get(key)?.machine, searching: isSearching });
  const canStopTaskChild = (card: Goat2SidebarCard) => card.parent != null && card.fenced == null && card.workspace?.preparation !== "failed" && (card.status === "running" || card.status === "queued" || card.status === "needs_you");
  const navigate = useNavigate();
  const [renaming, setRenaming] = useState<{ key: string; title: string } | null>(null);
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
    });
  };
  const delegatedHandlersRef = useRef({ stop: stopDelegatedChild, contextMenu: openDelegatedChildMenu });
  useRenderPhase(() => {
    delegatedHandlersRef.current = { stop: stopDelegatedChild, contextMenu: openDelegatedChildMenu };
  });
  const [delegatedHandlers] = useState(() => ({
    stop: (ref: ScopedThreadRef) => delegatedHandlersRef.current.stop(ref),
    contextMenu: (ref: ScopedThreadRef, position: { x: number; y: number }) =>
      delegatedHandlersRef.current.contextMenu(ref, position),
  }));

  const openProjectSettings = (projectId: string | null) => {
    if (props.onOpenProjectSettings) props.onOpenProjectSettings(projectId);
    else void navigate({ to: "/settings/projects", search: projectId ? { projectId } : {} });
  };
  const openMenu = (key: string, position: { x: number; y: number }, fromSearch = false) => {
    const card = cardByKey.get(key);
    if (!card) return;
    openSidebarThreadMenu({
      card, position, fromSearch, projectGroups, scopeKeys: search.scopeKeys,
      setScopeKeys: setThreadSidebarScopeKeys, hostClient, forkingRef,
      onOpenThread: props.onOpenThread,
      pinOrderKey: () => topOfPinnedRunOrderKey(shells.filter((t) => t.pinnedAt != null).map((t) => t.pinOrderKey)),
      onPin: props.onPin, onUnpin: props.onUnpin, onSettle: props.onSettle, onUnsettle: props.onUnsettle,
      onSnooze: props.onSnooze, onUnsnooze: props.onUnsnooze, onSetAutoSettle: props.onSetAutoSettle,
      onRenameStart: () => setRenaming({ key, title: card.title }),
      onRegenerateTitle: props.onRegenerateTitle, onMarkUnread: props.onMarkUnread,
      onDelete: props.onDelete, onArchive: props.onArchive,
      onError: props.onError,
      onOpenProjectSettings: openProjectSettings,
    });
  };

  const cardByKeyRef = useRef(cardByKey);
  const remoteCommandsRef = useRef(false);
  const remoteCommands = useRemoteThreadCommands();
  const openMenuRef = useRef(openMenu);
  // Latest values for the stable row callbacks, written during render as before this component compiled.
  useRenderPhase(() => {
    cardByKeyRef.current = cardByKey;
    remoteCommandsRef.current = remoteCommands;
    openMenuRef.current = openMenu;
  });
  const { onOpenThread, onRename, onSettle, onUnsettle, onSnooze, onUnsnooze, onUnpin } = props;
  const latestRowActions = useRef({ onOpenThread, onRename, onSettle, onUnsettle, onSnooze, onUnsnooze, onUnpin });
  useRenderPhase(() => {
    latestRowActions.current = { onOpenThread, onRename, onSettle, onUnsettle, onSnooze, onUnsnooze, onUnpin };
  });
  // Stable row callbacks (perf.md #12): useListProps already wraps props.on* stably, so memoized SortableThreadRow
  // instances keep referential equality across unrelated row updates instead of re-rendering every row per card frame.
  const handleOpenThreadRef = useCallback((ref: ScopedThreadRef) => {
    onOpenThread(threadKey(threadIdOf(ref), ref.environmentId === GOAT2_ENVIRONMENT_ID ? null : { nodeId: ref.environmentId }));
  }, [onOpenThread]);
  // The callbacks that read the row refs are made once and call the latest props.on* (the stable wrappers above), as
  // delegatedHandlers does: React Compiler cannot prove a useCallback over these refs stays memoized.
  const [rowActions] = useState(() => ({
    handleThreadClick: (_event: unknown, ref: ScopedThreadRef) => {
      const card = cardByKeyRef.current.get(scopedThreadKey(ref));
      const fallbackMachine = ref.environmentId === GOAT2_ENVIRONMENT_ID ? undefined : { nodeId: ref.environmentId };
      latestRowActions.current.onOpenThread(threadKey(threadIdOf(ref), card?.machine ?? fallbackMachine));
    },
    handleStartRename: (ref: ScopedThreadRef, title: string) => {
      const card = cardByKeyRef.current.get(scopedThreadKey(ref));
      if (card?.machine && !remoteCommandsRef.current) { toastManager.add({ type: "error", title: remoteActionDetail("Rename thread", card.machine) }); return; }
      setRenaming({ key: scopedThreadKey(ref), title });
    },
    // A remote row renames on its machine when this host forwards rename_thread (remoteThreadCommands), by its
    // machine-scoped key so a local thread with the same id is never renamed instead.
    handleCommitRename: (ref: ScopedThreadRef, title: string) => {
      setRenaming(null);
      const next = title.trim();
      const card = cardByKeyRef.current.get(scopedThreadKey(ref));
      if (card?.machine && !remoteCommandsRef.current) { toastManager.add({ type: "error", title: remoteActionDetail("Rename thread", card.machine) }); return; }
      if (next && next !== card?.title) latestRowActions.current.onRename(threadKey(threadIdOf(ref), card?.machine), next);
    },
    handleRowContextMenu: (ref: ScopedThreadRef, position: { x: number; y: number }) => {
      openMenuRef.current(scopedThreadKey(ref), position);
    },
    // refusedRemote and rowThreadKey: row shortcuts act on the row's machine-scoped key, or say why a remote row cannot.
    handleSettle: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, "Settle thread")) latestRowActions.current.onSettle(rowThreadKey(cardByKeyRef, ref));
    },
    handleUnsettle: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, "Unsettle thread")) latestRowActions.current.onUnsettle(rowThreadKey(cardByKeyRef, ref));
    },
    handleSnooze: (ref: ScopedThreadRef, preset: Pick<SnoozePreset, "snoozedUntil">) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, "Snooze thread")) latestRowActions.current.onSnooze(rowThreadKey(cardByKeyRef, ref), preset.snoozedUntil);
    },
    handleUnsnooze: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, "Unsnooze thread")) latestRowActions.current.onUnsnooze(rowThreadKey(cardByKeyRef, ref));
    },
    handleUnpin: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, "Unpin thread")) latestRowActions.current.onUnpin(rowThreadKey(cardByKeyRef, ref));
    },
  }));
  const { handleThreadClick, handleStartRename, handleCommitRename, handleRowContextMenu, handleSettle, handleUnsettle, handleSnooze, handleUnsnooze, handleUnpin } = rowActions;
  const handleRenameTitleChange = useCallback((title: string) => setRenaming((r) => (r ? { ...r, title } : r)), []);
  const handleCancelRename = useCallback(() => setRenaming(null), []);
  const providerEntries = providerEntriesOf(props.providers);

  const { toggleGroup, showAllGroup, launchGroupOf } = useClosedLaunchGroups(groups, (childKey) => (fold.stateByKey.get(childKey) ?? "finished") + "/" + (dotStateByKey.get(childKey) ?? "finished"));
  const foldedSectionOf = (child: EnvironmentThreadShell): SidebarSection => cardSnoozed(cardByKey.get(keyOf(child))!, nowMs) ? "snoozed" : child.pinnedAt != null ? "pinned" : ownRank(child) !== null ? "priority" : "settled";
  const renderRow = (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string, parentVariant?: "card" | "slim"): ReactNode => {
    const rowVariant = resolveSidebarRowVariant(section, parentVariant, rowLayout);
    const key = keyOf(thread);
    const card = cardByKey.get(key)!;
    const children = fold.childrenByParentKey.get(key);
    const expanded = groups.isExpanded(key);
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
          sortableDisabled={!reorderablePin}
          contextDrag={false}
          thread={thread}
          section={isSnoozed ? "snoozed" : section}
          reorderable={reorderablePin}
          dropPending={pinDrop !== null}
          openSubagent={openedChild?.ownerId === threadKey(card.id, card.machine) ? openChildShell : null}
          childAttention={childAttentionOf(key)}
          launchGroup={children === undefined ? undefined : launchGroupOf(key, children.map(keyOf), expanded, () => <Goat2SidebarLaunchGroup parentKey={key} threads={children} stateByKey={fold.stateByKey} dotStateByKey={dotStateByKey} shownChildren={shownChildrenOf(key)} expanded={expanded} onToggle={toggleGroup} onShowAll={showAllGroup} keyOf={keyOf} renderRow={(child) => renderRow(child, foldedSectionOf(child), key, rowVariant)} />)}
          onOpenDelegatedChild={handleOpenThreadRef}
          onStopDelegatedChild={delegatedHandlers.stop}
          onDelegatedChildContextMenu={delegatedHandlers.contextMenu}
          isStoppingOpenSubagent={openedChild?.ownerId === threadKey(card.id, card.machine) && openChildShell !== null && stoppingDelegatedChildKey === keyOf(openChildShell)}
          variant={rowVariant}
          navigationParent={parentKey ?? (section === "settled" || section === "snoozed" ? `shelf:${section}` : undefined)}
          variantAction={variantAction}
          settlementSupported
          snoozeSupported
          pinningSupported
          isPinned={thread.pinnedAt != null}
          dropVerb={null}
          dragOverPinned={false}
          sweepAction={null}
          snoozeWakeLabelText={snoozeWakeLabelText}
          wokeAt={effectiveWokeAt(thread as Goat2EnvironmentThreadShell, now, threadLastVisitedAtById)}
          isActive={key === activeKey}
          isRouteThread={key === selectedKey}
          readOpensPullRequestsInRightPanel={returnFalse}
          jumpLabel={null}
          currentEnvironmentId={GOAT2_ENVIRONMENT_ID}
          environmentLabel={card.machine?.name ?? null}
          environmentHueClassName={remoteHues.hueFor(thread.environmentId)}
          environmentMachine="server"
          {...rowProject(thread, card)}
          providerEntryByInstanceId={providerEntries}
          timestampFormat={timestampFormat}
          onThreadClick={handleThreadClick}
          onThreadActivate={handleOpenThreadRef}
          onStartRename={handleStartRename}
          onRenameTitleChange={handleRenameTitleChange}
          onCommitRename={handleCommitRename}
          onCancelRename={handleCancelRename}
          isRenaming={renaming?.key === key}
          renamingTitle={renaming?.key === key ? renaming.title : ""}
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
  // One motion instance for the list's lifetime (a stable ref callback), so each update animates from the last layout.
  const attachList = useCallback((node: HTMLUListElement | null) => {
    if (!node) return;
    const created = createSidebarListMotion(node);
    motion.current = created;
    created.update(false);
    return () => {
      created.dispose();
      if (motion.current === created) motion.current = null;
    };
  }, []);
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
  const wokeAtMapOf = (threads: readonly EnvironmentThreadShell[]) =>
    new Map(threads.map((row) => [keyOf(row), effectiveWokeAt(row as Goat2EnvironmentThreadShell, now, threadLastVisitedAtById)]));
  const clearOf = (threads: readonly EnvironmentThreadShell[]) =>
    selectPriorityClear({
      threads,
      localLastVisitedAtByKey: {},
      wokeAtByKey: wokeAtMapOf(threads),
      attentionByOwnerKey: new Map(threads.filter((row) => childAttentionOf(keyOf(row))).map((row) => [keyOf(row), true])),
      canOperate: () => true,
    });
  // Rows marked read leave Priority (a hold would keep them); a failed read restores its row.
  const markReadPlan = () => {
    const targets = markReadTargetsOf(priorityRows);
    return withFolded({ markRead: targets, releaseKeys: targets.map(keyOf) });
  };
  const clearPlan = () => withFolded(clearOf(priorityRows));
  // withFoldedUnseen visits every row's folded unread work and releases a row held only by it, so: Mark all read does
  // something when a row is a target or has folded unread work; Clear read when a row is released or held only by it.
  const hasFoldedUnseen = (row: EnvironmentThreadShell) => foldedUnseenUnder(fold, keyOf(row)).length > 0;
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
    const yes = clearOf([row]).releaseKeys.length > 0;
    clearableCache.set(row, { attention, yes });
    return yes;
  };
  const canMarkAllRead = priorityRows.some((row) => markable(row) || hasFoldedUnseen(row));
  const canClearRead = priorityRows.some((row) => clearable(row) || (hasFoldedUnseen(row) && ownRank(row) === null));
  const runRead = (plan: ThreadPriorityReadPlan<EnvironmentThreadShell>) => {
    const counts = releasingKeys.current;
    for (const key of plan.releaseKeys) counts.set(key, (counts.get(key) ?? 0) + 1);
    void markPriorityRead({
      plan,
      release: (keys) => {
        props.takePendingCards();
        for (const key of keys) releasedKeys.current.add(key);
        setReleaseVersion((v) => v + 1);
      },
      restore: (key) => {
        props.takePendingCards();
        releasedKeys.current.delete(key);
        setReleaseVersion((v) => v + 1);
      },
      visit: async (thread) => ((await props.onMarkRead(threadKey(thread.id as string, cardByKeyRef.current.get(keyOf(thread))?.machine))) ? "visited" : "failed"),
    }).finally(() => {
      props.takePendingCards();
      for (const key of plan.releaseKeys) {
        const n = (counts.get(key) ?? 1) - 1;
        if (n > 0) counts.set(key, n); else counts.delete(key);
      }
      setReleaseVersion((v) => v + 1);
    });
  };
  // Unread is a bold title (structure/71 O-4); virtualized roots use data-goat2-unread in sidebar.css (O(1)),
  // grouped views emit bounded rules only for their windowed rows, and Activity non-virtualized mode checks only drawn rows.
  const unreadRules = (() => {
    if (archivedOnly || isGroupedNonActivity || (virtualized && fold.childrenByParentKey.size === 0)) return "";
    const unreadKeys: string[] = [];
    const seen = new Set<string>();
    const visit = (thread: EnvironmentThreadShell, includeSelf: boolean) => {
      const key = keyOf(thread);
      if (includeSelf) {
        if (seen.has(key)) return;
        seen.add(key);
        if (cardByKey.get(key)?.unread === true) unreadKeys.push(key);
      }
      if (fold.childrenByParentKey.has(key) && groups.isExpanded(key)) {
        for (const child of shownChildrenOf(key)) visit(child, true);
      }
    };
    for (const root of renderedRoots) visit(root, !virtualized);
    if (unreadKeys.length === 0) return "";
    return unreadKeys
      .map((key) => ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(key) + '"] span[dir] { font-weight: 600; }')
      .join("\n");
  })();
  const searchHighlightedIndex = activeResultIndex(search);
  const renderSearchResult = (thread: EnvironmentThreadShell, index: number) => {
    const key = keyOf(thread);
    const card = cardByKey.get(key)!;
    return (
      <Fragment key={key}>
      <SidebarSearchResultRow
        isSettled={thread.pinnedAt == null && ownRank(thread) === null}
        thread={thread}
        {...rowProject(thread, card)}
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
  const virtualModel = !isSearching && virtualized
    ? buildSidebarVirtualItems({
        priorityRows,
        pinnedRows,
        activeRows,
        snoozedRows,
        visibleSnoozed,
        snoozedOpen: props.snoozedOpen,
        settledRows: virtualSettledRows,
        settledCount: shelf.count,
        foldOpen: props.foldOpen,
        keyOf,
        isUnread: (key) => cardByKey.get(key)?.unread === true,
      })
    : null;
  const usesOwnScroller = isSearching
    ? searchResults.length >= SIDEBAR_VIRTUALIZE_THRESHOLD
    : !archivedOnly && !isGroupedNonActivity && virtualModel !== null;
  const listContent = isSearching ? (
        <SidebarSearchResults
          searchResults={searchResults}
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
          <ThreadSidebarArchivedView
            hostClient={hostClient}
            fallbackCards={cards}
            activeThreadId={activeThreadId}
            scopedKeys={scopedKeys}
            projectLookup={projectLookup}
            sidebarThreadSortOrder={sidebarThreadSortOrder}
            onOpenThread={props.onOpenThread}
            onError={props.onError}
          />
        ) : effectiveGroupMode === "project" ? (
          <ThreadSidebarProjectsView
            roots={fold.roots}
            pinnedRows={pinnedRows}
            snoozedRows={snoozedRows}
            snoozedOpen={props.snoozedOpen}
            onSnoozedOpenChange={props.onSnoozedOpenChange}
            urgentKeys={urgentKeys}
            projectGroups={projectGroups}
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
            artifactFeed={artifactFeed.known && artifactFeed.available ? artifactFeed : null}
            activeThreadId={activeThreadId}
          />
        ) : effectiveGroupMode === "status" ? (
          <ThreadSidebarStatusView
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
          <ThreadSidebarFlatView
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
            activeKey={activeRootKey}
            draggingPinKey={draggingPinKey}
            renamingKey={renaming?.key ?? null}
            canMarkAllRead={canMarkAllRead}
            onMarkAllRead={() => runRead(markReadPlan())}
            canClearRead={canClearRead}
            onClearRead={() => runRead(clearPlan())}
            onToggleSnoozed={() => props.onSnoozedOpenChange(!props.snoozedOpen)}
            onToggleFold={() => props.onFoldOpenChange(!props.foldOpen)}
            renderThreadRow={(thread, section) => renderRow(thread, section)}
            extraData={{ rowLayout, launchGroups: [...fold.childrenByParentKey.keys()].map((key) => [key, groups.isExpanded(key), shownChildrenOf(key).map(keyOf)]), activeKey, openedChildKey: openedChild ? threadKey(openedChild.child.id, openedChild.child.machine) : null, stoppingDelegatedChildKey, renaming, pinDrop, canMarkAllRead, canClearRead, providerEntries, timestampFormat, remoteHueKey: remoteHues.key }}
          />
        ) : (
        <ul ref={attachList} role="presentation" data-goat2-thread-list="" data-sidebar-view="activity" className="relative flex min-w-0 flex-1 flex-col gap-px px-1">
          {/* Pinned sits at the very top, BEFORE Priority (PRD §8.4). */}
          {pinnedRows.length > 0 ? (
            <li key="pinned-header" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2"><span className="text-xs font-medium text-sidebar-foreground">{tl("sidebar.list.pinned")}</span></li>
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
          {hiddenCount > 0 ? <ShowMoreRow id="settled:more" parent="shelf:settled" count={Math.min(hiddenCount, SETTLED_TAIL_PAGE_COUNT)} onClick={() => setSettledTail((tail) => ({ scopeKey: tail.scopeKey, count: tail.count + SETTLED_TAIL_PAGE_COUNT }))} /> : null}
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
    <InThreadSidebar value={true}>
    <DndContext
      sensors={dndSensors}
      collisionDetection={pinnedCollision}
      modifiers={DND_MODIFIERS}
      autoScroll={SidebarPointerSensor.autoScrollOptions}
      onDragStart={(event) => setDraggingPinKey(String(event.active.id))}
      onDragCancel={() => setDraggingPinKey(null)}
      onDragEnd={handlePinnedDragEnd}
    >
      {unreadRules ? <style data-goat2-unread-rows="">{unreadRules}</style> : null}
      {usesOwnScroller ? (
        listContent
      ) : (
        <div
          data-thread-sidebar-scroll=""
          className="flex min-h-0 min-w-0 flex-1 flex-col overflow-x-hidden overflow-y-auto"
        >
          {listContent}
        </div>
      )}
    </DndContext>
    {isSearching || isGroupedNonActivity || archivedOnly ? <SidebarThreadUndoNotice className="mx-0.5 mt-1 shrink-0 bg-sidebar surface-grain" /> : null}
    {/* v1's Custom snooze dialog, mounted once for every sidebar row's context menu. */}
    <CustomSnoozeDialogHost />
    </InThreadSidebar>
    </TooltipProvider>
  );
});
