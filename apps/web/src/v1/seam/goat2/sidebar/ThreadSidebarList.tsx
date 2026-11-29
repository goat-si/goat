// GOAT 2 seam (lane F, wp8 / thread sidebar, structure/72; owner 2026-11-29: the thread view renders from v1 components):
// the thread sidebar's list, drawn with v1's own rows and logic. Every row is the lifted v1 SortableThreadRow /
// SidebarThreadRow in its two-line "card" variant (owner: one row look everywhere, nested children included; v1's slim
// variant and resolveNestedRowVariant are not used). Launched children fold under their launcher with the lifted
// SidebarLaunchGroup (v1 foldLaunchedThreads, LAUNCH_GROUP_CHILD_LIMIT 5, liftedPriorityRank); Priority ranks are
// v1's resolveThreadPriorityRank with its read holds (holdThreadPriorityRank, "Clear read"); the Threads fold is v1's
// settled shelf (projectSettledLaunchShelf: newest 10, "Show 25 more", the open thread always listed) under v1's
// SidebarSectionHeader; motion is v1's createSidebarListMotion. Cards become v1 shells in cardShell.ts.
// Recorded GOAT 2 deltas (structure/72): three blocks only, Priority, Pinned, Threads in v1's order (v1 also lists
// Active and the Working / Snoozed / Settled shelves); the Pinned label uses v1's "Threads" header markup
// (Sidebar.tsx:3146-3154; v1 shows "Pinned" only while dragging); the fold is labelled "Threads"; no drag or
// multi-select yet; launch summary dots in GOAT 2 colours (sidebar.css). Rename (double click) sends rename_thread.
// Row actions (P5-U): the row's Settle / Un-settle / Wake buttons and snooze clock menu, and its context menu, are v1's
// (SidebarThreadRow, SidebarSnoozeMenuButton, threadActionMenu.logic buildThreadActionMenuItems shown through
// api.contextMenu.show as v1 Sidebar.tsx:2440-2690 does, CustomSnoozeDialog), with v1's toasts and v1's move to the next
// row when the open thread is settled or snoozed (Sidebar.tsx:1320-1372 planForwardNavigation). GOAT 2 deltas: a
// snoozed thread sits in the Threads fold instead of a Snoozed shelf (PART5.md default) as v1's card row, which has no
// wake label or Wake button (v1 draws those on the shelf's slim rows), so it wakes from the menu's Wake thread; the
// clock mark waits for the Paper Part 5 boards. Menu items without a GOAT 2 frame yet (Mark
// unread, Project settings, Delete, Regenerate title, Fork) show v1's disabled state or are left out as v1 leaves out
// unsupported ones.
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { DndContext } from "@dnd-kit/core";
import { SortableContext } from "@dnd-kit/sortable";
import * as Schema from "effect/Schema";
import { OrchestrationProjectShell, ProviderDriverKind, ProviderInstanceId, isSideChatThread, type ScopedThreadRef } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { threadRuntimeCanArchive, type EnvironmentProject, type EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { canSnooze, effectiveSnoozed, snoozeWakeLabel, type SnoozePreset } from "@goat/client-runtime/state/thread-settled";
import {
  foldLaunchedThreads,
  foldedUnseenUnder,
  launchRootKey,
  liftedChildAttention,
  liftedPriorityRank,
} from "@goat/client-runtime/state/launch-fold";
import {
  holdThreadPriorityRank,
  isThreadWoke,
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
import { resolveSidebarThreadPresentation, searchSidebarThreads, shouldNavigateAfterThreadPark, sortPriorityThreadsForSidebar, type SidebarSection } from "../../../components/Sidebar.logic.ts";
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
import { environmentProjectsOf, scopedProjectKeysOf, sidebarProjectGroupsOf } from "./sidebarProjects.ts";
import { buildThreadActionMenuItems, canMarkLatestRunUnread, type ThreadActionMenuId } from "../../../components/threadActionMenu.logic.ts";
import { useSidebarSnooze } from "../../../components/Sidebar.snooze.ts";
import { CustomSnoozeDialogHost, requestCustomSnooze } from "../../../components/CustomSnoozeDialog.tsx";
import { ToastProvider, stackedThreadToast, toastManager } from "../../../components/ui/toast.tsx";
import { useCopyToClipboard } from "../../../hooks/useCopyToClipboard.ts";
import { useDeadlinePassed } from "../../../hooks/useDeadline.ts";
import { readLocalApi } from "../../../localApi.ts";
import { copyThreadReference } from "../../../lib/copyThreadReference.ts";
import { threadChipCopyTarget } from "@goat/client-runtime/thread-reference";
import { createSidebarListMotion } from "../../../components/Sidebar.motion.ts";
import { ChevronDownIcon } from "../../../components/solar/index.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardShell, projectFolderOf, snoozeWakeOf, type Goat2SidebarCard } from "./cardShell.ts";
import { InThreadSidebar } from "./inThreadSidebar.ts";
import "./sidebar.css";

// v1 Sidebar.tsx:289-290.
const SETTLED_TAIL_INITIAL_COUNT = 10;
const SETTLED_TAIL_PAGE_COUNT = 25;
// How long a settled or snoozed open thread waits for its card change before the list stops trying to move on (a lost
// update; the person can still move on by hand). Opening another thread ends the wait at once.
const PARK_WAIT_MS = 30_000;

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
  /** Thread actions (P5-U): each answers null when the host took it, else the host's refusal message. */
  readonly onSettle: (threadId: string) => Promise<string | null>;
  readonly onUnsettle: (threadId: string) => Promise<string | null>;
  readonly onSnooze: (threadId: string, snoozedUntil: string) => Promise<string | null>;
  readonly onUnsnooze: (threadId: string) => Promise<string | null>;
  readonly onSetAutoSettle: (threadId: string, enabled: boolean) => Promise<string | null>;
  readonly onArchive: (threadId: string) => Promise<string | null>;
  /** Opens a new thread draft (v1 handleNewThread when no next row is left after parking the open thread). */
  readonly onNewThread: () => void;
  /** The person saw a snooze wake (opened the woken thread, dismissed its Woke pill, or a Priority read action). */
  readonly onAcknowledgeWoke: (threadId: string, wokeAt: string) => void;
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

const noop = () => {};
const NO_PROJECTS: ReadonlyArray<WireProject> = [];

/** v1 menu items GOAT 2 has no host frame for yet: shown in v1's disabled state (P5-T delete / mark unread, P5-P
 * project settings). */
const NO_FRAME_YET: ReadonlySet<ThreadActionMenuId> = new Set(["mark-unread", "project-settings", "delete"]);

export function ThreadSidebarList(props: ThreadSidebarListProps) {
  const { cards, activeThreadId } = props;
  // The list's clock (v1 useNowAfter, hooks/useDeadline.ts): read at mount, on every card change and when the earliest
  // snooze wake passes. A bare new Date() here would be memoized by the React Compiler, so a wake with no card change
  // would never re-rank the list (P5-U review r1).
  const [wakeAt, setWakeAt] = useState<number | null>(null);
  const wakePassed = useDeadlinePassed(wakeAt);
  const [clock, setClock] = useState(() => ({ cards, wakeAt, wakePassed, ms: Date.now() }));
  if (clock.cards !== cards || clock.wakeAt !== wakeAt || clock.wakePassed !== wakePassed) {
    // oxlint-disable-next-line react/purity -- the clock is re-read only in this render-phase adjustment, as v1 useNowAfter.
    setClock({ cards, wakeAt, wakePassed, ms: Date.now() });
  }
  const now = new Date(clock.ms).toISOString();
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
  const activeKey = activeThreadId ? scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, activeThreadId as never)) : null;
  // v1 threadWokeAt: a snooze that ran out (or a hand raised while snoozed) ranks the thread in Priority until a visit
  // after the wake (isThreadWoke against the shell's lastVisitedAt, which carries the person's seen wake: cardShell.ts).
  // GOAT 2's host retires a snooze that ran out (P5-T timer: snoozedUntil cleared, lastSnoozeWakeAt = the expired
  // snoozedUntil), where v1 kept the past snoozedUntil, so a retired snooze wakes at lastSnoozeWakeAt. The host stamps
  // that field too when the person wakes or pins a snoozed thread; those wakes are acknowledged below.
  const rawWokeAt = (thread: EnvironmentThreadShell): string | null => snoozeWakeOf(thread, cardByKey.get(keyOf(thread)), now);
  const ownRank = (thread: EnvironmentThreadShell): ThreadPriorityRank | null =>
    resolveThreadPriorityRank({ thread, wokeAt: rawWokeAt(thread), hasChildAttention: false });
  const wokeAtOf = (thread: EnvironmentThreadShell): string | null => {
    const wokeAt = rawWokeAt(thread);
    return isThreadWoke(wokeAt, thread.lastVisitedAt ?? undefined) ? wokeAt : null;
  };
  // The header's project scope (v1 projectScopeKeys) arranges finished history; active work stays listed
  // (v1 isInSidebarProjectScope). Search lists v1's title matches over the same rows (Sidebar.tsx:1125-1126).
  const search = useThreadSidebarSearch();
  const isSearching = search.query.trim().length > 0;
  const chosenKeys = scopedProjectKeysOf(sidebarProjectGroupsOf(environmentProjectsOf(props.projects ?? NO_PROJECTS)), search.scopeKeys);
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
  // The earliest snooze wake among the rows: the list re-reads the clock then (v1 effectiveSnoozed wakes at snoozedUntil).
  let nextWakeMs: number | null = null;
  for (const thread of fold.roots) {
    const key = keyOf(thread);
    const lifted = liftedPriorityRank(ownRank(thread), fold.liftByKey.get(key));
    if (lifted !== null && !releasingKeys.current.has(key)) releasedKeys.current.delete(key);
    const rank = holdThreadPriorityRank({ rank: lifted, key, settledOverride: thread.settledOverride, holds: holds.current, released: releasedKeys.current.has(key) });
    const isPinned = thread.pinnedAt != null;
    const snoozed = effectiveSnoozed(thread, { now });
    if (snoozed && thread.snoozedUntil != null) {
      const wakeMs = Date.parse(thread.snoozedUntil);
      if (nextWakeMs === null || wakeMs < nextWakeMs) nextWakeMs = wakeMs;
    }
    // A snoozed thread waits in the Threads fold (GOAT 2 has no Snoozed shelf); v1 lets snooze win over Priority.
    const section = resolveThreadListSection({ snoozed, settled: !isPinned && rank === null, pinned: isPinned, priority: rank !== null });
    if (rank !== null) rankOf.set(key, rank);
    if (section === "priority") priority.push(thread);
    else if (section === "pinned") pinned.push(thread);
    else threads.push(thread);
  }
  if (nextWakeMs !== wakeAt) setWakeAt(nextWakeMs);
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
  const snooze = useSidebarSnooze("locale");

  // v1 Sidebar.tsx:1320-1343 planForwardNavigation: parking the open thread moves to the next row that stays in the
  // list (Priority and Pinned here; the Threads fold is v1's settled shelf), else to a new thread draft.
  const latest = useRef({ activeKey, shellByKey: new Map<string, EnvironmentThreadShell>(), stayingKeys: [] as string[] });
  latest.current = {
    activeKey,
    shellByKey: new Map(shells.map((thread) => [keyOf(thread), thread])),
    stayingKeys: [...priorityRows, ...pinnedRows].map(keyOf),
  };
  const planForwardNavigation = (threadKey: string): (() => void) | null => {
    const { activeKey: routeKey, shellByKey, stayingKeys } = latest.current;
    if (routeKey !== threadKey) return null;
    const index = stayingKeys.indexOf(threadKey);
    const rotated = index === -1 ? stayingKeys : [...stayingKeys.slice(index + 1), ...stayingKeys.slice(0, index)];
    const next = rotated.find((key) => key !== threadKey);
    const nextThread = next ? shellByKey.get(next) : undefined;
    return nextThread ? () => props.onOpenThread(nextThread.id as string) : () => props.onNewThread();
  };
  const failureToast = (title: string, message: string) =>
    toastManager.add(stackedThreadToast({ type: "error", title, description: message }));
  // v1 settlingThreadKeysRef / snoozingThreadKeysRef: one request per thread at a time.
  const parking = useRef(new Set<string>());
  // A park the host took, waiting for its card change to reach the list (the command answers first). Checked after each
  // render; dropped once it navigates, the open thread changes, or after PARK_WAIT_MS.
  const pendingPark = useRef<{ key: string; action: "settle" | "snooze"; navigate: () => void; until: number } | null>(null);
  const [, setParkTick] = useState(0);
  // Opening a woken thread sees its wake (v1 markThreadVisited on the route thread); the hold keeps the row in Priority
  // while the list stays up.
  const activeShell = activeKey === null ? undefined : shells.find((thread) => keyOf(thread) === activeKey);
  const activeWokeAt = activeShell === undefined ? null : wokeAtOf(activeShell);
  const acknowledgeWoke = useRef(props.onAcknowledgeWoke);
  acknowledgeWoke.current = props.onAcknowledgeWoke;
  const activeThreadIdForWoke = activeShell === undefined ? null : (activeShell.id as string);
  useEffect(() => {
    if (activeThreadIdForWoke !== null && activeWokeAt !== null) acknowledgeWoke.current(activeThreadIdForWoke, activeWokeAt);
  }, [activeThreadIdForWoke, activeWokeAt]);
  useLayoutEffect(() => {
    const pending = pendingPark.current;
    if (!pending) return;
    const current = latest.current;
    if (current.activeKey !== pending.key || performance.now() > pending.until) {
      pendingPark.current = null;
      return;
    }
    if (shouldNavigateAfterThreadPark({ threadKey: pending.key, currentThreadKey: current.activeKey, action: pending.action, now: new Date().toISOString(), thread: current.shellByKey.get(pending.key) ?? null })) {
      pendingPark.current = null;
      pending.navigate();
    }
  });
  // v1 attemptSettle / performSnooze (Sidebar.tsx:1345-1372, 1940-1973): send, then move on if the thread is still open
  // and the host's card shows it parked (shouldNavigateAfterThreadPark).
  const park = (thread: EnvironmentThreadShell, action: "settle" | "snooze", send: () => Promise<string | null>, failureTitle: string) => {
    const key = keyOf(thread);
    if (parking.current.has(key)) return;
    parking.current.add(key);
    const navigate = planForwardNavigation(key);
    void (async () => {
      const refusal = await send();
      parking.current.delete(key);
      if (refusal !== null) return failureToast(failureTitle, refusal);
      if (navigate === null) return;
      pendingPark.current = { key, action, navigate, until: performance.now() + PARK_WAIT_MS };
      setParkTick((n) => n + 1);
    })();
  };
  const attemptSettle = (thread: EnvironmentThreadShell) => park(thread, "settle", () => props.onSettle(thread.id as string), "Failed to settle thread");
  const attemptSnooze = (thread: EnvironmentThreadShell, preset: Pick<SnoozePreset, "snoozedUntil">) =>
    park(thread, "snooze", () => props.onSnooze(thread.id as string, preset.snoozedUntil), "Failed to snooze thread");
  const attempt = (send: () => Promise<string | null>, failureTitle: string) => {
    void send().then((refusal) => { if (refusal !== null) failureToast(failureTitle, refusal); });
  };
  // The person's own wake (Wake thread, or pinning a snoozed thread) stamps lastSnoozeWakeAt on the host: once that
  // card arrives the wake counts as seen, so it never shows as Woke (v1 cleared snoozedUntil and had no such field).
  const manualWakes = useRef(new Map<string, { before: string | null; until: number }>());
  const rememberManualWake = (thread: EnvironmentThreadShell) => {
    if (thread.snoozedUntil == null) return;
    const id = thread.id as string;
    manualWakes.current.set(id, { before: cardByKey.get(keyOf(thread))?.lastSnoozeWakeAt ?? null, until: performance.now() + PARK_WAIT_MS });
  };
  useLayoutEffect(() => {
    for (const [id, wake] of manualWakes.current) {
      const stamped = props.cards[id]?.lastSnoozeWakeAt ?? null;
      if (stamped !== null && stamped !== wake.before) {
        manualWakes.current.delete(id);
        acknowledgeWoke.current(id, stamped);
      } else if (performance.now() > wake.until) manualWakes.current.delete(id);
    }
  });
  const attemptUnsnooze = (thread: EnvironmentThreadShell) => {
    rememberManualWake(thread);
    attempt(() => props.onUnsnooze(thread.id as string), "Failed to wake thread");
  };
  const attemptPin = (thread: EnvironmentThreadShell) => {
    rememberManualWake(thread);
    props.onPin(thread.id as string, topOfPinnedRunOrderKey(shells.filter((t) => t.pinnedAt != null).map((t) => t.pinOrderKey)));
  };
  // v1 useThreadActions archiveThread (:381-435): refused while running; archiving the open thread opens a new draft.
  const attemptArchive = (thread: EnvironmentThreadShell) => {
    const wasOpen = keyOf(thread) === latest.current.activeKey;
    void props.onArchive(thread.id as string).then((refusal) => {
      if (refusal !== null) return failureToast("Failed to archive thread", refusal);
      if (wasOpen && latest.current.activeKey === keyOf(thread)) props.onNewThread();
    });
  };
  // v1 Sidebar.tsx:754-808 copy hooks, same toasts.
  const { copyToClipboard: copyPathToClipboard } = useCopyToClipboard<{ path: string }>({
    onCopy: ({ path }) => { toastManager.add({ type: "success", title: "Path copied", description: path }); },
    onError: (error) => { failureToast("Failed to copy path", error instanceof Error ? error.message : "An error occurred."); },
  });
  const { copyToClipboard: copyThreadIdToClipboard } = useCopyToClipboard<{ threadId: string }>({
    onCopy: ({ threadId }) => { toastManager.add({ type: "success", title: "Thread ID copied", description: threadId }); },
    onError: (error) => { failureToast("Failed to copy thread ID", error instanceof Error ? error.message : "An error occurred."); },
  });

  // v1 Sidebar.tsx:2440-2690: the row's context menu, built by v1 buildThreadActionMenuItems and shown through
  // api.contextMenu.show (GOAT 2: v1's DOM menu, contextMenuFallback.ts).
  const showThreadMenu = async (thread: EnvironmentThreadShell, position: { x: number; y: number }, options: { readonly fromSearch?: boolean } = {}) => {
    const api = readLocalApi();
    if (!api) return;
    const key = keyOf(thread);
    const card = cardByKey.get(key);
    const now = new Date().toISOString();
    const isPinned = thread.pinnedAt != null;
    const snoozePresets = snooze.resolveSnoozePresets(new Date(), thread.environmentId);
    const items = buildThreadActionMenuItems({
      canOperate: true,
      // v1 Sidebar.tsx:2505 canRename: !fromSearch (a search result has no inline title to edit).
      canRename: options.fromSearch !== true,
      branch: null,
      projectFilter: null,
      isPinned,
      isSettled: thread.settledOverride === "settled",
      autoSettleEnabled: thread.autoSettleDisabledAt == null,
      isSnoozed: effectiveSnoozed(thread, { now }),
      canSnoozeNow: canSnooze(thread, { now }),
      isRegeneratingTitle: false,
      isRunning: !threadRuntimeCanArchive(thread.runtime),
      hasCompletedRun: canMarkLatestRunUnread(thread.latestRun),
      canShareWithGuest: false,
      canTurnIntoProject: false,
      fork: null,
      supports: { settlement: true, autoSettleOptOut: true, snooze: true, pinning: true, titleRegeneration: false },
      snoozePresets,
      snoozeLabels: snooze.snoozeLabels,
    }).map((item) => (NO_FRAME_YET.has(item.id) ? { ...item, disabled: true } : item));
    const clicked = await api.contextMenu.show(items, position);
    if (clicked === null) return;
    if (clicked.startsWith("snooze:")) {
      const preset =
        clicked === "snooze:custom"
          ? await requestCustomSnooze()
          : snooze.pickSnoozePreset(snoozePresets, clicked.slice("snooze:".length), thread.environmentId);
      if (preset) attemptSnooze(thread, preset);
      return;
    }
    const id = thread.id as string;
    switch (clicked) {
      case "settle":
        return attemptSettle(thread);
      case "unsettle":
        return attempt(() => props.onUnsettle(id), "Failed to un-settle thread");
      case "unsnooze":
        return attemptUnsnooze(thread);
      case "pin":
        return attemptPin(thread);
      case "unpin":
        return props.onUnpin(id);
      case "auto-settle:enabled":
      case "auto-settle:disabled":
        return attempt(() => props.onSetAutoSettle(id, clicked === "auto-settle:enabled"), "Failed to update auto-settle");
      case "rename":
        return setRenaming({ key, title: thread.title });
      case "copy-path": {
        const path = card?.engine.cwd || null;
        if (!path) {
          failureToast("Path unavailable", "This thread does not have a workspace path to copy.");
          return;
        }
        return copyPathToClipboard(path, { path });
      }
      case "copy-thread":
        return void copyThreadReference(threadChipCopyTarget(scopeThreadRef(thread.environmentId, thread.id), thread.title));
      case "copy-thread-id":
        return copyThreadIdToClipboard(id, { threadId: id });
      case "archive":
        return attemptArchive(thread);
      default:
        return;
    }
  };

  const threadIdOf = (ref: ScopedThreadRef) => ref.threadId as string;
  const renderRow = (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string): ReactNode => {
    const key = keyOf(thread);
    const card = cardByKey.get(key)!;
    const children = fold.childrenByParentKey.get(key);
    const expanded = groups.isExpanded(key);
    const snoozed = effectiveSnoozed(thread, { now });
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
        variantAction={resolveSidebarThreadPresentation({ snoozed, settled: thread.settledOverride === "settled" }).action}
        settlementSupported
        snoozeSupported
        pinningSupported
        isPinned={thread.pinnedAt != null}
        dropVerb={null}
        dragOverPinned={false}
        sweepAction={null}
        snoozeWakeLabelText={snoozed && thread.snoozedUntil != null ? snoozeWakeLabel(thread.snoozedUntil, { now }) : null}
        wokeAt={wokeAtOf(thread)}
        isActive={key === activeKey}
        isRouteThread={key === activeKey}
        readOpensPullRequestsInRightPanel={() => false}
        jumpLabel={null}
        currentEnvironmentId={GOAT2_ENVIRONMENT_ID}
        environmentLabel={null}
        environmentHueClassName=""
        environmentMachine="server"
        project={projectOf(card)}
        projectDisplayName={projectFolderOf(card) || null}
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
        onContextMenu={(_ref, position) => void showThreadMenu(thread, position)}
        onSettle={() => attemptSettle(thread)}
        onActionSweepStart={noop}
        onUnsettle={(ref) => attempt(() => props.onUnsettle(threadIdOf(ref)), "Failed to un-settle thread")}
        onSnooze={(_ref, preset) => attemptSnooze(thread, preset)}
        onUnsnooze={() => attemptUnsnooze(thread)}
        onUnpin={(ref) => props.onUnpin(threadIdOf(ref))}
        onAcknowledgeWoke={(ref) => {
          const wokeAt = wokeAtOf(thread);
          if (wokeAt !== null) props.onAcknowledgeWoke(threadIdOf(ref), wokeAt);
        }}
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
  // Woke rows (v1 wokeAtByKey): Mark all read and Clear read count as seeing their wake.
  const wokeAtByKey = new Map(priorityRows.map((row) => [keyOf(row), wokeAtOf(row)] as const));
  const markReadTargets = selectPriorityMarkReadTargets({ threads: priorityRows, localLastVisitedAtByKey: {}, wokeAtByKey, canOperate: () => true });
  // Rows marked read leave Priority (a hold would keep them); a failed read restores its row.
  const markReadPlan = withFolded({ markRead: markReadTargets, releaseKeys: markReadTargets.map(keyOf) });
  const clearPlan = withFolded(
    selectPriorityClear({
      threads: priorityRows,
      localLastVisitedAtByKey: {},
      wokeAtByKey,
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
      visit: async (thread) => {
        const wokeAt = wokeAtByKey.get(keyOf(thread)) ?? null;
        if (wokeAt !== null) props.onAcknowledgeWoke(thread.id as string, wokeAt);
        return (await props.onMarkRead(thread.id as string)) ? "visited" : "failed";
      },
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
    <ToastProvider>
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
                  project={projectOf(card)}
                  projectDisplayName={projectFolderOf(card) || null}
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
                  onContextMenu={(_ref, position) => void showThreadMenu(thread, position, { fromSearch: true })}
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
    {/* v1 mounts the custom snooze dialog once (CustomSnoozeDialogHost); the row menu and the clock menu ask it. */}
    <CustomSnoozeDialogHost />
    </ToastProvider>
    </InThreadSidebar>
  );
}
