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
// (Sidebar.tsx:3146-3154; v1 shows "Pinned" only while dragging); the fold is labelled "Threads"; pinned rows reorder
// by drag (v1 Sidebar.tsx:1796-1945 "reorder-pinned": SidebarPointerSensor, planPinnedReorder, one reorder_pinned_thread
// per changed key, the dropped order held until the cards carry it), but no drag into or out of Pinned, no settle or
// wake by drag, no context drag and no multi-select yet; the row's context menu is v1's buildThreadActionMenuItems
// (threadMenu.ts: pin, settle, snooze with v1's Custom… dialog (P5-U), rename, auto-settle, copy, project settings,
// archive, delete, regenerate title live; mark unread shown disabled until its host command lands); launch
// summary dots in GOAT 2 colours (sidebar.css). Rename (double click or the menu) sends rename_thread.
import { goat2PerfHook } from "../../../../host/perfHook.ts";
import { cardSnoozed } from "../../../../host/cardSnooze.ts";
import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { DndContext, closestCenter, useSensor, useSensors, type CollisionDetection, type DragEndEvent } from "@dnd-kit/core";
import { SortableContext, arrayMove, verticalListSortingStrategy } from "@dnd-kit/sortable";
import { restrictToFirstScrollableAncestor, restrictToVerticalAxis } from "@dnd-kit/modifiers";
import * as Schema from "effect/Schema";
import { OrchestrationProjectShell, ProviderDriverKind, ProviderInstanceId, isSideChatThread, type ScopedThreadRef } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import {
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
import { pinOrderKeyBetween, planPinnedReorder, sortPinnedThreadsByOrderKey } from "@goat/client-runtime/state/thread-sort";
import { snoozeWakeLabel, type SnoozePreset } from "@goat/client-runtime/state/thread-settled";
import {
  nextShownOrder,
  threadSearchMatchKey,
  threadSearchSubject,
  type ShownOrder,
} from "@goat/client-runtime/state/thread-search";
import { foldSearchQuery, rankMessageMatches } from "@goat/shared/paletteSearch";
import { projectSettledLaunchShelf } from "../../../components/sidebar/settledLaunchShelf.ts";
import { SidebarSectionHeader } from "../../../components/sidebar/SidebarListMarkers.tsx";
import { SidebarPriorityHeader } from "../../../components/sidebar/SidebarPriorityHeader.tsx";
import { buildSidebarSubagentIndex, searchSidebarThreads, sortPriorityThreadsForSidebar, type SidebarSection } from "../../../components/Sidebar.logic.ts";
import { isInSidebarProjectScope } from "../../../components/sidebar/projectScope.ts";
import { completeSidebarRouteReveal, resolveSidebarRouteReveal } from "../../../components/sidebar/routeReveal.ts";
import { useThreadSearch } from "../../state/queries.ts";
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
import { SIDEBAR_DRAG_DISTANCE, SidebarPointerSensor } from "../../../components/Sidebar.pointer.ts";
import { ChevronDownIcon } from "../../../components/solar/index.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardShell, projectFolderOf, type Goat2SidebarCard } from "./cardShell.ts";
import { foldLaunchedThreadsByFamily } from "./launchFoldFamilies.ts";
import { InThreadSidebar } from "./inThreadSidebar.ts";
import { showContextMenuFallback } from "../../../contextMenuFallback.ts";
import { CustomSnoozeDialogHost, requestCustomSnooze } from "../../../components/CustomSnoozeDialog.tsx";
import { useClientSettings } from "../../hooks/useSettings.ts";
import { useNavigate } from "../../npm/tanstack-react-router";
import { runThreadMenuPick, threadMenuItems } from "./threadMenu.ts";
import { openSubagent } from "./subagentIndex.ts";
import "./sidebar.css";

const DND_MODIFIERS = [restrictToVerticalAxis, restrictToFirstScrollableAncestor];
const SEARCH_ENVIRONMENT_IDS = [GOAT2_ENVIRONMENT_ID] as const;
/** A row's wake time for the Snoozed shelf's order (v1 firstValidTimestampMs: no valid time sorts last). */
const wakeMs = (thread: Pick<EnvironmentThreadShell, "snoozedUntil">) => {
  const at = thread.snoozedUntil == null ? Number.NaN : Date.parse(thread.snoozedUntil);
  return Number.isFinite(at) ? at : Number.POSITIVE_INFINITY;
};
/** How long a taken pinned drop holds its order for cards that never carry its keys (review cc-03 P3). */
const PIN_DROP_SETTLE_MS = 10_000;

/** A pinned drop still being written (v1 optimisticDrop): the shown order and the keys it writes. */
interface PinDrop {
  readonly order: ReadonlyArray<string>;
  readonly assigned: ReadonlyMap<string, string>;
}

/** The pinned rows in a dropped order; rows the drop did not list (pinned since) keep their place after it. */
export function heldPinOrder<T extends Pick<EnvironmentThreadShell, "environmentId" | "id">>(rows: ReadonlyArray<T>, order: ReadonlyArray<string>): T[] {
  const at = new Map(order.map((key, index) => [key, index]));
  const listed = rows.filter((row) => at.has(keyOf(row))).sort((a, b) => at.get(keyOf(a))! - at.get(keyOf(b))!);
  return [...listed, ...rows.filter((row) => !at.has(keyOf(row)))];
}

// v1 Sidebar.tsx:289-290.
const SETTLED_TAIL_INITIAL_COUNT = 10;
const SETTLED_TAIL_PAGE_COUNT = 25;
// GOAT 2 (mesh-30, PRD perf.md #14): Priority and Pinned list this many rows, then a "Show N more" row in the settled
// shelf's markup adds a page. v1 lists every active thread (no cap, no virtualization at 916b5ccc1b2), so thousands of
// running threads across machines made every change re-render and re-measure thousands of rows.
export const SECTION_INITIAL_COUNT = 50;
export const SECTION_PAGE_COUNT = 50;

/** The first count rows, plus the open thread's row when it ranks further down (it is always listed, as the settled
 * shelf keeps it: v1 projectSettledLaunchShelf routeKey); hidden is how many rows are not listed and next how many
 * another page of page rows lists (fewer than page when the open thread's row in that page is already listed). */
export function windowRows<T>(rows: ReadonlyArray<T>, count: number, page: number, keyOf: (row: T) => string, routeKey: string | null): { shown: T[]; hidden: number; next: number } {
  if (rows.length <= count) return { shown: [...rows], hidden: 0, next: 0 };
  const routeAt = routeKey === null ? -1 : rows.findIndex((row) => keyOf(row) === routeKey);
  const listed = (n: number) => Math.min(rows.length, n) + (routeAt >= n ? 1 : 0);
  const shown = rows.slice(0, count);
  if (routeAt >= count) shown.push(rows[routeAt]!);
  return { shown, hidden: rows.length - shown.length, next: listed(count + page) - listed(count) };
}

export interface ThreadSidebarListProps {
  /** Every thread card (bots and archived threads are left out here). */
  readonly cards: Readonly<Record<string, Goat2SidebarCard>>;
  readonly activeThreadId: string | null;
  /** The Threads fold's open state (ui-state, collapsed by default). */
  readonly foldOpen: boolean;
  readonly onFoldOpenChange: (open: boolean) => void;
  /** The Snoozed shelf's open state (ui-state, collapsed by default, as v1's SNOOZED_SHELF_EXPANDED_KEY). */
  readonly snoozedOpen: boolean;
  readonly onSnoozedOpenChange: (open: boolean) => void;
  readonly onOpenThread: (threadId: string) => void;
  /** orderKey null: pin without a key (v1 topOfPinnedRunOrderKey gives none when existing keys are not v1 keys). */
  readonly onPin: (threadId: string, orderKey: string | null) => void;
  readonly onUnpin: (threadId: string) => void;
  /** A pinned row's new order key (host reorder_pinned_thread); false when the host refused it. */
  readonly onReorderPinned: (threadId: string, orderKey: string) => Promise<boolean>;
  readonly onRename: (threadId: string, title: string) => void;
  /** The row menu's thread actions (host settle_thread, unsettle_thread, snooze_thread, unsnooze_thread,
   * set_auto_settle, archive_thread). */
  readonly onSettle: (threadId: string) => void;
  readonly onUnsettle: (threadId: string) => void;
  readonly onSnooze: (threadId: string, snoozedUntil: string) => void;
  readonly onUnsnooze: (threadId: string) => void;
  readonly onSetAutoSettle: (threadId: string, enabled: boolean) => void;
  readonly onArchive: (threadId: string) => void;
  /** The row menu's Regenerate title (host regenerate_thread_title). */
  readonly onRegenerateTitle: (threadId: string) => void;
  /** The row menu's Delete (asks first, then host delete_thread). */
  readonly onDelete: (threadId: string) => void;
  /** The row menu's Project settings: opens Settings › Projects with this project selected (null for ungrouped). */
  readonly onOpenProjectSettings?: (projectId: string | null) => void;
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
const ownRank = (thread: EnvironmentThreadShell): ThreadPriorityRank | null => {
  if (rankCache.has(thread)) return rankCache.get(thread)!;
  const rank = resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false });
  rankCache.set(thread, rank);
  return rank;
};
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
const returnFalse = () => false;
const threadIdOf = (ref: ScopedThreadRef) => ref.threadId as string;
const NO_PROJECTS: ReadonlyArray<WireProject> = [];

/** At most one card update of the list per this many ms while the window is visible (any other prop goes through at once). */
export const VISIBLE_CARDS_INTERVAL_MS = 100;

/** The props the list draws (PRD perf.md #14, mesh-30): a hidden window keeps the list as it was and draws it again, once,
 * when it shows (nothing resubscribes or clears); a visible window takes a change of any prop but cards at once, and
 * new cards at most every VISIBLE_CARDS_INTERVAL_MS, the latest winning. Callbacks are passed as stable wrappers that
 * call the caller's latest one, so a caller that makes new functions on every render (ThreadMode) neither counts as a
 * change nor makes the list draw again. */
function useListProps(props: ThreadSidebarListProps): ShownProps {
  const [hidden, setHidden] = useState(() => typeof document !== "undefined" && document.visibilityState === "hidden");
  useEffect(() => {
    // When the window shows again the rest of the app draws first; the list takes its new cards in a task of its own
    // (the interval timer), so the return is two shorter tasks instead of one long one (mesh-30 return phase).
    const update = () => {
      const nowHidden = document.visibilityState === "hidden";
      if (!nowHidden) shownAt.current = performance.now();
      setHidden(nowHidden);
    };
    document.addEventListener("visibilitychange", update);
    return () => document.removeEventListener("visibilitychange", update);
  }, []);
  const latest = useRef(props);
  useLayoutEffect(() => {
    latest.current = props;
  });
  const wrappers = useRef(new Map<string, (...args: never[]) => unknown>());
  const stable = {} as Record<string, unknown>;
  for (const [key, value] of Object.entries(props)) {
    if (typeof value !== "function") {
      stable[key] = value;
      continue;
    }
    let wrapper = wrappers.current.get(key);
    if (wrapper === undefined) {
      wrapper = (...args: never[]) => (latest.current[key as keyof ThreadSidebarListProps] as (...a: never[]) => unknown)(...args);
      wrappers.current.set(key, wrapper);
    }
    stable[key] = wrapper;
  }
  const next = stable as unknown as ThreadSidebarListProps;
  const held = useRef(next);
  const shownAt = useRef(0);
  // Set by the timer: the interval is up, take the pending cards (whatever the clock says; a frozen test clock included).
  const flush = useRef(false);
  const [, wake] = useState(0);
  let due = false;
  // A hidden window still takes them when the person's read action asks (flush): the read must settle against its card.
  if (!hidden || flush.current) {
    const keys = new Set([...Object.keys(next), ...Object.keys(held.current)]) as Set<keyof ThreadSidebarListProps>;
    const changed = [...keys].filter((k) => !Object.is(next[k], held.current[k]));
    if (changed.length === 0) flush.current = false;
    if (changed.length > 0) {
      const now = performance.now();
      // A change of any other prop (the open thread, the fold, providers) is the person's or the host's and is drawn at
      // once, with the latest cards: the list never shows a new selection over cards older than the props beside it.
      const cardsOnly = changed.length === 1 && changed[0] === "cards";
      if (!cardsOnly || flush.current || now - shownAt.current >= VISIBLE_CARDS_INTERVAL_MS) {
        if (changed.includes("cards")) shownAt.current = now;
        held.current = next;
        flush.current = false;
      } else due = true;
    }
  }
  // New cards that had to wait are drawn when the interval is up (a re-render that takes the latest props).
  useEffect(() => {
    if (!due) return;
    const timer = setTimeout(() => {
      flush.current = true;
      wake((n) => n + 1);
    }, Math.min(VISIBLE_CARDS_INTERVAL_MS, Math.max(0, VISIBLE_CARDS_INTERVAL_MS - (performance.now() - shownAt.current))));
    return () => clearTimeout(timer);
  });
  // The person's own read actions (Clear read, Mark all read) take pending cards at once: their read marks change the
  // cards, and v1's Priority holds decide on the card the list has when the action settles.
  const takePendingCards = useCallback(() => {
    flush.current = true;
    wake((n) => n + 1);
  }, []);
  return { ...held.current, takePendingCards };
}

/** The list's props plus how it asks for pending cards now. */
type ShownProps = ThreadSidebarListProps & { readonly takePendingCards: () => void };

export function ThreadSidebarList(props: ThreadSidebarListProps) {
  return <ThreadSidebarListShown {...useListProps(props)} />;
}

const ThreadSidebarListShown = memo(function ThreadSidebarListShown(props: ShownProps) {
  const { cards, activeThreadId } = props;
  const now = new Date().toISOString();
  const openedChild = openSubagent(cards, activeThreadId);
  const cardList = Object.values(cards);
  const shells: EnvironmentThreadShell[] = [];
  // Every GOAT 2 child is a v1 task.create subagent (lineage subagent, cardShell.ts): no row of its own; it is kept
  // for v1's subagent index, so a child that asks puts its owner row into Priority with the child's request.
  const subagentShells: EnvironmentThreadShell[] = [];
  const cardByKey = new Map<string, Goat2SidebarCard>();
  for (const card of cardList) {
    if (card.parent) {
      const child = cardShell(card, cards);
      if (child) subagentShells.push(child);
      continue;
    }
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
  const routeOwnerId = openedChild?.ownerId ?? activeThreadId;
  const activeKey = routeOwnerId ? scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, routeOwnerId as never)) : null;
  const openChildShell = openedChild ? cardShell(openedChild.child, cards) : null;
  // The header's project scope (v1 projectScopeKeys) arranges finished history; active work stays listed
  // (v1 isInSidebarProjectScope). Search combines v1's title matches with live host message matches (Sidebar.tsx:1095-1140).
  const search = useThreadSidebarSearch();
  const isSearching = search.query.trim().length > 0;
  const threadSearch = useThreadSearch(SEARCH_ENVIRONMENT_IDS, isSearching ? search.query : "");
  const [shownMessageOrder, setShownMessageOrder] = useState<ShownOrder | null>(null);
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
  const nowMs = Date.parse(now);
  const visible = scopedKeys === null ? shells : shells.filter((thread) => isInSidebarProjectScope(thread, scopedKeys));
  const threadByMatchKey = new Map(
    visible.map((thread) => [
      threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
      thread,
    ] as const),
  );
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
  const searchResultIds = searchResults.map((thread) => thread.id as string);
  const searchResultsKey = searchResultIds.join("\n");
  useLayoutEffect(() => { publishThreadSidebarResults(searchResultsKey ? searchResultsKey.split("\n") : []); }, [searchResultsKey]);
  // v1 Sidebar.tsx:1070-1079, 2983-2985: each owner row carries its delegated children's pending request.
  const allShells = subagentShells.length === 0 ? shells : [...shells, ...subagentShells];
  const subagentIndex = buildSidebarSubagentIndex(allShells);
  const attentionByOwnerKey = subagentIndex.attentionByOwnerKey;
  const fold = foldLaunchedThreadsByFamily({ visible, all: allShells, now, delegatedAttentionByKey: attentionByOwnerKey, unseen: (thread) => ownRank(thread) === 2 }, keyOf);
  const childAttentionOf = (key: string) => attentionByOwnerKey.get(key) ?? liftedChildAttention(fold.liftByKey.get(key));

  const activeRootKey = launchRootKey(fold, activeKey);
  // Reading a Priority row keeps it there while the list stays mounted (v1 holds); Mark all read and Clear read
  // release rows (v1 markPriorityRead); a released row that ranks again can be held again.
  const holds = useRef(new Map<string, EnvironmentThreadShell["settledOverride"]>());
  const releasedKeys = useRef(new Set<string>());
  const [pinDrop, setPinDrop] = useState<PinDrop | null>(null);
  // Rows a read plan released stay released until every read of that plan has settled (their folded children may still
  // rank them while being read); a failed read restores its row through markPriorityRead.
  const releasingKeys = useRef(new Map<string, number>());
  const [, setReleaseVersion] = useState(0);
  const rankOf = new Map<string, ThreadPriorityRank>();
  const pinned: EnvironmentThreadShell[] = [];
  const priority: EnvironmentThreadShell[] = [];
  const threads: EnvironmentThreadShell[] = [];
  const snoozed: EnvironmentThreadShell[] = [];
  for (const thread of fold.roots) {
    const key = keyOf(thread);
    // The one snooze rule (host/cardSnooze.ts): a thread a newer question or a failure woke is back in its section.
    const rowCard = cardByKey.get(key);
    const isSnoozed = rowCard !== undefined && cardSnoozed(rowCard, nowMs);
    const lifted = liftedPriorityRank(ownRank(thread), attentionByOwnerKey.get(key) ?? fold.liftByKey.get(key));
    if (lifted !== null && !releasingKeys.current.has(key)) releasedKeys.current.delete(key);
    const rank = isSnoozed
      ? null
      : holdThreadPriorityRank({ rank: lifted, key, settledOverride: thread.settledOverride, holds: holds.current, released: releasedKeys.current.has(key) });
    const isPinned = thread.pinnedAt != null;
    const isSettled = !isPinned && !isSnoozed && (thread.settledOverride === "settled" || rank === null);
    const section = resolveThreadListSection({ snoozed: isSnoozed, settled: isSettled, pinned: isPinned, priority: rank !== null });
    if (rank !== null) rankOf.set(key, rank);
    if (section === "priority") priority.push(thread);
    else if (section === "pinned") pinned.push(thread);
    else if (section === "snoozed") snoozed.push(thread);
    else threads.push(thread);
  }
  holds.current = new Map(priority.map((thread) => [keyOf(thread), thread.settledOverride]));
  const sortedPins = sortPinnedThreadsByOrderKey(pinned);
  // v1 setOptimisticDrop (Sidebar.tsx:1840-1858): a dropped order holds until every written key is on its card (or
  // the thread left Pinned), and drops back when a write is refused.
  const pinDropLanded =
    pinDrop !== null &&
    [...pinDrop.assigned].every(([key, orderKey]) => {
      const row = sortedPins.find((thread) => keyOf(thread) === key);
      return row === undefined || row.pinOrderKey === orderKey;
    });
  const pinnedRows = pinDrop !== null && !pinDropLanded ? heldPinOrder(sortedPins, pinDrop.order) : sortedPins;
  // v1 sidebarPartition.ts:239-244: soonest wake first ("what comes back next"); v1 Sidebar.tsx:467-469: a closed shelf
  // still lists the open thread.
  const snoozedRows = snoozed.toSorted((a, b) => wakeMs(a) - wakeMs(b));
  const visibleSnoozed = props.snoozedOpen ? snoozedRows : snoozedRows.filter((thread) => keyOf(thread) === activeRootKey);
  const priorityRows = sortPriorityThreadsForSidebar(priority, rankOf);
  threads.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));

  // v1 Sidebar.tsx:388-396,946-947: the settled tail starts over at its first page when the project scope changes.
  const projectScopeKey = scopedKeys === null ? null : JSON.stringify([...scopedKeys].sort());
  const [settledTail, setSettledTail] = useState({ scopeKey: projectScopeKey, count: SETTLED_TAIL_INITIAL_COUNT });
  if (settledTail.scopeKey !== projectScopeKey) {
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
  const priorityWindow = windowRows(priorityRows, priorityCount, SECTION_PAGE_COUNT, keyOf, activeRootKey);
  const pinnedWindow = windowRows(pinnedRows, pinnedCount, SECTION_PAGE_COUNT, keyOf, activeRootKey);
  useEffect(() => {
    if (pinDropLanded) setPinDrop(null);
  }, [pinDropLanded]);
  // v1 Sidebar.tsx:1479-1492 (pointerSensorOptions without the context drag) and 1428-1431 (modifiers).
  const finishPinDrag = useCallback((started: boolean) => {
    if (started) motion.current?.release();
  }, []);
  const dndSensors = useSensors(
    useSensor(SidebarPointerSensor, { distance: SIDEBAR_DRAG_DISTANCE, onAttach: noop, onFinish: finishPinDrag }),
  );
  const pinnedSortable = pinnedWindow.shown.map(keyOf);
  const pinnedSortableSet = new Set(pinnedSortable);
  // Only another shown pinned row is a target: every other row is a sortable that never drags (GOAT 2 has no drag
  // into or out of Pinned yet).
  const pinnedCollision: CollisionDetection = (args) =>
    closestCenter({ ...args, droppableContainers: args.droppableContainers.filter((c) => pinnedSortableSet.has(String(c.id))) });
  // v1 handleThreadDragEnd, plan "reorder-pinned" (Sidebar.tsx:1796-1945, planPinnedReorder): the moved row gets a
  // key between its new neighbours, or the shown pins get spread keys when there is no room; the writes go one by one
  // and stop at the first refusal.
  const handlePinnedDragEnd = (event: DragEndEvent) => {
    const moved = String(event.active.id);
    const over = event.over === null ? null : String(event.over.id);
    if (over === null || over === moved || pinDrop !== null) return;
    const from = pinnedSortable.indexOf(moved);
    const to = pinnedSortable.indexOf(over);
    if (from < 0 || to < 0) return;
    const order = arrayMove(pinnedSortable, from, to);
    const keysById = new Map(pinnedRows.map((thread) => [keyOf(thread), thread.pinOrderKey ?? null]));
    const assignments = planPinnedReorder({ orderedIds: order, keysById, movedId: moved });
    if (assignments.length === 0) return;
    const threadIdByKey = new Map(pinnedRows.map((thread) => [keyOf(thread), thread.id as string]));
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
  // they stay open), a collapse on the open thread's path held until the route changes, "+N more" for the session.
  const groups = useLaunchGroups(fold, activeKey);
  const navigate = useNavigate();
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
        // v1 Sidebar.tsx:2524-2534: Custom… asks v1's dialog, then snoozes to the chosen time (Cancel does nothing).
        customSnooze: () => void requestCustomSnooze().then((choice) => { if (choice) props.onSnooze(id, choice.snoozedUntil); }),
        unsnooze: () => props.onUnsnooze(id),
        setAutoSettle: (enabled) => props.onSetAutoSettle(id, enabled),
        rename: () => setRenaming({ key, title: card.title }),
        regenerateTitle: () => props.onRegenerateTitle(id),
        delete: () => props.onDelete(id),
        archive: () => props.onArchive(id),
        copy,
        openProjectSettings: (projectId) => {
          if (props.onOpenProjectSettings) {
            props.onOpenProjectSettings(projectId);
          } else {
            void navigate({ to: "/settings/projects", search: projectId ? { projectId } : {} });
          }
        },
      });
    });
  };

  const cardByKeyRef = useRef(cardByKey);
  cardByKeyRef.current = cardByKey;
  const openMenuRef = useRef(openMenu);
  openMenuRef.current = openMenu;

  // Stable row callbacks (perf.md #12): useListProps already wraps props.on* stably, so memoized SortableThreadRow
  // instances keep referential equality across unrelated row updates instead of re-rendering every row per card frame.
  const handleOpenThreadRef = useCallback((ref: ScopedThreadRef) => {
    props.onOpenThread(threadIdOf(ref));
  }, [props.onOpenThread]);
  const handleThreadClick = useCallback((_event: unknown, ref: ScopedThreadRef) => {
    props.onOpenThread(threadIdOf(ref));
  }, [props.onOpenThread]);
  const handleStartRename = useCallback((ref: ScopedThreadRef, title: string) => {
    setRenaming({ key: scopedThreadKey(ref), title });
  }, []);
  const handleRenameTitleChange = useCallback((title: string) => {
    setRenaming((r) => (r ? { ...r, title } : r));
  }, []);
  const handleCommitRename = useCallback((ref: ScopedThreadRef, title: string) => {
    setRenaming(null);
    const next = title.trim();
    const current = cardByKeyRef.current.get(scopedThreadKey(ref))?.title;
    if (next && next !== current) props.onRename(threadIdOf(ref), next);
  }, [props.onRename]);
  const handleCancelRename = useCallback(() => {
    setRenaming(null);
  }, []);
  const handleRowContextMenu = useCallback((ref: ScopedThreadRef, position: { x: number; y: number }) => {
    openMenuRef.current(scopedThreadKey(ref), position);
  }, []);
  const handleSettle = useCallback((ref: ScopedThreadRef) => {
    props.onSettle(threadIdOf(ref));
  }, [props.onSettle]);
  const handleUnsettle = useCallback((ref: ScopedThreadRef) => {
    props.onUnsettle(threadIdOf(ref));
  }, [props.onUnsettle]);
  const handleSnooze = useCallback((ref: ScopedThreadRef, preset: Pick<SnoozePreset, "snoozedUntil">) => {
    props.onSnooze(threadIdOf(ref), preset.snoozedUntil);
  }, [props.onSnooze]);
  const handleUnsnooze = useCallback((ref: ScopedThreadRef) => {
    props.onUnsnooze(threadIdOf(ref));
  }, [props.onUnsnooze]);
  const handleUnpin = useCallback((ref: ScopedThreadRef) => {
    props.onUnpin(threadIdOf(ref));
  }, [props.onUnpin]);
  const providerEntries = providerEntriesOf(props.providers);
  const timestampFormat = useClientSettings((s) => s.timestampFormat);

  const renderRow = (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string): ReactNode => {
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
      <SortableThreadRow
        key={key}
        sortableId={key}
        sortableDisabled={!reorderablePin}
        contextDrag={false}
        thread={thread}
        section={isSnoozed ? "snoozed" : section}
        reorderable={reorderablePin}
        dropPending={pinDrop !== null}
        openSubagent={openedChild?.ownerId === card.id ? openChildShell : null}
        childAttention={childAttentionOf(key)}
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
        onOpenDelegatedChild={handleOpenThreadRef}
        onStopDelegatedChild={noop}
        onDelegatedChildContextMenu={noop}
        isStoppingOpenSubagent={false}
        variant="card"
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
        wokeAt={null}
        isActive={key === activeKey}
        isRouteThread={key === activeKey}
        readOpensPullRequestsInRightPanel={returnFalse}
        jumpLabel={null}
        currentEnvironmentId={GOAT2_ENVIRONMENT_ID}
        environmentLabel={null}
        environmentHueClassName=""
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
        onAcknowledgeWoke={noop}
      />
    );
  };

  const renderedRoots = [...priorityWindow.shown, ...pinnedWindow.shown, ...visibleSnoozed, ...shelf.rendered];
  const itemsKey = renderedRoots.map(keyOf).join("\n") + (props.foldOpen ? "+" : "-");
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
  const clearOf = (threads: readonly EnvironmentThreadShell[]) =>
    selectPriorityClear({
      threads,
      localLastVisitedAtByKey: {},
      wokeAtByKey: new Map(),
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
      visit: async (thread) => ((await props.onMarkRead(thread.id as string)) ? "visited" : "failed"),
    }).finally(() => {
      props.takePendingCards();
      for (const key of plan.releaseKeys) {
        const n = (counts.get(key) ?? 1) - 1;
        if (n > 0) counts.set(key, n); else counts.delete(key);
      }
      setReleaseVersion((v) => v + 1);
    });
  };
  // Unread is a bold title (structure/71 O-4), whatever the row's status slot shows (running, waiting, failed...). Rules
  // only for the rows drawn (a root or a child folded under one), so the style sheet stays as small as the list.
  // The rows drawn: the listed roots and, under an expanded launch group, the children it shows (recursively).
  const drawnKeys = new Set<string>();
  const drawn = (thread: EnvironmentThreadShell) => {
    const key = keyOf(thread);
    if (drawnKeys.has(key)) return;
    drawnKeys.add(key);
    if (fold.childrenByParentKey.has(key) && groups.isExpanded(key)) for (const child of groups.shownChildren(key)) drawn(child);
  };
  for (const root of renderedRoots) drawn(root);
  const unreadRules = shells
    .filter((t) => drawnKeys.has(keyOf(t)) && cardByKey.get(keyOf(t))?.unread === true)
    .map((t) => ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(keyOf(t)) + '"] span[dir] { font-weight: 600; }')
    .join("\n");
  return (
    <InThreadSidebar value={true}>
    <DndContext
      sensors={dndSensors}
      collisionDetection={pinnedCollision}
      modifiers={DND_MODIFIERS}
      autoScroll={SidebarPointerSensor.autoScrollOptions}
      onDragEnd={handlePinnedDragEnd}
    >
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
                  searchMatch={
                    threadSearchMatchByKey.get(
                      threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
                    ) ?? null
                  }
                  searchQuery={search.query}
                  searchMatchQuery={threadSearch.query}
                  onHighlight={() => setThreadSidebarHighlight(thread.id as string)}
                  onSelect={() => { clearThreadSidebarSearch(); props.onOpenThread(thread.id as string); }}
                  onContextMenu={(_ref, position) => openMenu(key, position, true)}
                  onFileDropThreads={noop}
                />
              );
            })}
          </ul>
        ) : (
          <p role="status" className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground">
            {threadSearch.isPending
              ? "Searching thread messages…"
              : threadSearch.failed
                ? "Couldn't search thread messages."
                : "No threads found"}
          </p>
        )
      ) : (
      <SortableContext items={pinnedSortable} strategy={verticalListSortingStrategy}>
        <ul ref={attachList} role="presentation" data-goat2-thread-list="" className="relative flex flex-1 flex-col gap-px">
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
          {/* Pinned comes after Priority, as v1 lists them (Sidebar.tsx:3131-3208). */}
          {pinnedRows.length > 0 ? (
            <li key="pinned-header" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
              <span className="text-xs font-medium text-sidebar-foreground">Pinned</span>
            </li>
          ) : null}
          {pinnedWindow.shown.map((thread) => renderRow(thread, "pinned"))}
          {pinnedWindow.hidden > 0 ? <ShowMoreRow id="pinned:more" count={pinnedWindow.next} onClick={() => setPinnedCount((n) => n + SECTION_PAGE_COUNT)} /> : null}
          {/* v1's Snoozed shelf (Sidebar.tsx:1673-1676, 3225-3238; owner decision:04058a1b): above Threads, soonest
            wake first, collapsed by default with the open thread always listed; rows keep the two-line look. */}
          {snoozedRows.length > 0 ? (
            <SidebarSectionHeader
              key="snoozed-shelf-header"
              marker="snoozed-header"
              className="mt-auto"
              label="Snoozed"
              count={snoozedRows.length}
              toggle={{ expanded: props.snoozedOpen, onToggle: () => props.onSnoozedOpenChange(!props.snoozedOpen) }}
            />
          ) : null}
          {visibleSnoozed.map((thread) => renderRow(thread, "snoozed"))}
          <SidebarSectionHeader
            key="settled-shelf-header"
            marker="settled-header"
            className={snoozedRows.length === 0 ? "mt-auto" : ""}
            label="Threads"
            count={shelf.count}
            toggle={{ expanded: props.foldOpen, onToggle: () => props.onFoldOpenChange(!props.foldOpen) }}
          />
          {shelf.rendered.map((thread) => renderRow(thread, "settled"))}
          {hiddenCount > 0 ? <ShowMoreRow id="settled:more" parent="shelf:settled" count={Math.min(hiddenCount, SETTLED_TAIL_PAGE_COUNT)} onClick={() => setSettledTail((tail) => ({ scopeKey: tail.scopeKey, count: tail.count + SETTLED_TAIL_PAGE_COUNT }))} /> : null}
        </ul>
      </SortableContext>
      )}
    </DndContext>
    {/* v1 mounts the custom snooze dialog once (CustomSnoozeDialogHost); the row menu's Custom… asks it. */}
    <CustomSnoozeDialogHost />
    </InThreadSidebar>
  );
});

/** v1's settled shelf "Show N more" row (Sidebar.tsx settled tail), also paging Priority and Pinned in GOAT 2. */
function ShowMoreRow({ id, parent, count, onClick }: { id: string; parent?: string; count: number; onClick: () => void }) {
  return (
    <li className="list-none">
      <button
        type="button"
        data-sidebar-row={id}
        data-sidebar-parent={parent}
        onClick={onClick}
        className="flex h-9 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-left text-sm text-sidebar-muted-foreground/55 hover:bg-sidebar-row-hover hover:text-sidebar-foreground redesign:text-sidebar-muted-foreground"
      >
        <ChevronDownIcon aria-hidden className="size-4 shrink-0" />
        {"Show " + count + " more"}
      </button>
    </li>
  );
}
