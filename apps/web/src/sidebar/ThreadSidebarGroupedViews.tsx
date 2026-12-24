import { cardProjectLabel } from "@goat2/contracts-rs";
// Additional sidebar list views driven by the unified Organize popover:
// - ThreadSidebarStatusView: Pinned isolated at top + Needs you / Running / Idle sections + Snoozed (windowed); header
//   counts take a remote machine's host ThreadCounters when it sends them (sidebarStatusCounts.ts); other machines'
//   live heads (#4502) without a loaded card list after the card rows of Needs you / Running (sidebarLiveHeads.ts)
// - ThreadSidebarFlatView: Pinned isolated at top + flat chronological list + Snoozed (windowed)
// - ThreadSidebarArchivedView: archived threads, read from the host in pages while the view is open (archivedThreads.ts),
//   with title search, click-to-open & Unarchive
import { useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { unseenArchived, type FleetLiveHeadRow, type MachineThreadCounts, type ProjectCardPager, type ProjectPageState } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { ThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import { sortPinnedThreadsByOrderKey } from "@goat2/client/thread-sort";
import type { SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { cardSnoozed } from "../host/cardSnooze.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { ArchiveIcon, ArchiveXIcon, ChevronRightIcon, MoonIcon } from "../components/solar";
import type { SidebarSection } from "../components/Sidebar.logic.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardEnvironmentId, type Goat2SidebarCard } from "./cardShell.ts";
import { useArchivedThreads } from "./archivedThreads.ts";
import { setSidebarArchivedOnly } from "./sidebarOrganizeState.ts";
import { openSidebarSearchResult, publishThreadSidebarResults, withdrawThreadSidebarResults } from "./ThreadSidebarHeader.tsx";
import { sortSettledSidebarThreads, type SidebarProjectLookup } from "./sidebarProjects.ts";
import { SECTION_INITIAL_COUNT, SECTION_PAGE_COUNT, ShowMoreRow, windowRows } from "./ThreadSidebarVirtualList.tsx";
import { statusSectionCounts } from "./sidebarStatusCounts.ts";
import { FillWindow, PAGE_STEP, PageControls, pageWindow } from "./sidebarPaging.tsx";
import { SidebarLiveHeadRow } from "./SidebarLiveHeadRow.tsx";
import { EmptyList } from "../components/ui/empty.tsx";

const NO_HOST_COUNTED: ReadonlyMap<string, MachineThreadCounts> = new Map();
const NO_LIVE_ROWS: ReadonlyArray<FleetLiveHeadRow> = [];

/**
 * A section's live head rows after its card rows: they take the room the card window leaves, the open thread's row is
 * listed even past that room (as `windowRows` keeps the route's row), and every row the section does not show yet
 * (cards and heads) counts toward its Show more.
 */
function windowLiveRows(
  cards: { readonly shown: ReadonlyArray<unknown>; readonly hidden: number; readonly next: number },
  live: ReadonlyArray<FleetLiveHeadRow>,
  count: number,
  activeKey: string | null | undefined,
): { readonly live: ReadonlyArray<FleetLiveHeadRow>; readonly hidden: number; readonly next: number } {
  if (live.length === 0) return { live: NO_LIVE_ROWS, hidden: cards.hidden, next: cards.next };
  const activeAt = activeKey == null ? -1 : live.findIndex((row) => row.key === activeKey);
  // Live rows listed for a given room, the open row included past it (windowRows' `listed`).
  const listed = (room: number) => Math.min(live.length, room) + (activeAt >= room ? 1 : 0);
  // Cards listed now and after one more page (windowRows' `next` is that difference), and the room each leaves.
  const cardsTotal = cards.shown.length + cards.hidden;
  const cardsLater = cards.shown.length + cards.next;
  const room = cards.hidden > 0 ? 0 : Math.max(0, count - cards.shown.length);
  const roomLater = cardsLater < cardsTotal ? 0 : Math.max(0, count + SECTION_PAGE_COUNT - cardsLater);
  const shown = live.slice(0, room);
  const active = activeAt >= room ? live[activeAt] : undefined;
  if (active !== undefined) shown.push(active);
  const hidden = cards.hidden + live.length - shown.length;
  return { live: shown, hidden, next: cardsLater + listed(roomLater) - (cards.shown.length + listed(room)) };
}

function wakeMsOf(thread: Pick<EnvironmentThreadShell, "snoozedUntil">): number {
  const parsed = thread.snoozedUntil == null ? Number.NaN : Date.parse(thread.snoozedUntil);
  return Number.isFinite(parsed) ? parsed : Number.POSITIVE_INFINITY;
}

function buildUnreadStyleCss(
  renderedRows: ReadonlyArray<EnvironmentThreadShell>,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
): string {
  const selectors: string[] = [];
  const seen = new Set<string>();
  for (const thread of renderedRows) {
    const key = keyOf(thread);
    if (seen.has(key)) continue;
    seen.add(key);
    if (cardByKey.get(key)?.unread === true) {
      selectors.push(
        ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(key) + '"] { --sidebar-unread-dot: block; }',
      );
    }
  }
  return selectors.join("\n");
}

function resolveIsolatedPinsAndRest(input: {
  readonly roots: ReadonlyArray<EnvironmentThreadShell>;
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedRows?: ReadonlyArray<EnvironmentThreadShell> | undefined;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly nowMs: number;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly sectionOf: (thread: EnvironmentThreadShell) => SidebarSection;
}): {
  readonly pinned: ReadonlyArray<EnvironmentThreadShell>;
  readonly rest: EnvironmentThreadShell[];
  readonly snoozed: ReadonlyArray<EnvironmentThreadShell>;
} {
  const { roots, pinnedRows, snoozedRows, cardByKey, nowMs, keyOf, sectionOf } = input;
  const snoozedKeys = new Set<string>(snoozedRows?.map(keyOf) ?? []);
  const isSnoozed = (thread: EnvironmentThreadShell, key: string, card: Goat2SidebarCard | undefined) =>
    snoozedKeys.has(key) ||
    (card !== undefined && cardSnoozed(card, nowMs)) ||
    sectionOf(thread) === "snoozed";

  const providedPinKeys = new Set(pinnedRows.map(keyOf));
  const extraPins = roots.filter((thread) => {
    const key = keyOf(thread);
    if (providedPinKeys.has(key)) return false;
    const card = cardByKey.get(key);
    if (thread.pinnedAt == null && card?.pinnedAt == null) return false;
    return !isSnoozed(thread, key, card);
  });
  // Sort the merged pinned list by pinOrderKey whenever extra priority-ranked pins were added.
  const pinned =
    extraPins.length === 0 ? pinnedRows : sortPinnedThreadsByOrderKey([...pinnedRows, ...extraPins]);
  const pinnedKeys = new Set(pinned.map(keyOf));

  const rest: EnvironmentThreadShell[] = [];
  const derivedSnoozed: EnvironmentThreadShell[] = [];
  for (const thread of roots) {
    const key = keyOf(thread);
    const card = cardByKey.get(key);
    if (isSnoozed(thread, key, card)) {
      if (!snoozedKeys.has(key)) {
        snoozedKeys.add(key);
        derivedSnoozed.push(thread);
      }
      continue;
    }
    if (pinnedKeys.has(key) || thread.pinnedAt != null || card?.pinnedAt != null) continue;
    rest.push(thread);
  }
  const snoozed =
    snoozedRows !== undefined
      ? snoozedRows
      : derivedSnoozed.toSorted((a, b) => wakeMsOf(a) - wakeMsOf(b));
  return { pinned, rest, snoozed };
}

interface StatusBucketsCacheEntry {
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedRows: ReadonlyArray<EnvironmentThreadShell> | undefined;
  readonly rankOf: ReadonlyMap<string, ThreadPriorityRank>;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly sortOrder: SidebarThreadSortOrder;
  readonly pinned: ReadonlyArray<EnvironmentThreadShell>;
  readonly needsYou: ReadonlyArray<EnvironmentThreadShell>;
  readonly running: ReadonlyArray<EnvironmentThreadShell>;
  readonly idle: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozed: ReadonlyArray<EnvironmentThreadShell>;
}

const statusBucketsCache = new WeakMap<ReadonlyArray<EnvironmentThreadShell>, StatusBucketsCacheEntry>();

function deriveStatusBuckets(props: ThreadSidebarGroupedViewProps): {
  readonly pinned: ReadonlyArray<EnvironmentThreadShell>;
  readonly needsYou: ReadonlyArray<EnvironmentThreadShell>;
  readonly running: ReadonlyArray<EnvironmentThreadShell>;
  readonly idle: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozed: ReadonlyArray<EnvironmentThreadShell>;
} {
  const hit = statusBucketsCache.get(props.roots);
  if (
    hit &&
    hit.pinnedRows === props.pinnedRows &&
    hit.snoozedRows === props.snoozedRows &&
    hit.rankOf === props.rankOf &&
    hit.cardByKey === props.cardByKey &&
    hit.sortOrder === props.sidebarThreadSortOrder
  ) {
    return hit;
  }
  const { pinned, rest, snoozed } = resolveIsolatedPinsAndRest(props);
  const needsYou: EnvironmentThreadShell[] = [];
  const running: EnvironmentThreadShell[] = [];
  const idle: EnvironmentThreadShell[] = [];

  for (const thread of rest) {
    const key = props.keyOf(thread);
    const card = props.cardByKey.get(key);
    const rank = props.rankOf.get(key);
    const isFenced = card?.fenced != null || card?.workspace?.preparation === "failed";
    if (!isFenced && (card?.status === "needs_you" || card?.needsYou != null || rank === 0)) {
      needsYou.push(thread);
    } else if (!isFenced && (card?.status === "running" || card?.status === "queued" || rank === 1)) {
      running.push(thread);
    } else {
      idle.push(thread);
    }
  }

  sortSettledSidebarThreads(needsYou, props.cardByKey, props.keyOf, props.sidebarThreadSortOrder);
  sortSettledSidebarThreads(running, props.cardByKey, props.keyOf, props.sidebarThreadSortOrder);
  sortSettledSidebarThreads(idle, props.cardByKey, props.keyOf, props.sidebarThreadSortOrder);

  const entry: StatusBucketsCacheEntry = {
    pinnedRows: props.pinnedRows,
    snoozedRows: props.snoozedRows,
    rankOf: props.rankOf,
    cardByKey: props.cardByKey,
    sortOrder: props.sidebarThreadSortOrder,
    pinned,
    needsYou,
    running,
    idle,
    snoozed,
  };
  statusBucketsCache.set(props.roots, entry);
  return entry;
}

interface FlatListCacheEntry {
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedRows: ReadonlyArray<EnvironmentThreadShell> | undefined;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly sortOrder: SidebarThreadSortOrder;
  readonly pinned: ReadonlyArray<EnvironmentThreadShell>;
  readonly rest: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozed: ReadonlyArray<EnvironmentThreadShell>;
}

const flatListCache = new WeakMap<ReadonlyArray<EnvironmentThreadShell>, FlatListCacheEntry>();

function deriveFlatList(props: ThreadSidebarGroupedViewProps): {
  readonly pinned: ReadonlyArray<EnvironmentThreadShell>;
  readonly rest: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozed: ReadonlyArray<EnvironmentThreadShell>;
} {
  const hit = flatListCache.get(props.roots);
  if (
    hit &&
    hit.pinnedRows === props.pinnedRows &&
    hit.snoozedRows === props.snoozedRows &&
    hit.cardByKey === props.cardByKey &&
    hit.sortOrder === props.sidebarThreadSortOrder
  ) {
    return hit;
  }
  const { pinned, rest, snoozed } = resolveIsolatedPinsAndRest(props);
  sortSettledSidebarThreads(rest, props.cardByKey, props.keyOf, props.sidebarThreadSortOrder);
  const entry: FlatListCacheEntry = {
    pinnedRows: props.pinnedRows,
    snoozedRows: props.snoozedRows,
    cardByKey: props.cardByKey,
    sortOrder: props.sidebarThreadSortOrder,
    pinned,
    rest,
    snoozed,
  };
  flatListCache.set(props.roots, entry);
  return entry;
}

function SnoozedFooter(props: {
  readonly snoozed: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedOpen: boolean;
  readonly onToggleSnoozed: () => void;
  readonly activeRootKey: string | null;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly renderRow: (thread: EnvironmentThreadShell, section: SidebarSection) => ReactNode;
}) {
  const t = useWebT();
  if (props.snoozed.length === 0) return null;
  const visible = props.snoozedOpen
    ? props.snoozed
    : props.snoozed.filter((thread) => props.keyOf(thread) === props.activeRootKey);
  return (
    <li key="grouped-snoozed-group" data-projects-snoozed="" className="mt-2 list-none">
      <button
        type="button"
        data-sidebar-unparent-target=""
        data-projects-snoozed-toggle=""
        aria-expanded={props.snoozedOpen}
        onClick={props.onToggleSnoozed}
        className="mx-0.5 flex h-8 w-[calc(100%-0.25rem)] cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs font-medium text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        <ChevronRightIcon
          aria-hidden="true"
          className={`-ml-0.5 size-3.5 shrink-0 text-muted-foreground/70 transition-transform duration-150 ${
            props.snoozedOpen ? "rotate-90" : ""
          }`}
        />
        <MoonIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground/70" />
        <span className="min-w-0 flex-1 truncate">
          {t("sidebar.projects.snoozedRow", { count: props.snoozed.length })}
        </span>
      </button>
      {visible.length > 0 ? (
        <ul role="presentation" className="flex flex-col gap-px pl-2">
          {visible.map((thread) => props.renderRow(thread, "snoozed"))}
        </ul>
      ) : null}
    </li>
  );
}

export interface ThreadSidebarGroupedViewProps {
  readonly pager?: ProjectCardPager | undefined;
  readonly pages?: readonly ProjectPageState[] | undefined;
  readonly roots: ReadonlyArray<EnvironmentThreadShell>;
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedRows?: ReadonlyArray<EnvironmentThreadShell> | undefined;
  readonly snoozedOpen: boolean;
  readonly onSnoozedOpenChange: (open: boolean) => void;
  readonly rankOf: ReadonlyMap<string, ThreadPriorityRank>;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly activeRootKey: string | null;
  readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
  readonly nowMs: number;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly sectionOf: (thread: EnvironmentThreadShell) => SidebarSection;
  readonly renderRow: (thread: EnvironmentThreadShell, section: SidebarSection) => ReactNode;
  /** Remote machines counted by their host's ThreadCounters, by node id (status view headers only). */
  readonly hostCountedMachines?: ReadonlyMap<string, MachineThreadCounts> | undefined;
  /** Other machines' live heads without a loaded card (#4502), listed after the card rows (status view only). */
  readonly liveHeadRows?: ReadonlyArray<FleetLiveHeadRow> | undefined;
  /** Opens a live head row's machine-scoped thread key (status view only). */
  readonly onOpenLiveHead?: ((key: string) => void) | undefined;
  /** The open thread's key as the route holds it (`threadKey`), to mark its live head row (status view only). */
  readonly activeThreadKey?: string | null | undefined;
}

const INITIAL_ORDINARY = 10;

function useGroupedWindow(
  props: ThreadSidebarGroupedViewProps,
  rows: readonly EnvironmentThreadShell[],
  id: "status:idle" | "flat",
) {
  const [extra, setExtra] = useState(0);
  const { pager, pages = [], sidebarThreadSortOrder: sort, keyOf, activeRootKey } = props;
  if (!pager?.supported && !pages.length) {
    const legacy = windowRows(rows, SECTION_INITIAL_COUNT + extra, SECTION_PAGE_COUNT, keyOf, activeRootKey);
    return {
      ...legacy, unseen: 0,
      controls: legacy.hidden > 0 ? (
        <ShowMoreRow id={id + ":more"} count={legacy.next} onClick={() => setExtra(n => n + SECTION_PAGE_COUNT)} />
      ) : null,
    };
  }

  // Priority rows arrive outside the host cursor. Keep them in chronological
  // position even in None, where there is no separate Running or Needs you group.
  const budget = INITIAL_ORDINARY + extra;
  const ordinary: EnvironmentThreadShell[] = [];
  const shown: EnvironmentThreadShell[] = [];
  for (const thread of rows) {
    const key = keyOf(thread);
    const card = props.cardByKey.get(key);
    const section = props.sectionOf(thread);
    const rank = props.rankOf.get(key);
    const priority = rank === 0 || rank === 1 || (section === "priority" && !card?.unread) ||
      section === "active" || card?.status === "running" || card?.status === "queued" ||
      card?.status === "needs_you" || card?.needsYou != null;
    if (!priority) ordinary.push(thread);
    if (priority || ordinary.length <= budget || key === activeRootKey) shown.push(thread);
  }
  const { unseen, needed } = pageWindow(pages, ordinary, budget, sort);
  const hidden = rows.length - shown.length + unseen;
  const more = () => setExtra(n => n + PAGE_STEP);
  return {
    shown, hidden, unseen, next: Math.min(hidden, PAGE_STEP),
    controls: (
      <>
        <FillWindow pager={pager} needed={needed} sort={sort} />
        <PageControls pager={pager} needed={needed} sort={sort} hidden={hidden} expanded={extra > 0}
          more={more} less={() => setExtra(0)} />
      </>
    ),
  };
}

export function ThreadSidebarStatusView(props: ThreadSidebarGroupedViewProps) {
  const t = useWebT();
  const [pinnedCount, setPinnedCount] = useState(SECTION_INITIAL_COUNT);
  const [needsYouCount, setNeedsYouCount] = useState(SECTION_INITIAL_COUNT);
  const [runningCount, setRunningCount] = useState(SECTION_INITIAL_COUNT);

  const { pinned, needsYou, running, idle, snoozed } = deriveStatusBuckets(props);
  const idleWindow = useGroupedWindow(props, idle, "status:idle");
  const liveRows = props.liveHeadRows ?? NO_LIVE_ROWS;
  const counts = statusSectionCounts(
    { needsYou, running, idle },
    (thread) => props.cardByKey.get(props.keyOf(thread))?.machine?.nodeId ?? null,
    props.hostCountedMachines ?? NO_HOST_COUNTED,
    liveRows,
  );

  if (
    pinned.length === 0 &&
    needsYou.length === 0 &&
    running.length === 0 &&
    idle.length === 0 &&
    idleWindow.unseen === 0 &&
    snoozed.length === 0 &&
    liveRows.length === 0 &&
    counts.needsYou === 0 &&
    counts.running === 0
  ) {
    return (
      <div
        data-goat2-thread-list=""
        data-sidebar-view="status"
        className="flex flex-1 flex-col px-1"
      >
        <EmptyList>{t("sidebar.status.empty")}</EmptyList>
      </div>
    );
  }

  const pinnedWindow = windowRows(pinned, pinnedCount, SECTION_PAGE_COUNT, props.keyOf, props.activeRootKey);
  const needsYouWindow = windowRows(needsYou, needsYouCount, SECTION_PAGE_COUNT, props.keyOf, props.activeRootKey);
  const runningWindow = windowRows(running, runningCount, SECTION_PAGE_COUNT, props.keyOf, props.activeRootKey);
  const liveNeedsYou = liveRows.filter((row) => row.status === "needs_you");
  const liveRunning = liveRows.filter((row) => row.status === "running");
  const needsYouLive = windowLiveRows(needsYouWindow, liveNeedsYou, needsYouCount, props.activeThreadKey);
  const runningLive = windowLiveRows(runningWindow, liveRunning, runningCount, props.activeThreadKey);
  const openLiveHead = props.onOpenLiveHead ?? (() => {});
  const visibleSnoozed = props.snoozedOpen
    ? snoozed
    : snoozed.filter((thread) => props.keyOf(thread) === props.activeRootKey);
  const unreadStyleCss = buildUnreadStyleCss(
    [...pinnedWindow.shown, ...needsYouWindow.shown, ...runningWindow.shown, ...idleWindow.shown, ...visibleSnoozed],
    props.cardByKey,
    props.keyOf,
  );

  const sections: ReadonlyArray<{
    readonly id: "needs-you" | "running" | "idle";
    readonly label: string;
    /** The header count; null when unknown (no number shown). */
    readonly total: number | null;
    /** Rows listed under the header. */
    readonly rows: number;
    readonly window: {
      readonly shown: ReadonlyArray<EnvironmentThreadShell>;
      readonly hidden: number;
      readonly next: number;
    };
    /** Live head rows shown after the card rows, and the paging of cards and heads together. */
    readonly live: { readonly live: ReadonlyArray<FleetLiveHeadRow>; readonly hidden: number; readonly next: number };
    readonly onShowMore: (() => void) | null;
    readonly section: SidebarSection;
  }> = [
    {
      id: "needs-you",
      label: t("sidebar.status.needsYou"),
      total: counts.needsYou,
      rows: needsYou.length + liveNeedsYou.length,
      window: needsYouWindow,
      live: needsYouLive,
      onShowMore: () => setNeedsYouCount((n) => n + SECTION_PAGE_COUNT),
      section: "priority",
    },
    {
      id: "running",
      label: t("sidebar.status.running"),
      total: counts.running,
      rows: running.length + liveRunning.length,
      window: runningWindow,
      live: runningLive,
      onShowMore: () => setRunningCount((n) => n + SECTION_PAGE_COUNT),
      section: "active",
    },
    {
      id: "idle",
      label: t("sidebar.status.idle"),
      total: counts.idle === null ? null : counts.idle + idleWindow.unseen,
      rows: idle.length + idleWindow.unseen,
      window: idleWindow,
      live: { live: NO_LIVE_ROWS, hidden: idleWindow.hidden, next: idleWindow.next },
      onShowMore: null,
      section: "settled",
    },
  ];

  return (
    <ul
      role="presentation"
      data-goat2-thread-list=""
      data-sidebar-view="status"
      className="relative flex min-w-0 flex-1 flex-col gap-px px-1"
    >
      {unreadStyleCss ? <style data-goat2-unread-rows="">{unreadStyleCss}</style> : null}
      {pinned.length > 0 ? (
        <li key="pinned-header" data-sidebar-unparent-target="" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
          <span className="text-xs font-medium text-sidebar-muted-foreground">{t("sidebar.list.pinned")}</span>
        </li>
      ) : null}
      {pinnedWindow.shown.map((thread) => props.renderRow(thread, "pinned"))}
      {pinnedWindow.hidden > 0 ? (
        <ShowMoreRow id="status:pinned:more" count={pinnedWindow.next} onClick={() => setPinnedCount((n) => n + SECTION_PAGE_COUNT)} />
      ) : null}

      {sections.map((bucket) =>
        bucket.rows > 0 || (bucket.total ?? 0) > 0 ? (
          <li key={bucket.id} data-status-group={bucket.id} className="list-none">
            <div data-sidebar-unparent-target="" className="mx-0.5 flex h-8 items-center justify-between gap-2 px-2">
              <span className="text-xs font-medium text-sidebar-muted-foreground">{bucket.label}</span>
              {bucket.total !== null ? (
                <span data-status-count="" className="text-xs tabular-nums text-sidebar-muted-foreground/80">
                  {bucket.total}
                </span>
              ) : null}
            </div>
            <ul role="presentation" className="flex flex-col gap-px">
              {bucket.window.shown.map((thread) => props.renderRow(thread, bucket.section))}
              {bucket.live.live.map((row) => (
                <SidebarLiveHeadRow key={row.key} row={row} active={row.key === props.activeThreadKey} onOpen={openLiveHead} />
              ))}
              {bucket.onShowMore === null ? idleWindow.controls : bucket.live.hidden > 0 ? (
                <ShowMoreRow id={`status:${bucket.id}:more`} count={bucket.live.next} onClick={bucket.onShowMore} />
              ) : null}
            </ul>
          </li>
        ) : null,
      )}

      <SnoozedFooter
        snoozed={snoozed}
        snoozedOpen={props.snoozedOpen}
        onToggleSnoozed={() => props.onSnoozedOpenChange(!props.snoozedOpen)}
        activeRootKey={props.activeRootKey}
        keyOf={props.keyOf}
        renderRow={props.renderRow}
      />
    </ul>
  );
}

export function ThreadSidebarFlatView(props: ThreadSidebarGroupedViewProps) {
  const t = useWebT();
  const [pinnedCount, setPinnedCount] = useState(SECTION_INITIAL_COUNT);
  const { pinned, rest, snoozed } = deriveFlatList(props);
  const flatWindow = useGroupedWindow(props, rest, "flat");

  if (pinned.length === 0 && rest.length === 0 && snoozed.length === 0 && flatWindow.unseen === 0) {
    return (
      <div
        data-goat2-thread-list=""
        data-sidebar-view="none"
        className="flex flex-1 flex-col px-1"
      >
        <EmptyList>{t("sidebar.status.empty")}</EmptyList>
      </div>
    );
  }

  const pinnedWindow = windowRows(pinned, pinnedCount, SECTION_PAGE_COUNT, props.keyOf, props.activeRootKey);
  const visibleSnoozed = props.snoozedOpen
    ? snoozed
    : snoozed.filter((thread) => props.keyOf(thread) === props.activeRootKey);
  const unreadStyleCss = buildUnreadStyleCss(
    [...pinnedWindow.shown, ...flatWindow.shown, ...visibleSnoozed],
    props.cardByKey,
    props.keyOf,
  );

  return (
    <ul
      role="presentation"
      data-goat2-thread-list=""
      data-sidebar-view="none"
      className="relative flex min-w-0 flex-1 flex-col gap-px px-1"
    >
      {unreadStyleCss ? <style data-goat2-unread-rows="">{unreadStyleCss}</style> : null}
      {pinned.length > 0 ? (
        <li key="pinned-header" data-sidebar-unparent-target="" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
          <span className="text-xs font-medium text-sidebar-muted-foreground">{t("sidebar.list.pinned")}</span>
        </li>
      ) : null}
      {pinnedWindow.shown.map((thread) => props.renderRow(thread, "pinned"))}
      {pinnedWindow.hidden > 0 ? (
        <ShowMoreRow id="flat:pinned:more" count={pinnedWindow.next} onClick={() => setPinnedCount((n) => n + SECTION_PAGE_COUNT)} />
      ) : null}

      {flatWindow.shown.map((thread) => props.renderRow(thread, props.sectionOf(thread)))}
      {flatWindow.controls}

      <SnoozedFooter
        snoozed={snoozed}
        snoozedOpen={props.snoozedOpen}
        onToggleSnoozed={() => props.onSnoozedOpenChange(!props.snoozedOpen)}
        activeRootKey={props.activeRootKey}
        keyOf={props.keyOf}
        renderRow={props.renderRow}
      />
    </ul>
  );
}

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_ARCHIVED_LIST: ReadonlyArray<Goat2SidebarCard> = [];

function extractArchivedCards(cards: Readonly<Record<string, Goat2SidebarCard>>): ReadonlyArray<Goat2SidebarCard> {
  const out: Goat2SidebarCard[] = [];
  for (const key in cards) {
    const card = cards[key];
    if (!card || card.archivedAt === null || card.kind === "bot" || card.sideChatOf || card.parent !== null) {
      continue;
    }
    out.push(card);
  }
  return out;
}

function sameCardRefs(a: ReadonlyArray<Goat2SidebarCard>, b: ReadonlyArray<Goat2SidebarCard>): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

export interface ThreadSidebarArchivedViewProps {
  readonly hostClient: HostClient | null;
  readonly fallbackCards: Readonly<Record<string, Goat2SidebarCard>>;
  readonly activeThreadId: string | null;
  readonly scopedKeys: ReadonlySet<string> | null;
  readonly projectLookup: SidebarProjectLookup;
  readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
  /** The sidebar's search field: it searches archived titles while this view is open. */
  readonly query?: string | undefined;
  readonly highlightedIndex?: number | undefined;
  readonly onOpenThread: (threadId: string) => void;
  readonly onError: (message: string) => void;
}

/** The view's project scope as the host names projects. A scope the host cannot name reads every project: the view
 * filters its own rows. */
function archivedScopes(scopedKeys: ReadonlySet<string> | null) {
  if (scopedKeys === null) return undefined;
  const scopes = [];
  for (const key of [...scopedKeys].sort()) {
    const split = key.indexOf(":");
    const environment = key.slice(0, split);
    const projectId = key.slice(split + 1);
    if (projectId === "") return undefined;
    scopes.push({ projectId, ...(environment === GOAT2_ENVIRONMENT_ID ? {} : { nodeId: environment }) });
  }
  return scopes;
}

const readNothing = () => null;

/** Publishes its rows while the list shows them. No rows are published without a search. */
function publishedRows(rows: string | null) {
  return {
    rows,
    subscribe() {
      if (rows === null) return () => {};
      const results = rows === "" ? [] : rows.split("\n");
      publishThreadSidebarResults(results);
      return () => withdrawThreadSidebarResults(results);
    },
  };
}

/** The sidebar search field's arrows and Enter walk these rows (thread keys). Null: the list does not search. */
function usePublishedArchivedRows(keys: readonly string[] | null) {
  const rows = keys === null ? null : keys.join("\n");
  const [held, setHeld] = useState(() => publishedRows(rows));
  if (held.rows !== rows) setHeld(publishedRows(rows));
  useSyncExternalStore(held.subscribe, readNothing, readNothing);
}

export function ThreadSidebarArchivedView(props: ThreadSidebarArchivedViewProps) {
  const t = useWebT();
  const [unarchivingKeys, setUnarchivingKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [visibleCount, setVisibleCount] = useState(SECTION_INITIAL_COUNT);

  const hostClient = props.hostClient;
  const query = (props.query ?? "").trim();
  const pages = useArchivedThreads(hostClient, {
    query,
    sort: props.sidebarThreadSortOrder === "created_at" ? "created_at" : "archived_at",
    scopes: archivedScopes(props.scopedKeys),
  });
  // Stabilize archived card references so 500/sec streaming frames on active (non-archived) threads keep the exact
  // same snapshot reference and skip re-rendering / re-sorting ThreadSidebarArchivedView entirely.
  const archivedSnapshotCache = useRef<{
    raw: Readonly<Record<string, ThreadCard>> | null;
    archived: ReadonlyArray<Goat2SidebarCard>;
  }>({ raw: null, archived: EMPTY_ARCHIVED_LIST });

  const readArchivedSnapshot = (): ReadonlyArray<Goat2SidebarCard> => {
    if (!hostClient) return EMPTY_ARCHIVED_LIST;
    const raw = hostClient.getSnapshot().state.cards;
    if (archivedSnapshotCache.current.raw === raw) return archivedSnapshotCache.current.archived;
    const next = extractArchivedCards(raw);
    archivedSnapshotCache.current.raw = raw;
    if (!sameCardRefs(archivedSnapshotCache.current.archived, next)) {
      archivedSnapshotCache.current.archived = next;
    }
    return archivedSnapshotCache.current.archived;
  };

  const hostArchived = useSyncExternalStore(
    hostClient ? cardsSubscribeOf(hostClient) : NOOP_SUBSCRIBE,
    readArchivedSnapshot,
    () => EMPTY_ARCHIVED_LIST,
  );

  const fallbackCache = useRef<{
    raw: Readonly<Record<string, Goat2SidebarCard>> | null;
    archived: ReadonlyArray<Goat2SidebarCard>;
  }>({ raw: null, archived: EMPTY_ARCHIVED_LIST });
  // Render-time snapshot and sort caches keep identity while replies stream; useRenderPhase keeps them per render, as
  // before this component compiled.
  const archivedSource = useRenderPhase(() => hostClient
    ? hostArchived
    : (() => {
        if (fallbackCache.current.raw === props.fallbackCards) return fallbackCache.current.archived;
        const next = extractArchivedCards(props.fallbackCards);
        fallbackCache.current.raw = props.fallbackCards;
        if (!sameCardRefs(fallbackCache.current.archived, next)) {
          fallbackCache.current.archived = next;
        }
        return fallbackCache.current.archived;
      })());

  const sortedCache = useRef<{
    source: ReadonlyArray<Goat2SidebarCard>;
    scopedKeys: ReadonlySet<string> | null;
    query: string;
    sortOrder: SidebarThreadSortOrder;
    sorted: ReadonlyArray<Goat2SidebarCard>;
  } | null>(null);

  const archived = useRenderPhase(() => {
    const cached = sortedCache.current;
    if (
      cached &&
      cached.source === archivedSource &&
      cached.scopedKeys === props.scopedKeys &&
      cached.query === query &&
      cached.sortOrder === props.sidebarThreadSortOrder
    ) {
      return cached.sorted;
    }
    const titlePart = query.toLowerCase();
    const filtered =
      props.scopedKeys === null && titlePart === ""
        ? archivedSource
        : archivedSource.filter((card) =>
            card.title.toLowerCase().includes(titlePart) &&
            (props.scopedKeys?.has(`${cardEnvironmentId(card)}:${card.projectId ?? ""}`) ?? true));
    const sorted = filtered.toSorted((left, right) => {
      if (props.sidebarThreadSortOrder === "created_at") {
        const leftTs = left.createdAt ?? left.updatedAt;
        const rightTs = right.createdAt ?? right.updatedAt;
        return rightTs.localeCompare(leftTs) || right.id.localeCompare(left.id);
      }
      const leftTs = left.archivedAt ?? left.updatedAt;
      const rightTs = right.archivedAt ?? right.updatedAt;
      return rightTs.localeCompare(leftTs) || right.id.localeCompare(left.id);
    });
    sortedCache.current = {
      source: archivedSource,
      scopedKeys: props.scopedKeys,
      query,
      sortOrder: props.sidebarThreadSortOrder,
      sorted,
    };
    return sorted;
  });

  const shownArchived = archived.length <= visibleCount ? archived : archived.slice(0, visibleCount);
  // Threads the host still has: the count covers them, and Show more reads them once the rows here run out.
  const unseen = unseenArchived(pages.state, archived);
  const total = archived.length + unseen;
  const hiddenArchived = total - shownArchived.length;
  const reading = pages.state.loading;
  const pageStatus = shownArchived.length < archived.length ? "ready" : reading ? "loading" : pages.state.failed ? "failed" : "ready";
  const showMore = () => {
    if (pageStatus === "failed") {
      pages.more();
      return;
    }
    setVisibleCount((n) => n + SECTION_PAGE_COUNT);
    if (unseen > 0 && visibleCount + SECTION_PAGE_COUNT > archived.length) pages.more();
  };

  // The search field's arrows and Enter walk these rows while the view searches.
  usePublishedArchivedRows(query === "" ? null : shownArchived.map((card) => threadKey(card.id, card.machine)));
  const openThread = (key: string) => {
    if (query === "") props.onOpenThread(key);
    else openSidebarSearchResult(key, props.onOpenThread, null);
  };

  const handleUnarchive = (card: Goat2SidebarCard) => {
    if (!hostClient) return;
    const key = threadKey(card.id, card.machine);
    if (unarchivingKeys.has(key)) return;
    setUnarchivingKeys((current) => {
      const next = new Set(current);
      next.add(key);
      return next;
    });
    void hostClient
      .command({
        type: "archive_thread",
        threadId: card.id,
        archived: false,
        ...(card.machine ? { machine: card.machine } : {}),
      })
      .then((result) => {
        if (!result.ok) {
          props.onError(
            t("sidebar.archived.unarchiveFailed", {
              reason:
                (result.error?.message ? localizeHostError(result.error.message) : null) ??
                t("settings.archived.errorGeneric"),
            }),
          );
        }
      })
      .finally(() => {
        setUnarchivingKeys((current) => {
          if (!current.has(key)) return current;
          const next = new Set(current);
          next.delete(key);
          return next;
        });
      });
  };

  const projectLabelOf = (card: Goat2SidebarCard): string | null => {
    if (card.projectId !== null) {
      const envId = card.machine ? cardEnvironmentId(card) : GOAT2_ENVIRONMENT_ID;
      const name = props.projectLookup.displayNameByKey.get(`${envId}:${card.projectId}`);
      if (name) return name;
    }
    return cardProjectLabel(card);
  };

  return (
    <div
      data-goat2-thread-list=""
      data-sidebar-view="archived"
      className="flex min-w-0 flex-1 flex-col gap-1 px-1"
    >
      <div className="mx-0.5 flex h-8 items-center justify-between gap-2 px-2">
        <span className="flex items-center gap-1.5 text-xs font-medium text-sidebar-muted-foreground">
          <ArchiveIcon aria-hidden="true" className="size-3.5 text-sidebar-muted-foreground" />
          <span>{t("sidebar.archived.heading")}</span>
          <span className="font-normal tabular-nums text-sidebar-muted-foreground">
            {total}
          </span>
        </span>
        <button
          type="button"
          data-archived-exit=""
          onClick={() => setSidebarArchivedOnly(false)}
          className="cursor-pointer rounded-sm px-1.5 py-0.5 text-xs font-medium text-sidebar-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
        >
          {t("sidebar.archived.showActive")}
        </button>
      </div>

      {archived.length === 0 && (reading || pages.state.failed || unseen > 0) ? (
        <ul role="presentation" className="flex flex-col gap-0.5">
          <ShowMoreRow id="archived:more" count={Math.min(Math.max(unseen, 1), SECTION_PAGE_COUNT)} status={pageStatus} onClick={pages.more} />
        </ul>
      ) : archived.length === 0 ? (
        <div
          data-archived-empty=""
          className="flex flex-1 flex-col"
        >
          <EmptyList>{t(query === "" ? "sidebar.archived.empty" : "sidebar.search.noResults")}</EmptyList>
        </div>
      ) : (
        <ul
          role={query === "" ? "presentation" : "listbox"}
          id={query === "" ? undefined : "sidebar-thread-search-results"}
          aria-label={query === "" ? undefined : t("sidebar.archived.heading")}
          className="flex flex-col gap-0.5"
        >
          {shownArchived.map((card, index) => {
            const openKey = threadKey(card.id, card.machine);
            const active = props.activeThreadId === openKey;
            const highlighted = query !== "" && props.highlightedIndex === index;
            const projectLabel = projectLabelOf(card);
            const busy = unarchivingKeys.has(openKey);
            return (
              <li
                key={openKey}
                id={query === "" ? undefined : `sidebar-thread-search-result-${index}`}
                role={query === "" ? undefined : "option"}
                aria-selected={query === "" ? undefined : highlighted}
                data-archived-row={openKey}
                className={`group/archived-row mx-0.5 flex items-center gap-1 rounded-md pr-1 transition-colors ${
                  active ? "bg-sidebar-row-selected" : highlighted ? "bg-sidebar-row-hover" : "hover:bg-sidebar-row-hover"
                }`}
              >
                <button
                  type="button"
                  data-archived-open={openKey}
                  onClick={() => openThread(openKey)}
                  className="flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 rounded-md px-2 py-1.5 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                >
                  <span className="truncate text-[13px] font-medium text-sidebar-foreground">
                    {card.title}
                  </span>
                  {projectLabel ? (
                    <span className="truncate text-xs text-sidebar-muted-foreground">
                      {projectLabel}
                    </span>
                  ) : null}
                </button>
                {hostClient ? (
                  <button
                    type="button"
                    data-archived-unarchive={openKey}
                    aria-label={t("sidebar.archived.unarchiveAria", { title: card.title })}
                    disabled={busy}
                    onClick={() => handleUnarchive(card)}
                    className="flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground opacity-80 transition-colors hover:bg-background/80 hover:text-sidebar-foreground hover:opacity-100 disabled:pointer-events-none disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    <ArchiveXIcon aria-hidden="true" className="size-3.5" />
                  </button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
      {archived.length > 0 && (hiddenArchived > 0 || pageStatus === "failed") ? (
        <ul role="presentation">
          <ShowMoreRow
            id="archived:more"
            count={Math.min(hiddenArchived, SECTION_PAGE_COUNT)}
            status={pageStatus}
            onClick={showMore}
          />
        </ul>
      ) : null}
    </div>
  );
}
