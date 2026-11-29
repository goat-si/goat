// GOAT 2 seam (lane F, wp8 / thread sidebar, structure/72; owner 2026-11-29: the thread view renders from v1 components):
// the thread sidebar's list, drawn with v1's own rows and logic. Every row is the lifted v1 SortableThreadRow /
// SidebarThreadRow in its two-line "card" variant (owner: one row look everywhere, nested children included; v1's slim
// variant and resolveNestedRowVariant are not used). Launched children fold under their launcher with the lifted
// SidebarLaunchGroup (v1 foldLaunchedThreads, LAUNCH_GROUP_CHILD_LIMIT 5, liftedPriorityRank); Priority ranks are
// v1's resolveThreadPriorityRank with its read holds (holdThreadPriorityRank, "Clear read"); the Threads fold is v1's
// settled shelf (projectSettledLaunchShelf: newest 10, "Show 25 more", the open thread always listed) under v1's
// SidebarSectionHeader; motion is v1's createSidebarListMotion. Cards become v1 shells in cardShell.ts.
// Recorded GOAT 2 deltas (structure/72): three blocks only, in the order Pinned, Priority, Threads (v1 lists Priority,
// Pinned, Active and the Working / Snoozed / Settled shelves); the Pinned label uses v1's "Threads" header markup
// (Sidebar.tsx:3146-3154; v1 shows "Pinned" only while dragging); the fold is labelled "Threads"; no snooze, settle,
// drag or multi-select yet; the row's context menu is v1's buildThreadActionMenuItems (threadMenu.ts: pin, settle,
// snooze, rename, auto-settle, copy, archive live; delete, regenerate title, mark unread, project settings and custom
// snooze shown disabled until their host commands land); launch summary dots in GOAT 2 colours (sidebar.css). Rename
// (double click or the menu) sends rename_thread.
import { goat2PerfHook } from "../../../../host/perfHook.ts";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { DndContext } from "@dnd-kit/core";
import { SortableContext } from "@dnd-kit/sortable";
import * as Schema from "effect/Schema";
import { OrchestrationProjectShell, ProviderDriverKind, ProviderInstanceId, isSideChatThread, type ScopedThreadRef } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import {
  foldLaunchedThreads,
  foldedUnseenUnder,
  launchRootKey,
  liftedChildAttention,
  liftedPriorityRank,
} from "@goat/client-runtime/state/launch-fold";
import {
  holdThreadPriorityRank,
  markPriorityRead,
  resolveThreadListSection,
  resolveThreadPriorityRank,
  selectPriorityClear,
  selectPriorityMarkReadTargets,
  withFoldedUnseen,
  type ThreadPriorityRank,
  type ThreadPriorityReadPlan,
} from "@goat/client-runtime/state/thread-list-priority";
import { SidebarSearchResultRow, SortableThreadRow, type SidebarProviderEntry } from "../../../components/sidebar/SidebarThreadRow.tsx";
import { SidebarLaunchGroup } from "../../../components/sidebar/SidebarLaunchGroup.tsx";
import { useLaunchGroups } from "../../../components/sidebar/useLaunchGroups.ts";
import { pinOrderKeyBetween, sortPinnedThreadsByOrderKey } from "@goat/client-runtime/state/thread-sort";
import { projectSettledLaunchShelf } from "../../../components/sidebar/settledLaunchShelf.ts";
import { SidebarSectionHeader } from "../../../components/sidebar/SidebarListMarkers.tsx";
import { SidebarPriorityHeader } from "../../../components/sidebar/SidebarPriorityHeader.tsx";
import { searchSidebarThreads, sortPriorityThreadsForSidebar, type SidebarSection } from "../../../components/Sidebar.logic.ts";
import { isInSidebarProjectScope } from "../../../components/sidebar/projectScope.ts";
import { completeSidebarRouteReveal, resolveSidebarRouteReveal } from "../../../components/sidebar/routeReveal.ts";
import type { Project as WireProject } from "@goat2/contracts-rs";
import {
  activeResultIndex,
  clearThreadSidebarScope,
  clearThreadSidebarSearch,
  publishThreadSidebarResults,
  setThreadSidebarHighlight,
  threadSidebarRouteReveal,
  useThreadSidebarSearch,
} from "./ThreadSidebarHeader.tsx";
import { environmentProjectsOf, rowProjectOf, scopedProjectKeysOf, sidebarProjectGroupsOf, sidebarProjectLookupOf } from "./sidebarProjects.ts";
import { createSidebarListMotion } from "../../../components/Sidebar.motion.ts";
import { ChevronDownIcon } from "../../../components/solar/index.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardShell, projectFolderOf, type Goat2SidebarCard } from "./cardShell.ts";
import { InThreadSidebar } from "./inThreadSidebar.ts";
import { showContextMenuFallback } from "../../../contextMenuFallback.ts";
import { runThreadMenuPick, threadMenuItems } from "./threadMenu.ts";
import "./sidebar.css";

// v1 Sidebar.tsx:289-290.
const SETTLED_TAIL_INITIAL_COUNT = 10;
const SETTLED_TAIL_PAGE_COUNT = 25;

export interface ThreadSidebarListProps {
  /** Every thread card (bots and archived threads are left out here). */
  readonly cards: Readonly<Record<string, Goat2SidebarCard>>;
  readonly activeThreadId: string | null;
  /** The Threads fold's open state (ui-state, collapsed by default). */
  readonly foldOpen: boolean;
  readonly onFoldOpenChange: (open: boolean) => void;
  readonly onOpenThread: (threadId: string) => void;
  /** orderKey null: pin without a key (v1 topOfPinnedRunOrderKey gives none when existing keys are not v1 keys). */
  readonly onPin: (threadId: string, orderKey: string | null) => void;
  readonly onUnpin: (threadId: string) => void;
  readonly onRename: (threadId: string, title: string) => void;
  /** The row menu's thread actions (host settle_thread, unsettle_thread, snooze_thread, unsnooze_thread,
   * set_auto_settle, archive_thread). */
  readonly onSettle: (threadId: string) => void;
  readonly onUnsettle: (threadId: string) => void;
  readonly onSnooze: (threadId: string, snoozedUntil: string) => void;
  readonly onUnsnooze: (threadId: string) => void;
  readonly onSetAutoSettle: (threadId: string, enabled: boolean) => void;
  readonly onArchive: (threadId: string) => void;
  /** A menu action that failed on this screen (copy without a clipboard); shown where host refusals show. */
  readonly onError: (message: string) => void;
  /** Marks one thread read (host mark_read, local read mark); false when it could not be marked, so the row returns. */
  readonly onMarkRead: (threadId: string) => Promise<boolean>;
  /** GOAT 2's provider list (providers frame), for each row's provider mark; null before it arrives. */
  readonly providers: ReadonlyArray<Goat2SidebarProvider> | null;
  /** The host's projects (subscribe_projects), for the header's project scope; empty until the host serves them. */
  readonly projects?: ReadonlyArray<WireProject>;
}

/** The provider fields the row reads (GOAT 2 ServerProviderEntry, structurally). */
export interface Goat2SidebarProvider {
  readonly instanceId: string;
  readonly driver: string;
  readonly displayName?: string | undefined;
  readonly enabled: boolean;
  readonly acpAgentId?: string | undefined;
}

const NO_PROVIDERS: ReadonlyMap<string, SidebarProviderEntry> = new Map();
const providerMaps = new WeakMap<object, ReadonlyMap<string, SidebarProviderEntry>>();
/** v1's provider entries (providerInstances.ts ProviderInstanceEntry, the fields the row picks) from GOAT 2's list. */
function providerEntriesOf(providers: ReadonlyArray<Goat2SidebarProvider> | null): ReadonlyMap<string, SidebarProviderEntry> {
  if (!providers) return NO_PROVIDERS;
  const hit = providerMaps.get(providers);
  if (hit) return hit;
  const map = new Map<string, SidebarProviderEntry>(
    providers.map((p) => [
      p.instanceId,
      {
        instanceId: ProviderInstanceId.make(p.instanceId),
        driverKind: ProviderDriverKind.make(p.driver),
        enabled: p.enabled,
        displayName: p.displayName ?? p.instanceId,
        ...(p.acpAgentId ? { acpRegistryAgentId: p.acpAgentId } : {}),
        models: [],
      },
    ]),
  );
  providerMaps.set(providers, map);
  return map;
}

const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) =>
  scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const projectCache = new Map<string, EnvironmentProject>();
function projectOf(card: Goat2SidebarCard): EnvironmentProject {
  const folder = projectFolderOf(card) || "goat2";
  const cacheKey = folder + "\n" + card.engine.cwd;
  const hit = projectCache.get(cacheKey);
  if (hit) return hit;
  const project = {
    ...decodeProject({ id: folder, title: folder, workspaceRoot: card.engine.cwd || "/", defaultModelSelection: null, scripts: [], createdAt: card.updatedAt, updatedAt: card.updatedAt }),
    environmentId: GOAT2_ENVIRONMENT_ID,
  };
  projectCache.set(cacheKey, project);
  return project;
}

/**
 * v1 topOfPinnedRunOrderKey (hooks/threadPinOrder.ts:4-11, goat 916b5ccc1b2) over the shown pins: a new pin goes above
 * the first keyed pin, with v1's key alphabet (threadSort.ts pinOrderKeyBetween); null when an existing key is not a v1
 * key (v1 then pins without a key, which sorts after the keyed pins, newest first: sortPinnedThreadsByOrderKey).
 */
export function topOfPinnedRunOrderKey(keys: ReadonlyArray<string | null | undefined>): string | null {
  let firstKey: string | null = null;
  for (const key of keys) {
    if (key == null) continue;
    if (firstKey === null || key < firstKey) firstKey = key;
  }
  return pinOrderKeyBetween(null, firstKey);
}

let sidebarCommits = 0;
const noop = () => {};
const NO_PROJECTS: ReadonlyArray<WireProject> = [];

export function ThreadSidebarList(props: ThreadSidebarListProps) {
  const { cards, activeThreadId } = props;
  const now = new Date().toISOString();
  const cardList = Object.values(cards);
  const shells: EnvironmentThreadShell[] = [];
  const cardByKey = new Map<string, Goat2SidebarCard>();
  for (const card of cardList) {
    const shell = cardShell(card, cards);
    // Side chats live in their main thread's side chat tab, never as rows (v1 Sidebar.logic.ts:926, P3-T wp5b).
    if (!shell || isSideChatThread(shell)) continue;
    shells.push(shell);
    cardByKey.set(keyOf(shell), card);
  }
  // mesh-30 (PRD perf.md #14, test-only): the commit that rendered this card map, with how many cards it shows: every
  // thread it lists, as a row or inside a fold's or the settled shelf's count (its shells; side chats live in their main
  // thread), so the gate can time cards on screen (host/perfHook.ts; nothing runs without the measuring page's hook).
  useLayoutEffect(() => {
    goat2PerfHook()?.("cards_committed", { cards: shells.length, commit: ++sidebarCommits });
  }, [cards]);
  const activeKey = activeThreadId ? scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, activeThreadId as never)) : null;
  const ownRank = (thread: EnvironmentThreadShell): ThreadPriorityRank | null =>
    resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false });
  // The header's project scope (v1 projectScopeKeys) arranges finished history; active work stays listed
  // (v1 isInSidebarProjectScope). Search lists v1's title matches over the same rows (Sidebar.tsx:1125-1126).
  const search = useThreadSidebarSearch();
  const isSearching = search.query.trim().length > 0;
  const hostProjects = environmentProjectsOf(props.projects ?? NO_PROJECTS);
  const projectGroups = sidebarProjectGroupsOf(hostProjects);
  const chosenKeys = scopedProjectKeysOf(projectGroups, search.scopeKeys);
  // A row names its project as v1 does (Sidebar.tsx:2829-2836): the host's project and its group's display name. A card
  // whose project the host does not know keeps the folder name (GOAT 2: most cards carry no projectId yet; v1 shows none).
  const projectLookup = sidebarProjectLookupOf(hostProjects, projectGroups);
  const rowProject = (thread: EnvironmentThreadShell, card: Goat2SidebarCard) =>
    rowProjectOf(projectLookup, thread.environmentId, card.projectId ?? null, {
      project: projectOf(card),
      projectDisplayName: projectFolderOf(card) || null,
    });
  // History, links and the inbox can open a thread the scope hides: a route change widens the scope so the open
  // thread is listed (v1 Sidebar.tsx:936-955 resolveSidebarRouteReveal), and the widening is written back.
  const { widensScope } = resolveSidebarRouteReveal({
    reveal: threadSidebarRouteReveal,
    routeKey: activeKey,
    isSearching,
    scopedProjectKeys: chosenKeys,
    findThread: (key) => shells.find((thread) => keyOf(thread) === key),
  });
  const scopedKeys = widensScope ? null : chosenKeys;
  useEffect(() => { if (widensScope) clearThreadSidebarScope(); }, [widensScope]);
  // The reveal is spent once the open thread is listed (v1 completes it when the open row mounts), so a scope the person
  // chooses afterwards is never widened again by the same route; a route whose card has not arrived yet keeps it pending.
  useEffect(() => {
    if (isSearching || threadSidebarRouteReveal.pendingKey !== activeKey) return;
    if (activeKey !== null && shells.some((thread) => keyOf(thread) === activeKey)) completeSidebarRouteReveal(threadSidebarRouteReveal);
  });
  const visible = scopedKeys === null ? shells : shells.filter((thread) => isInSidebarProjectScope(thread, scopedKeys));
  const searchResults = isSearching ? searchSidebarThreads(visible, search.query).titleMatches : [];
  const searchResultIds = searchResults.map((thread) => thread.id as string);
  const searchResultsKey = searchResultIds.join("\n");
  useEffect(() => { publishThreadSidebarResults(searchResultsKey ? searchResultsKey.split("\n") : []); }, [searchResultsKey]);
  const fold = foldLaunchedThreads({ visible, all: shells, now, unseen: (thread) => ownRank(thread) === 2 });

  const activeRootKey = launchRootKey(fold, activeKey);
  // Reading a Priority row keeps it there while the list stays mounted (v1 holds); Mark all read and Clear read
  // release rows (v1 markPriorityRead); a released row that ranks again can be held again.
  const holds = useRef(new Map<string, EnvironmentThreadShell["settledOverride"]>());
  const releasedKeys = useRef(new Set<string>());
  // Rows a read plan released stay released until every read of that plan has settled (their folded children may still
  // rank them while being read); a failed read restores its row through markPriorityRead.
  const releasingKeys = useRef(new Map<string, number>());
  const [, setReleaseVersion] = useState(0);
  const rankOf = new Map<string, ThreadPriorityRank>();
  const pinned: EnvironmentThreadShell[] = [];
  const priority: EnvironmentThreadShell[] = [];
  const threads: EnvironmentThreadShell[] = [];
  for (const thread of fold.roots) {
    const key = keyOf(thread);
    const lifted = liftedPriorityRank(ownRank(thread), fold.liftByKey.get(key));
    if (lifted !== null && !releasingKeys.current.has(key)) releasedKeys.current.delete(key);
    const rank = holdThreadPriorityRank({ rank: lifted, key, settledOverride: thread.settledOverride, holds: holds.current, released: releasedKeys.current.has(key) });
    const isPinned = thread.pinnedAt != null;
    const section = resolveThreadListSection({ snoozed: false, settled: !isPinned && rank === null, pinned: isPinned, priority: rank !== null });
    if (rank !== null) rankOf.set(key, rank);
    if (section === "priority") priority.push(thread);
    else if (section === "pinned") pinned.push(thread);
    else threads.push(thread);
  }
  holds.current = new Map(priority.map((thread) => [keyOf(thread), thread.settledOverride]));
  const pinnedRows = sortPinnedThreadsByOrderKey(pinned);
  const priorityRows = sortPriorityThreadsForSidebar(priority, rankOf);
  threads.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));

  const [tailCount, setTailCount] = useState(SETTLED_TAIL_INITIAL_COUNT);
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

  // v1 useLaunchGroups (lifted): expansion remembered across sessions, the open thread's groups opened (and written so
  // they stay open), a collapse on the open thread's path held until the route changes, "+N more" for the session.
  const groups = useLaunchGroups(fold, activeKey);
  const [renaming, setRenaming] = useState<{ key: string; title: string } | null>(null);
  // v1 Sidebar.tsx:2436-2690 (handleThreadContextMenu): build the menu, show it, run the picked action.
  const openMenu = (key: string, position: { x: number; y: number }, fromSearch = false) => {
    const card = cardByKey.get(key);
    if (!card) return;
    const { items, snoozePresets } = threadMenuItems(card, new Date(), { fromSearch });
    const id = card.id as string;
    const copy = (text: string, what: string) => {
      const failed = () => props.onError(`Could not copy the ${what}: the clipboard is not available.`);
      if (!navigator.clipboard) return failed();
      navigator.clipboard.writeText(text).catch(failed);
    };
    void showContextMenuFallback(items, position).then((picked) => {
      if (picked === null) return;
      runThreadMenuPick(picked, card, snoozePresets, new Date(), {
        pin: () => props.onPin(id, topOfPinnedRunOrderKey(shells.filter((t) => t.pinnedAt != null).map((t) => t.pinOrderKey))),
        unpin: () => props.onUnpin(id),
        settle: () => props.onSettle(id),
        unsettle: () => props.onUnsettle(id),
        snooze: (snoozedUntil) => props.onSnooze(id, snoozedUntil),
        unsnooze: () => props.onUnsnooze(id),
        setAutoSettle: (enabled) => props.onSetAutoSettle(id, enabled),
        rename: () => setRenaming({ key, title: card.title }),
        archive: () => props.onArchive(id),
        copy,
      });
    });
  };

  const threadIdOf = (ref: ScopedThreadRef) => ref.threadId as string;
  const renderRow = (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string): ReactNode => {
    const key = keyOf(thread);
    const card = cardByKey.get(key)!;
    const children = fold.childrenByParentKey.get(key);
    const expanded = groups.isExpanded(key);
    return (
      <SortableThreadRow
        key={key}
        sortableId={key}
        sortableDisabled
        contextDrag={false}
        thread={thread}
        section={section}
        reorderable={false}
        dropPending={false}
        openSubagent={null}
        childAttention={liftedChildAttention(fold.liftByKey.get(key))}
        launchGroup={
          children === undefined ? undefined : (
            <SidebarLaunchGroup
              parentKey={key}
              threads={children}
              stateByKey={fold.stateByKey}
              shownChildren={groups.shownChildren(key)}
              expanded={expanded}
              onToggle={groups.toggle}
              onShowAll={groups.showAll}
              renderRow={(child) => renderRow(child, section, key)}
            />
          )
        }
        onOpenDelegatedChild={(ref) => props.onOpenThread(threadIdOf(ref))}
        onStopDelegatedChild={noop}
        onDelegatedChildContextMenu={noop}
        isStoppingOpenSubagent={false}
        variant="card"
        navigationParent={parentKey ?? (section === "settled" ? "shelf:settled" : undefined)}
        variantAction="settle"
        settlementSupported={false}
        snoozeSupported={false}
        pinningSupported
        isPinned={thread.pinnedAt != null}
        dropVerb={null}
        dragOverPinned={false}
        sweepAction={null}
        snoozeWakeLabelText={null}
        wokeAt={null}
        isActive={key === activeKey}
        isRouteThread={key === activeKey}
        readOpensPullRequestsInRightPanel={() => false}
        jumpLabel={null}
        currentEnvironmentId={GOAT2_ENVIRONMENT_ID}
        environmentLabel={null}
        environmentHueClassName=""
        environmentMachine="server"
        {...rowProject(thread, card)}
        providerEntryByInstanceId={providerEntriesOf(props.providers)}
        timestampFormat="locale"
        onThreadClick={(_event, ref) => props.onOpenThread(threadIdOf(ref))}
        onThreadActivate={(ref) => props.onOpenThread(threadIdOf(ref))}
        onStartRename={(_ref, title) => setRenaming({ key, title })}
        onRenameTitleChange={(title) => setRenaming((r) => (r ? { ...r, title } : r))}
        onCommitRename={(ref, title) => {
          setRenaming(null);
          const next = title.trim();
          if (next && next !== thread.title) props.onRename(threadIdOf(ref), next);
        }}
        onCancelRename={() => setRenaming(null)}
        isRenaming={renaming?.key === key}
        renamingTitle={renaming?.key === key ? renaming.title : ""}
        onContextMenu={(_ref, position) => openMenu(key, position)}
        onSettle={noop}
        onActionSweepStart={noop}
        onUnsettle={noop}
        onSnooze={noop}
        onUnsnooze={noop}
        onUnpin={(ref) => props.onUnpin(threadIdOf(ref))}
        onAcknowledgeWoke={noop}
      />
    );
  };

  const itemsKey = [...priorityRows, ...pinnedRows, ...shelf.rendered].map(keyOf).join("\n") + (props.foldOpen ? "+" : "-");
  const motion = useRef<ReturnType<typeof createSidebarListMotion> | null>(null);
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

  // v1 Priority read actions: the rows' own unread completions plus unread work folded under them.
  const withFolded = (plan: ThreadPriorityReadPlan<EnvironmentThreadShell>) =>
    withFoldedUnseen(plan, {
      rows: priorityRows,
      unseenUnder: (key) => foldedUnseenUnder(fold, key),
      canOperate: () => true,
      liftedOnly: (row) => ownRank(row) === null,
    });
  const markReadTargets = selectPriorityMarkReadTargets({ threads: priorityRows, localLastVisitedAtByKey: {}, canOperate: () => true });
  // Rows marked read leave Priority (a hold would keep them); a failed read restores its row.
  const markReadPlan = withFolded({ markRead: markReadTargets, releaseKeys: markReadTargets.map(keyOf) });
  const clearPlan = withFolded(
    selectPriorityClear({
      threads: priorityRows,
      localLastVisitedAtByKey: {},
      wokeAtByKey: new Map(),
      attentionByOwnerKey: new Map(priorityRows.filter((row) => liftedChildAttention(fold.liftByKey.get(keyOf(row)))).map((row) => [keyOf(row), true])),
      canOperate: () => true,
    }),
  );
  const runRead = (plan: ThreadPriorityReadPlan<EnvironmentThreadShell>) => {
    const counts = releasingKeys.current;
    for (const key of plan.releaseKeys) counts.set(key, (counts.get(key) ?? 0) + 1);
    void markPriorityRead({
      plan,
      release: (keys) => {
        for (const key of keys) releasedKeys.current.add(key);
        setReleaseVersion((v) => v + 1);
      },
      restore: (key) => {
        releasedKeys.current.delete(key);
        setReleaseVersion((v) => v + 1);
      },
      visit: async (thread) => ((await props.onMarkRead(thread.id as string)) ? "visited" : "failed"),
    }).finally(() => {
      for (const key of plan.releaseKeys) {
        const n = (counts.get(key) ?? 1) - 1;
        if (n > 0) counts.set(key, n); else counts.delete(key);
      }
      setReleaseVersion((v) => v + 1);
    });
  };
  // Unread is a bold title (structure/71 O-4), whatever the row's status slot shows (running, waiting, failed...).
  const unreadRules = shells
    .filter((t) => cardByKey.get(keyOf(t))?.unread === true)
    .map((t) => ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(keyOf(t)) + '"] span[dir] { font-weight: 600; }')
    .join("\n");
  return (
    <InThreadSidebar value={true}>
    <DndContext>
      {unreadRules ? <style data-goat2-unread-rows="">{unreadRules}</style> : null}
      {isSearching ? (
        // v1 Sidebar.tsx:2803-2902: the search results replace the list while the person searches.
        searchResults.length > 0 ? (
          <ul id="sidebar-thread-search-results" role="listbox" aria-label="Thread search results" className="flex flex-col gap-px">
            {searchResults.map((thread, index) => {
              const key = keyOf(thread);
              const card = cardByKey.get(key)!;
              return (
                <SidebarSearchResultRow
                  key={key}
                  isSettled={thread.pinnedAt == null && ownRank(thread) === null}
                  thread={thread}
                  {...rowProject(thread, card)}
                  environmentLabel={null}
                  environmentMachine="server"
                  providerEntryByInstanceId={providerEntriesOf(props.providers)}
                  isHighlighted={activeResultIndex(search) === index}
                  isRouteActive={key === activeKey}
                  resultId={`sidebar-thread-search-result-${index}`}
                  searchMatch={null}
                  searchQuery={search.query}
                  onHighlight={() => setThreadSidebarHighlight(thread.id as string)}
                  onSelect={() => { clearThreadSidebarSearch(); props.onOpenThread(thread.id as string); }}
                  onContextMenu={(_ref, position) => openMenu(key, position, true)}
                  onFileDropThreads={noop}
                />
              );
            })}
          </ul>
        ) : (
          <p role="status" className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground">No threads found</p>
        )
      ) : (
      <SortableContext items={[]}>
        <ul ref={attachList} role="presentation" data-goat2-thread-list="" className="relative flex flex-1 flex-col gap-px">
          {priorityRows.length > 0 ? (
            <SidebarPriorityHeader
              key="priority-header"
              count={priorityRows.length}
              canMarkAllRead={markReadPlan.markRead.length > 0}
              onMarkAllRead={() => runRead(markReadPlan)}
              canClearRead={clearPlan.releaseKeys.length > 0}
              onClearRead={() => runRead(clearPlan)}
            />
          ) : null}
          {priorityRows.map((thread) => renderRow(thread, "priority"))}
          {/* Pinned comes after Priority, as v1 lists them (Sidebar.tsx:3131-3208). */}
          {pinnedRows.length > 0 ? (
            <li key="pinned-header" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
              <span className="text-xs font-medium text-sidebar-foreground">Pinned</span>
            </li>
          ) : null}
          {pinnedRows.map((thread) => renderRow(thread, "pinned"))}
          <SidebarSectionHeader
            key="settled-shelf-header"
            marker="settled-header"
            className="mt-auto"
            label="Threads"
            count={shelf.count}
            toggle={{ expanded: props.foldOpen, onToggle: () => props.onFoldOpenChange(!props.foldOpen) }}
          />
          {shelf.rendered.map((thread) => renderRow(thread, "settled"))}
          {hiddenCount > 0 ? (
            <li className="list-none">
              <button
                type="button"
                data-sidebar-row="settled:more"
                data-sidebar-parent="shelf:settled"
                onClick={() => setTailCount((n) => n + SETTLED_TAIL_PAGE_COUNT)}
                className="flex h-9 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-left text-sm text-sidebar-muted-foreground/55 hover:bg-sidebar-row-hover hover:text-sidebar-foreground redesign:text-sidebar-muted-foreground"
              >
                <ChevronDownIcon aria-hidden className="size-4 shrink-0" />
                {"Show " + Math.min(hiddenCount, SETTLED_TAIL_PAGE_COUNT) + " more"}
              </button>
            </li>
          ) : null}
        </ul>
      </SortableContext>
      )}
    </DndContext>
    </InThreadSidebar>
  );
}
