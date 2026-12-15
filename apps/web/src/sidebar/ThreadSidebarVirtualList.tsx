// GOAT 2 Part 5 Blocker S25: LegendList virtualization for large thread sidebars.
// Preserves Priority, Pinned (with @dnd-kit drag-to-reorder), Snoozed, and Threads sections,
// context menus, unread/snooze/child-state badges, and keyboard navigation (row arrows + global shortcuts).
import { LegendList, type LegendListRef } from "@legendapp/list/react";
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { ProviderDriverKind, ProviderInstanceId } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { pinOrderKeyBetween } from "@goat2/client/thread-sort";
import type { createLaunchScrollAnchor } from "./launchScrollAnchor.ts";
import { LaunchGroupMore, MAX_LAUNCH_INDENT } from "./Goat2SidebarLaunchGroup.tsx";
import { resolveSidebarRowVariant, type SidebarRowLayout } from "./sidebarRowLayout.ts";
import { useWebT } from "../i18n/index.ts";
import type { SidebarSection } from "../components/Sidebar.logic.ts";
import { SidebarSectionHeader } from "../components/sidebar/SidebarListMarkers.tsx";
import { SidebarPriorityHeader } from "../components/sidebar/SidebarPriorityHeader.tsx";
import type { SidebarProviderEntry } from "../components/sidebar/SidebarThreadRow.tsx";
import { ChevronDownIcon, ChevronRightIcon } from "../components/solar/index.tsx";
import { SidebarThreadUndoNotice } from "../components/sidebar/SidebarThreadUndoNotice.tsx";

/** Minimum expanded sidebar item count before switching from plain DOM list to LegendList virtualization. */
export const SIDEBAR_VIRTUALIZE_THRESHOLD = 200;

// GOAT 2 (mesh-30, PRD perf.md #14): Priority and Pinned list this many rows in non-virtualized mode, then a
// "Show N more" row in the settled shelf's markup adds a page.
export const SECTION_INITIAL_COUNT = 50;
export const SECTION_PAGE_COUNT = 50;

/** The first count rows, plus the open thread's row when it ranks further down (it is always listed, as the settled
 * shelf keeps it: v1 projectSettledLaunchShelf routeKey). */
export function windowRows<T>(
  rows: ReadonlyArray<T>,
  count: number,
  page: number,
  keyOf: (row: T) => string,
  routeKey: string | null,
): { shown: T[]; hidden: number; next: number } {
  if (rows.length <= count) return { shown: [...rows], hidden: 0, next: 0 };
  const routeAt = routeKey === null ? -1 : rows.findIndex((row) => keyOf(row) === routeKey);
  const listed = (n: number) => Math.min(rows.length, n) + (routeAt >= n ? 1 : 0);
  const shown = rows.slice(0, count);
  if (routeAt >= count) {
    const routed = rows[routeAt];
    if (routed !== undefined) shown.push(routed);
  }
  return { shown, hidden: rows.length - shown.length, next: listed(count + page) - listed(count) };
}

/** v1 topOfPinnedRunOrderKey (hooks/threadPinOrder.ts:4-11, goat 916b5ccc1b2) over the shown pins. */
export function topOfPinnedRunOrderKey(keys: ReadonlyArray<string | null | undefined>): string | null {
  let firstKey: string | null = null;
  for (const key of keys) {
    if (key == null) continue;
    if (firstKey === null || key < firstKey) firstKey = key;
  }
  return pinOrderKeyBetween(null, firstKey);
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
export function providerEntriesOf(
  providers: ReadonlyArray<Goat2SidebarProvider> | null,
): ReadonlyMap<string, SidebarProviderEntry> {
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

/** Single collapsed bottom row inside Threads ("Snoozed · N"), expandable on click to reveal snoozed thread rows. */
export function SidebarSnoozedRow({
  count,
  expanded,
  onToggle,
}: {
  readonly count: number;
  readonly expanded: boolean;
  readonly onToggle: () => void;
}) {
  const webT = useWebT();
  return (
    <li
      data-thread-selection-safe
      data-testid="sidebar-snoozed-header"
      className="relative mx-0.5 h-8 list-none"
    >
      <button
        type="button"
        data-sidebar-unparent-target=""
        data-sidebar-row="shelf:snoozed"
        data-sidebar-parent="shelf:settled"
        data-testid="sidebar-snoozed-shelf-toggle"
        aria-expanded={expanded}
        onClick={onToggle}
        className="flex h-full w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs font-medium text-sidebar-muted-foreground/75 transition-colors hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        {expanded ? (
          <ChevronDownIcon aria-hidden className="size-3.5 shrink-0 opacity-75" />
        ) : (
          <ChevronRightIcon aria-hidden className="size-3.5 shrink-0 opacity-75" />
        )}
        <span className="truncate tabular-nums">{webT("sidebar.projects.snoozedRow", { count })}</span>
      </button>
    </li>
  );
}

/** Settled shelf "Show N more" row, also paging Priority and Pinned sections. */
export function ShowMoreRow({
  id,
  parent,
  count,
  onClick,
}: {
  id: string;
  parent?: string;
  count: number;
  onClick: () => void;
}) {
  const webT = useWebT();
  return (
    <li className="list-none">
      <button
        type="button"
        data-sidebar-row={id}
        data-sidebar-parent={parent}
        onClick={onClick}
        className="flex h-9 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-left text-sm text-sidebar-muted-foreground/55 hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring redesign:text-sidebar-muted-foreground"
      >
        <ChevronDownIcon aria-hidden className="size-4 shrink-0" />
        {webT("sidebar.list.showMore", { count })}
      </button>
    </li>
  );
}

/** Estimated size of a two-line sidebar card row (`[contain-intrinsic-size:auto_58px]` + 1px gap). */
const ESTIMATED_THREAD_ROW_SIZE = 59;
const VIRTUAL_DRAW_DISTANCE = 300;
const ESTIMATED_SIDEBAR_LIST_SIZE = { width: 260, height: 640 };
/** How long a launch group click holds the scroll position when no size change arrives (a safety net). */
const LAUNCH_GROUP_HOLD_MS = 400;
/** How long the hold lasts after the last item size change it covers (the group's rows settle in one or two passes). */
const LAUNCH_GROUP_HOLD_SETTLE_MS = 120;

/** Well-known symbol shared with `src/ui-state/sidebarJump.ts` so Cmd+1..9 and prev/next see full logical order. */
export const SIDEBAR_THREAD_ORDER_SYMBOL = Symbol.for("goat2.sidebarThreadOrder");

export type SidebarVirtualItem =
  | { readonly kind: "priority-header"; readonly key: "priority-header"; readonly count: number }
  | { readonly kind: "pinned-header"; readonly key: "pinned-header" }
  | { readonly kind: "snoozed-header"; readonly key: "snoozed-shelf-header"; readonly count: number; readonly expanded: boolean }
  | { readonly kind: "settled-controls"; readonly key: "settled-controls"; readonly controls: ReactNode }
  | { readonly kind: "settled-header"; readonly key: "settled-shelf-header"; readonly count: number; readonly expanded: boolean }
  | {
      readonly kind: "launch-more";
      readonly key: string;
      readonly parentKey: string;
      readonly depth: number;
      readonly hidden: number;
    }
  | {
      readonly kind: "thread";
      readonly depth: number;
      readonly parentKey: string | undefined;
      readonly parentVariant: "card" | "slim" | undefined;
      readonly expanded: boolean;
      readonly key: string;
      readonly threadId: string;
      readonly thread: EnvironmentThreadShell;
      readonly section: SidebarSection;
      readonly unread: boolean;
    };

export interface BuildSidebarVirtualItemsInput {
  readonly priorityRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly activeRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly visibleSnoozed: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedOpen: boolean;
  readonly settledRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly settledOrder?: readonly EnvironmentThreadShell[];
  readonly settledControls?: ReactNode;
  readonly settledCount: number;
  readonly foldOpen: boolean;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly isUnread: (key: string) => boolean;
  readonly openKey?: (thread: EnvironmentThreadShell) => string;
  readonly launch?: {
    readonly layout: SidebarRowLayout;
    readonly childrenByParentKey: ReadonlyMap<string, readonly EnvironmentThreadShell[]>;
    readonly shownChildren: (key: string) => readonly EnvironmentThreadShell[];
    readonly sectionOf: (child: EnvironmentThreadShell) => SidebarSection;
  };
}

export interface SidebarVirtualModel {
  readonly items: ReadonlyArray<SidebarVirtualItem>;
  readonly orderedThreadIds: ReadonlyArray<string>;
}

/** Builds the flat section-ordered row model for LegendList and the logical thread ID order for shortcuts. */
export function buildSidebarVirtualItems(input: BuildSidebarVirtualItemsInput): SidebarVirtualModel {
  const items: SidebarVirtualItem[] = [];
  const orderedThreadIds: string[] = [];
  const { launch } = input;
  // The fold is a cycle-free forest. Keep the toggle in its parent's row and
  // emit each visible descendant and page control once, in display order.
  const pushThread = (
    thread: EnvironmentThreadShell, section: SidebarSection, depth = 0,
    parentKey?: string, parentVariant?: "card" | "slim",
  ) => {
    const key = input.keyOf(thread);
    const threadId = input.openKey?.(thread) ?? thread.id;
    const children = launch?.childrenByParentKey.get(key);
    const shown = launch && children ? launch.shownChildren(key) : undefined;
    items.push({
      kind: "thread", key, threadId, thread, section, unread: input.isUnread(key),
      depth, parentKey, parentVariant, expanded: Boolean(shown?.length),
    });
    orderedThreadIds.push(threadId);
    if (!launch || !children || !shown?.length) return;
    const variant = resolveSidebarRowVariant(section, parentVariant, launch.layout);
    for (const child of shown) pushThread(child, launch.sectionOf(child), depth + 1, key, variant);
    const hidden = children.length - shown.length;
    if (hidden > 0) items.push({ kind: "launch-more", key: "launch-more:" + key, parentKey: key, depth: depth + 1, hidden });
  };

  if (input.pinnedRows.length > 0) {
    items.push({ kind: "pinned-header", key: "pinned-header" });
    for (const thread of input.pinnedRows) pushThread(thread, "pinned");
  }
  if (input.priorityRows.length > 0) {
    items.push({ kind: "priority-header", key: "priority-header", count: input.priorityRows.length });
    for (const thread of input.priorityRows) pushThread(thread, "priority");
  }
  for (const thread of input.activeRows) pushThread(thread, "active");
  items.push({
    kind: "settled-header",
    key: "settled-shelf-header",
    count: input.settledCount,
    expanded: input.foldOpen,
  });
  // Paging limits the mounted list. Shortcuts still traverse every loaded row of an open
  // shelf, and selecting one outside the current page pins it in the rendered window.
  const rendered = new Set(input.settledRows);
  for (const thread of input.settledOrder ?? input.settledRows) {
    if (rendered.has(thread)) pushThread(thread, "settled");
    else orderedThreadIds.push(input.openKey?.(thread) ?? thread.id);
  }
  if (input.settledControls) {
    items.push({ kind: "settled-controls", key: "settled-controls", controls: input.settledControls });
  }
  if (input.snoozedRows.length > 0) {
    items.push({
      kind: "snoozed-header",
      key: "snoozed-shelf-header",
      count: input.snoozedRows.length,
      expanded: input.snoozedOpen,
    });
    for (const thread of input.visibleSnoozed) pushThread(thread, "snoozed");
  }

  return { items, orderedThreadIds };
}

function virtualItemRowAttr(item: SidebarVirtualItem): string | null {
  if (item.kind === "thread") return item.key;
  if (item.kind === "snoozed-header") return "shelf:snoozed";
  if (item.kind === "settled-header") return "shelf:settled";
  return null;
}

function virtualItemsAreEqual(previous: SidebarVirtualItem, next: SidebarVirtualItem): boolean {
  if (previous.kind !== next.kind || previous.key !== next.key) return false;
  if (previous.kind === "thread" && next.kind === "thread") {
    return (
      previous.thread === next.thread &&
      previous.expanded === next.expanded &&
      previous.depth === next.depth &&
      previous.parentKey === next.parentKey &&
      previous.parentVariant === next.parentVariant &&
      previous.section === next.section &&
      previous.unread === next.unread
    );
  }
  if (previous.kind === "launch-more" && next.kind === "launch-more") {
    return previous.hidden === next.hidden && previous.depth === next.depth;
  }
  if (previous.kind === "settled-controls" && next.kind === "settled-controls") return previous.controls === next.controls;
  if (previous.kind === "priority-header" && next.kind === "priority-header") {
    return previous.count === next.count;
  }
  if (
    (previous.kind === "snoozed-header" && next.kind === "snoozed-header") ||
    (previous.kind === "settled-header" && next.kind === "settled-header")
  ) {
    return previous.count === next.count && previous.expanded === next.expanded;
  }
  return true;
}

function escapeAttrValue(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

export interface ThreadSidebarVirtualListProps {
  readonly rowLayout?: "auto" | "two-line" | "one-line";
  readonly items: ReadonlyArray<SidebarVirtualItem>;
  readonly orderedThreadIds: ReadonlyArray<string>;
  readonly activeKey: string | null;
  readonly draggingPinKey: string | null;
  readonly renamingKey: string | null;
  readonly canMarkAllRead: boolean;
  readonly onMarkAllRead: () => void;
  readonly canClearRead: boolean;
  readonly onClearRead: () => void;
  readonly onToggleSnoozed: () => void;
  readonly onToggleFold: () => void;
  readonly launchAnchor: ReturnType<typeof createLaunchScrollAnchor>;
  readonly onShowMore: (key: string) => void;
  readonly renderThreadRow: (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string, parentVariant?: "card" | "slim") => ReactNode;
  readonly extraData: unknown;
}

export function ThreadSidebarVirtualList(props: ThreadSidebarVirtualListProps) {
  const webT = useWebT();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<LegendListRef | null>(null);
  const [initialPosition] = useState(() => props.launchAnchor.virtualPosition(props.items));
  const lastScrolledActiveKeyRef = useRef(initialPosition ? props.activeKey : null);
  const pendingFocusFrameRef = useRef<number | null>(null);
  // A toggle or paging click inserts rows below the pointer. Suppress
  // LegendList's automatic re-anchoring until those rows have been measured.
  const [holdingScroll, setHoldingScroll] = useState(false);
  const holdTimerRef = useRef<number | null>(null);
  const releaseHoldAfter = (ms: number) => {
    if (holdTimerRef.current !== null) window.clearTimeout(holdTimerRef.current);
    holdTimerRef.current = window.setTimeout(() => {
      holdTimerRef.current = null;
      setHoldingScroll(false);
    }, ms);
  };
  const handleClickCapture = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (!(event.target instanceof Element) || event.target.closest("[data-launch-group-control]") === null) return;
    const scroller = listRef.current?.getScrollableNode();
    if (scroller) props.launchAnchor.capture(event.target, scroller);
    setHoldingScroll(true);
    releaseHoldAfter(LAUNCH_GROUP_HOLD_MS);
  };

  // The list root carries the full logical order, independently of the mounted page.
  const attachList = (node: HTMLDivElement | null) => {
    if (!node) return;
    containerRef.current = node;
    const host = node as unknown as Record<symbol, unknown>;
    host[SIDEBAR_THREAD_ORDER_SYMBOL] = props.orderedThreadIds;
    return () => {
      delete host[SIDEBAR_THREAD_ORDER_SYMBOL];
      containerRef.current = null;
    };
  };

  // ratchet-allow react-effect-hooks -- scrolls a newly selected thread into view when it is outside the mounted LegendList window
  useEffect(() => {
    if (props.activeKey === null) {
      lastScrolledActiveKeyRef.current = null;
      return;
    }
    if (props.activeKey === lastScrolledActiveKeyRef.current) return;
    const index = props.items.findIndex((item) => item.kind === "thread" && item.key === props.activeKey);
    if (index < 0 || listRef.current === null) return;
    lastScrolledActiveKeyRef.current = props.activeKey;
    const existing = listRef.current.getState?.().elementAtIndex(index);
    if (existing instanceof HTMLElement) {
      existing.scrollIntoView({ block: "nearest", inline: "nearest" });
      return;
    }
    void listRef.current.scrollIndexIntoView?.({ index, animated: false });
  }, [props.activeKey, props.items]);

  // ratchet-allow react-effect-hooks -- cancels any pending focus animation frame and scroll hold timer on unmount
  useEffect(() => {
    return () => {
      if (pendingFocusFrameRef.current !== null) {
        cancelAnimationFrame(pendingFocusFrameRef.current);
        pendingFocusFrameRef.current = null;
      }
      if (holdTimerRef.current !== null) {
        window.clearTimeout(holdTimerRef.current);
        holdTimerRef.current = null;
      }
    };
  }, []);

  const focusRowByAttr = (rowAttr: string): boolean => {
    const root = containerRef.current;
    if (!root) return false;
    const target = root.querySelector<HTMLElement>(`[data-sidebar-row="${escapeAttrValue(rowAttr)}"]`);
    if (!target) return false;
    target.focus();
    target.scrollIntoView({ block: "nearest", inline: "nearest" });
    return true;
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp" && event.key !== "Home" && event.key !== "End") {
      return;
    }
    const eventTarget = event.target;
    if (!(eventTarget instanceof HTMLElement)) return;
    if (eventTarget.closest("input, textarea, [contenteditable='true'], [role='menu'], [role='dialog']")) {
      return;
    }
    const currentRow = eventTarget.closest<HTMLElement>("[data-sidebar-row]");
    const currentAttr = currentRow?.getAttribute("data-sidebar-row");
    if (!currentAttr) return;

    const navigable: Array<{ readonly index: number; readonly rowAttr: string }> = [];
    for (let index = 0; index < props.items.length; index++) {
      const item = props.items[index];
      if (!item) continue;
      const rowAttr = virtualItemRowAttr(item);
      if (rowAttr !== null) navigable.push({ index, rowAttr });
    }
    const currentPos = navigable.findIndex((entry) => entry.rowAttr === currentAttr);
    if (currentPos < 0) return;

    const nextPos =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? navigable.length - 1
          : Math.min(navigable.length - 1, Math.max(0, currentPos + (event.key === "ArrowDown" ? 1 : -1)));
    const target = navigable[nextPos];
    if (!target || nextPos === currentPos) return;

    event.preventDefault();
    if (pendingFocusFrameRef.current !== null) {
      cancelAnimationFrame(pendingFocusFrameRef.current);
      pendingFocusFrameRef.current = null;
    }
    if (focusRowByAttr(target.rowAttr)) return;
    const scrollPromise = listRef.current?.scrollIndexIntoView?.({ index: target.index, animated: false });
    void Promise.resolve(scrollPromise).then(() => {
      pendingFocusFrameRef.current = requestAnimationFrame(() => {
        pendingFocusFrameRef.current = null;
        focusRowByAttr(target.rowAttr);
      });
    });
  };

  const alwaysRenderKeys: string[] = [];
  if (props.draggingPinKey !== null) alwaysRenderKeys.push(props.draggingPinKey);
  if (props.renamingKey !== null && props.renamingKey !== props.draggingPinKey) {
    alwaysRenderKeys.push(props.renamingKey);
  }

  return (
    <div
      ref={attachList}
      role="presentation"
      data-goat2-thread-list=""
      data-goat2-thread-list-virtualized="true"
      data-dragging-pin={props.draggingPinKey !== null ? "" : undefined}
      onKeyDown={handleKeyDown}
      onClickCapture={handleClickCapture}
      className="relative flex min-h-0 min-w-0 flex-1 flex-col"
    >
      <LegendList<SidebarVirtualItem>
        ref={listRef}
        data={props.items}
        {...(initialPosition ? { initialScrollIndex: initialPosition } : {})}
        keyExtractor={(item) => item.key}
        getItemType={(item) => (item.kind === "thread" ? "thread" : "header")}
        itemsAreEqual={virtualItemsAreEqual}
        extraData={props.extraData}
        recycleItems={false}
        estimatedItemSize={props.rowLayout === "one-line" ? 37 : ESTIMATED_THREAD_ROW_SIZE}
        estimatedListSize={ESTIMATED_SIDEBAR_LIST_SIZE}
        drawDistance={VIRTUAL_DRAW_DISTANCE}
        {...(alwaysRenderKeys.length > 0 ? { alwaysRender: { keys: alwaysRenderKeys } } : {})}
        {...(holdingScroll
          ? {
              maintainVisibleContentPosition: false,
              onItemSizeChanged: () => releaseHoldAfter(LAUNCH_GROUP_HOLD_SETTLE_MS),
            }
          : {})}
        className="min-h-0 flex-1 overflow-x-hidden"
        style={{ height: "100%" }}
        renderItem={({ item }) => {
          if (item.kind === "priority-header") {
            return (
              <ul role="presentation" className="m-0 list-none p-0 pb-px">
                <SidebarPriorityHeader
                  count={item.count}
                  canMarkAllRead={props.canMarkAllRead}
                  onMarkAllRead={props.onMarkAllRead}
                  canClearRead={props.canClearRead}
                  onClearRead={props.onClearRead}
                />
              </ul>
            );
          }
          if (item.kind === "pinned-header") {
            return (
              <ul role="presentation" className="m-0 list-none p-0 pb-px">
                <li data-sidebar-unparent-target="" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
                  <span className="text-xs font-medium text-sidebar-foreground">{webT("sidebar.list.pinned")}</span>
                </li>
              </ul>
            );
          }
          if (item.kind === "snoozed-header") {
            return (
              <ul role="presentation" className="m-0 list-none p-0 pb-px">
                <SidebarSnoozedRow
                  count={item.count}
                  expanded={item.expanded}
                  onToggle={props.onToggleSnoozed}
                />
              </ul>
            );
          }
          if (item.kind === "settled-controls") {
            return <ul role="presentation" className="m-0 list-none p-0 pb-px">{item.controls}</ul>;
          }
          if (item.kind === "settled-header") {
            return (
              <ul role="presentation" className="m-0 list-none p-0 pb-px">
                <SidebarSectionHeader
                  marker="settled-header"
                  label={webT("sidebar.list.threads")}
                  count={item.count}
                  hostsUndoNotice={false}
                  toggle={{ expanded: item.expanded, onToggle: props.onToggleFold }}
                />
              </ul>
            );
          }
          // Match the plain list's pl-3 per level while leaving deep titles readable.
          const indent = item.depth === 0 ? undefined : { paddingLeft: `calc(var(--spacing) * ${Math.min(item.depth, MAX_LAUNCH_INDENT) * 3})` };
          if (item.kind === "launch-more") {
            return (
              <ul role="presentation" className="m-0 list-none p-0 pb-px" style={indent}>
                <LaunchGroupMore parentKey={item.parentKey} hidden={item.hidden} onShowAll={props.onShowMore} />
              </ul>
            );
          }
          return (
            <ul
              role={item.parentKey ? "group" : "presentation"}
              aria-label={item.parentKey ? webT("sidebar.launch.listAria") : undefined}
              style={indent}
              data-launch-depth={item.depth}
              data-goat2-unread={item.unread ? "" : undefined}
              data-dragging-pin-item={item.key === props.draggingPinKey ? "" : undefined}
              className="m-0 list-none p-0 pb-px"
            >
              {props.renderThreadRow(item.thread, item.section, item.parentKey, item.parentVariant)}
            </ul>
          );
        }}
      />
      {/* Mounted once at the bottom of the virtualized viewport so LegendList never virtualizes it away or clips it. */}
      <SidebarThreadUndoNotice className="absolute inset-x-0.5 bottom-1 z-20 bg-sidebar surface-grain" />
    </div>
  );
}

export interface ThreadSidebarVirtualSearchListProps {
  readonly results: ReadonlyArray<EnvironmentThreadShell>;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly highlightedIndex: number;
  readonly renderResult: (thread: EnvironmentThreadShell, index: number) => ReactNode;
  readonly extraData: unknown;
}

export function ThreadSidebarVirtualSearchList(props: ThreadSidebarVirtualSearchListProps) {
  const webT = useWebT();
  const listRef = useRef<LegendListRef | null>(null);

  // ratchet-allow react-effect-hooks -- keeps keyboard-highlighted search result scrolled into view in virtualized results
  useEffect(() => {
    if (props.highlightedIndex < 0 || props.highlightedIndex >= props.results.length) return;
    const existing = listRef.current?.getState?.().elementAtIndex(props.highlightedIndex);
    if (existing instanceof HTMLElement) {
      existing.scrollIntoView({ block: "nearest", inline: "nearest" });
      return;
    }
    void listRef.current?.scrollIndexIntoView?.({ index: props.highlightedIndex, animated: false });
  }, [props.highlightedIndex, props.results]);

  return (
    <div
      id="sidebar-thread-search-results"
      role="listbox"
      aria-label={webT("sidebar.list.searchResultsAria")}
      data-goat2-search-virtualized="true"
      className="flex min-h-0 flex-1 flex-col"
    >
      <LegendList<EnvironmentThreadShell>
        ref={listRef}
        data={props.results}
        keyExtractor={(thread) => props.keyOf(thread)}
        extraData={props.extraData}
        recycleItems={false}
        estimatedItemSize={ESTIMATED_THREAD_ROW_SIZE}
        estimatedListSize={ESTIMATED_SIDEBAR_LIST_SIZE}
        drawDistance={VIRTUAL_DRAW_DISTANCE}
        className="min-h-0 flex-1 overflow-x-hidden"
        style={{ height: "100%" }}
        renderItem={({ item, index }) => (
          <ul role="presentation" className="m-0 list-none p-0 pb-px">
            {props.renderResult(item, index)}
          </ul>
        )}
      />
    </div>
  );
}
