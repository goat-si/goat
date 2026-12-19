// @vitest-environment jsdom
import { installJsdomLayoutMocks, VIEWPORT_HEIGHT } from "../test/virtualListLayout.ts";
import { ProjectCardPager } from "@goat2/client";
import type { ProjectCardRequest } from "@goat2/contracts-rs";
import { DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS } from "../palette/search.ts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadThreadMenu } from "./sidebarRowHelpers.ts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { OfflineTransport } from "../host/transport.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { resolveAdjacentThreadId, visibleSidebarThreadIds } from "../ui-state/shortcuts.ts";
import { dismissContextMenu } from "../contextMenuFallback.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { __resetNewThreadDraftForTests, readNewThreadDraft } from "../newThreadDraft.ts";
import { V1I18n } from "../i18n.tsx";
import { clearSidebarUndo, pushSidebarUndo } from "../components/sidebar/sidebarUndoStore.ts";
import { clearPalettePortStateForTests, installPalettePort } from "../palette/palettePort.ts";
import { clearThreadSidebarSearch, ThreadSidebarHeader } from "./ThreadSidebarHeader.tsx";
import { SIDEBAR_VIRTUALIZE_THRESHOLD, ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import { buildSidebarVirtualItems } from "./ThreadSidebarVirtualList.tsx";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { resetLaunchGroupSession } from "../components/sidebar/useLaunchGroups.ts";
import { resetLaunchGroupShowMore } from "./launchGroupShowMore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(
  id: string,
  title: string,
  index: number,
  overrides: Partial<Goat2SidebarCard> = {},
): Goat2SidebarCard {
  const updatedAt = new Date(Date.UTC(2026, 10, 30, 12, 0, 0) - index * 1000).toISOString();
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat2",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt,
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as Goat2SidebarCard;
}

let cleanup: (() => void) | null = null;

function renderList(
  props: Partial<ThreadSidebarListProps> & { readonly cards: Record<string, Goat2SidebarCard> },
  options?: { readonly includeHeader?: boolean; readonly client?: HostClient },
) {
  const container = document.createElement("div");
  container.style.height = `${VIEWPORT_HEIGHT}px`;
  document.body.appendChild(container);
  const root = createRoot(container);
  const noop = () => {};
  const hostClient = options?.client ?? new HostClient(new OfflineTransport(), {
    outbox: memoryStorage(),
    cache: null,
    demo: null,
  });
  const mergedProps: ThreadSidebarListProps = {
    activeThreadId: null,
    foldOpen: true,
    onFoldOpenChange: noop,
    snoozedOpen: false,
    onSnoozedOpenChange: noop,
    onOpenThread: noop,
    onPin: noop,
    onUnpin: noop,
    onReorderPinned: async () => true,
    onRename: noop,
    onSettle: noop,
    onUnsettle: noop,
    onSnooze: noop,
    onUnsnooze: noop,
    onSetAutoSettle: noop,
    onArchive: noop,
    onRegenerateTitle: noop,
    onDelete: noop,
    onError: noop,
    onMarkRead: async () => true,
    providers: null,
    projects: [],
    ...props,
  };
  const renderElement = (nextProps: ThreadSidebarListProps) =>
    createElement(
      V1I18n,
      null,
      createElement(
        HostProvider,
        {
          value: {
            client: hostClient,
            now: () => new Date("2026-11-30T12:10:00.000Z"),
            desktop: false,
            build: null,
          },
          children: createElement(
            "div",
            { style: { display: "flex", flexDirection: "column", height: `${VIEWPORT_HEIGHT}px` } },
            options?.includeHeader
              ? createElement(ThreadSidebarHeader, {
                  projects: [],
                  onNewThread: noop,
                  onOpenThread: nextProps.onOpenThread,
                })
              : null,
            createElement(ThreadSidebarList, nextProps),
          ),
        },
      ),
    );

  act(() => {
    root.render(renderElement(mergedProps));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return {
    container,
    rerender: (patch: Partial<ThreadSidebarListProps>) => {
      act(() => {
        root.render(renderElement({ ...mergedProps, ...patch }));
      });
    },
  };
}

beforeEach(() => {
  installJsdomLayoutMocks();
});

afterEach(() => {
  dismissContextMenu(false);
  cleanup?.();
  cleanup = null;
  clearSidebarUndo();
  setWebLocaleForTest(null);
  clearThreadSidebarSearch();
  clearPalettePortStateForTests();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});


/** Opens the row menu's More submenu (owner 2026-12-11), where the secondary thread actions live. */
function openMoreSubmenu(): void {
  const more = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) => b.textContent?.trim() === "More");
  expect(more, "More submenu").toBeDefined();
  more!.click();
}

beforeAll(() => loadThreadMenu()); // The row menu is its own chunk: loaded first, as the idle preload does.
describe("S25 ThreadSidebarList LegendList virtualization", () => {
  it("places active virtual rows before the settled shelf", () => {
    const card = makeCard("reopened", "Reopened thread", 0, { settledOverride: "active" });
    const thread = cardShell(card, { reopened: card })!;
    const model = buildSidebarVirtualItems({ priorityRows: [], pinnedRows: [], activeRows: [thread], snoozedRows: [], visibleSnoozed: [], snoozedOpen: false, settledRows: [], settledCount: 0, foldOpen: false, keyOf: (row) => row.id as string, isUnread: () => false });
    expect(model.items.map((item) => item.kind)).toEqual(["thread", "settled-header"]);
    expect(model.items[0]).toMatchObject({ section: "active", threadId: "reopened" });
    expect(model.orderedThreadIds).toEqual(["reopened"]);
  });

  it("reveals nested route ancestors and pages after all attention rows in shortcut order", () => {
    const cards: Record<string, Goat2SidebarCard> = {
      launcher: makeCard("launcher", "Launcher", 0),
      branch: makeCard("branch", "Branch", 1, { organizedParentThreadId: "launcher" }),
    };
    for (let i = 0; i < SIDEBAR_VIRTUALIZE_THRESHOLD; i++) {
      cards["other-" + i] = makeCard("other-" + i, "Other " + i, i, { status: "running" });
    }
    for (let i = 0; i < 70; i++) {
      const id = "leaf-" + i;
      cards[id] = makeCard(id, "Leaf " + i, i, {
        organizedParentThreadId: "branch",
        ...(i < 7 ? { status: "needs_you" as const, needsYou: { kind: "approval", summary: "Review" } } : {}),
      });
    }
    const opened: string[] = [];
    const { container } = renderList({ cards, activeThreadId: "leaf-0", onOpenThread: (id) => opened.push(id) });
    const leaves = (count: number) => Array.from({ length: count }, (_, i) => "leaf-" + i);
    expect(visibleSidebarThreadIds(document).slice(0, 10)).toEqual(["launcher", "branch", ...leaves(7), "other-0"]);
    const active = container.querySelector<HTMLElement>('[data-launch-depth="2"] [aria-current="page"]')!;
    expect(active.getAttribute("data-sidebar-parent")).toBe("goat2-local:branch");
    expect(active.closest("[data-launch-group]")).toBeNull();
    const more = container.querySelector<HTMLButtonElement>('[data-launch-more="goat2-local:branch"]')!;
    expect(more.textContent).toBe("+50 more");
    act(() => more.click());
    expect(visibleSidebarThreadIds(document).slice(0, 60)).toEqual(["launcher", "branch", ...leaves(57), "other-0"]);
    const next = container.querySelector<HTMLElement>('[data-sidebar-row="goat2-local:leaf-1"]')!;
    act(() => next.click());
    expect(opened).toEqual(["leaf-1"]);
    const toggle = container.querySelector<HTMLButtonElement>('[data-launch-group="goat2-local:branch"] > button')!;
    act(() => toggle.click());
    expect(visibleSidebarThreadIds(document).slice(0, 3)).toEqual(["launcher", "branch", "other-0"]);
    act(() => toggle.click());
    expect(visibleSidebarThreadIds(document).slice(0, 10)).toEqual(["launcher", "branch", ...leaves(7), "other-0"]);
  });

  it("keeps local and remote children with equal IDs distinct in the virtual shortcut order", () => {
    const machine = { nodeId: "remote-node", name: "Remote" };
    const remote = threadKey("same-id", machine);
    const cards: Record<string, Goat2SidebarCard> = {
      "same-id": makeCard("same-id", "Local child", 0, { status: "running" }),
      [threadKey("remote-parent", machine)]: makeCard("remote-parent", "Remote launcher", 1, { machine, status: "running" }),
      [remote]: makeCard("same-id", "Remote child", 2, { machine, organizedParentThreadId: "remote-parent" }),
    };
    for (let i = 0; i < SIDEBAR_VIRTUALIZE_THRESHOLD; i++) {
      cards["bulk-" + i] = makeCard("bulk-" + i, "Bulk " + i, i + 3, { status: "running" });
    }
    renderList({ cards, activeThreadId: remote });
    expect(visibleSidebarThreadIds(document).slice(0, 3)).toEqual(["same-id", threadKey("remote-parent", machine), remote]);
  });

  it("keeps an explicitly reopened thread with no priority rank out of the settled shelf", () => {
    const card = makeCard("reopened", "Reopened thread", 0, { settledOverride: "active" });
    const view = renderList({ cards: { reopened: card }, foldOpen: true });
    const row = view.container.querySelector('[data-sidebar-row="goat2-local:reopened"]');
    expect(row).not.toBeNull();
    expect(row?.getAttribute("data-sidebar-parent")).not.toBe("shelf:settled");
  });

  it("virtualizes 500 threads with bounded DOM row count, stable Priority/Pinned/Snoozed/Threads ordering, and selection", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    // 10 Priority (running, newest first: p-000..p-009), 5 Pinned (pin-0..pin-4), 5 Snoozed, 480 Settled = 500 total.
    for (let i = 0; i < 10; i++) {
      const id = `p-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Priority task ${i}`, i, {
        status: "running",
        unread: i === 0,
      });
    }
    for (let i = 0; i < 5; i++) {
      const id = `pin-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Pinned task ${i}`, 20 + i, {
        pinnedAt: "2026-11-30T11:00:00.000Z",
        pinOrderKey: `a${i}`,
      });
    }
    const futureBaseMs = Date.now() + 3_600_000;
    for (let i = 0; i < 5; i++) {
      const id = `snz-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Snoozed task ${i}`, 40 + i, {
        snoozedUntil: new Date(futureBaseMs + i * 3_600_000).toISOString(),
        snoozedAt: new Date(Date.now() - 60_000).toISOString(),
      });
    }
    for (let i = 0; i < 480; i++) {
      const id = `set-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Settled thread ${i}`, 100 + i);
    }

    const opened: string[] = [];
    const view = renderList({
      cards,
      activeThreadId: "p-001",
      foldOpen: true,
      snoozedOpen: true,
      onOpenThread: (id) => opened.push(id),
    });

    const listRoot = view.container.querySelector('[data-goat2-thread-list]');
    expect(listRoot).not.toBeNull();
    expect(listRoot!.getAttribute("data-goat2-thread-list-virtualized")).toBe("true");

    // Bounded DOM row count: 500 threads exist, but LegendList mounts only the visible viewport + overscan.
    const mountedCards = view.container.querySelectorAll('[data-testid="sidebar-row-card"]');
    expect(mountedCards.length).toBeGreaterThan(0);
    expect(mountedCards.length).toBeLessThan(80);

    // O(1) unread styling via data-goat2-unread (no giant dynamic <style data-goat2-unread-rows>).
    expect(view.container.querySelector("style[data-goat2-unread-rows]")).toBeNull();
    expect(view.container.querySelector('[data-goat2-unread] [data-sidebar-row*="p-000"]')).not.toBeNull();
    expect(view.container.querySelector('[data-goat2-unread] [data-sidebar-row*="p-001"]')).toBeNull();

    // Priority header shows exact total count (10).
    const priorityHeader = view.container.querySelector('[data-testid="sidebar-priority-header"]');
    expect(priorityHeader?.textContent).toContain("Priority (10)");

    // Logical order exposed for Cmd+1..9 and prev/next shortcuts contains all 500 threads in exact section order:
    // Pinned -> Priority -> Threads (settled) -> Snoozed (folded at the bottom of Threads).
    const logicalIds = visibleSidebarThreadIds(document);
    expect(logicalIds).toHaveLength(500);
    expect(logicalIds.slice(0, 5)).toEqual(Array.from({ length: 5 }, (_, i) => `pin-${String(i).padStart(3, "0")}`));
    expect(logicalIds.slice(5, 15)).toEqual(Array.from({ length: 10 }, (_, i) => `p-${String(i).padStart(3, "0")}`));
    expect(logicalIds[15]).toBe("set-000");
    expect(logicalIds[494]).toBe("set-479");
    expect(logicalIds.slice(495, 500)).toEqual(Array.from({ length: 5 }, (_, i) => `snz-${String(i).padStart(3, "0")}`));

    // Adjacent thread shortcut resolution works across section boundaries and deep into the 500-thread list.
    expect(resolveAdjacentThreadId({ threadIds: logicalIds, currentThreadId: "pin-004", direction: "next" })).toBe("p-000");
    expect(resolveAdjacentThreadId({ threadIds: logicalIds, currentThreadId: "p-009", direction: "next" })).toBe("set-000");
    expect(resolveAdjacentThreadId({ threadIds: logicalIds, currentThreadId: "set-478", direction: "next" })).toBe("set-479");
    expect(resolveAdjacentThreadId({ threadIds: logicalIds, currentThreadId: "set-479", direction: "next" })).toBe("snz-000");

    // Selection state and click-to-open work on mounted virtualized rows.
    const activeRow = view.container.querySelector<HTMLElement>('[data-sidebar-row*="p-001"]');
    expect(activeRow?.getAttribute("aria-current")).toBe("page");

    const thirdRow = view.container.querySelector<HTMLElement>('[data-sidebar-row*="p-002"]');
    expect(thirdRow).not.toBeNull();
    act(() => {
      thirdRow!.click();
    });
    expect(opened).toEqual(["p-002"]);

    // Updating activeThreadId moves aria-current cleanly to the newly selected thread.
    view.rerender({ activeThreadId: "p-002" });
    expect(view.container.querySelector('[data-sidebar-row*="p-001"]')?.getAttribute("aria-current")).toBeNull();
    expect(view.container.querySelector('[data-sidebar-row*="p-002"]')?.getAttribute("aria-current")).toBe("page");
  });

  it("keeps below-threshold lists and collapsed 500-thread settled folds non-virtualized so existing paging stays intact", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    for (let i = 0; i < 500; i++) {
      const id = `t-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Thread ${i}`, i);
    }

    // Collapsed Threads fold has 0 expanded rows -> non-virtualized.
    const view = renderList({ cards, foldOpen: false });
    const collapsedRoot = view.container.querySelector('[data-goat2-thread-list]');
    expect(collapsedRoot?.getAttribute("data-goat2-thread-list-virtualized")).toBeNull();
    expect(view.container.querySelector('[data-testid="sidebar-settled-header"]')?.textContent).toContain("500");

    // Expanding Threads fold switches smoothly to LegendList virtualization with bounded DOM rows.
    view.rerender({ foldOpen: true });
    const expandedRoot = view.container.querySelector('[data-goat2-thread-list]');
    expect(expandedRoot?.getAttribute("data-goat2-thread-list-virtualized")).toBe("true");
    const mountedCards = view.container.querySelectorAll('[data-testid="sidebar-row-card"]');
    expect(mountedCards.length).toBeGreaterThan(0);
    expect(mountedCards.length).toBeLessThan(80);
    expect(visibleSidebarThreadIds(document)).toHaveLength(500);
  });

  it("preserves context menu actions, child-state Priority lifting, and ArrowDown/ArrowUp keyboard navigation in virtualized mode", async () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    // Owner thread idle, lifted into Priority by delegated child awaiting approval.
    cards["owner-0"] = makeCard("owner-0", "Parent orchestrator", 0);
    cards["child-0"] = makeCard("child-0", "Delegated worker", 1, {
      parent: { threadId: "owner-0", mode: "async" } as Goat2SidebarCard["parent"],
      status: "waiting",
      needsYou: { kind: "approval", summary: "Run deploy script" } as Goat2SidebarCard["needsYou"],
    });
    for (let i = 0; i < SIDEBAR_VIRTUALIZE_THRESHOLD + 50; i++) {
      const id = `bulk-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Bulk thread ${i}`, 10 + i, { status: "running" });
    }

    const pinnedCalls: string[] = [];
    const view = renderList({
      cards,
      foldOpen: true,
      onPin: (threadId) => pinnedCalls.push(threadId),
    });

    // Delegated child's approval lifts owner-0 into Priority at the very top with its Approval badge.
    const logicalIds = visibleSidebarThreadIds(document);
    expect(logicalIds[0]).toBe("owner-0");
    const ownerRow = view.container.querySelector<HTMLElement>('[data-sidebar-row*="owner-0"]');
    expect(ownerRow).not.toBeNull();
    expect(ownerRow!.textContent).toContain("Approval");

    // Keyboard ArrowDown moves focus from owner-0 to bulk-000, ArrowUp moves back to owner-0.
    act(() => {
      ownerRow!.focus();
      ownerRow!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement?.getAttribute("data-sidebar-row")).toContain("bulk-000");

    act(() => {
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement?.getAttribute("data-sidebar-row")).toContain("owner-0");

    // Context menu on a virtualized row opens and executes Pin thread.
    await act(async () => {
      ownerRow!.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 30 }),
      );
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    const pinBtn = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')).find(
      (btn) => btn.textContent?.includes("Pin thread"),
    );
    expect(pinBtn).toBeDefined();
    await act(async () => {
      pinBtn!.click();
    });
    expect(pinnedCalls).toEqual(["owner-0"]);
  });

  it("preserves Pinned ordering and Snoozed wake badges when 250+ pinned/snoozed threads are virtualized", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    // 220 Pinned threads with explicit pinOrderKey ordering (reverse of updatedAt to prove pinOrderKey wins).
    for (let i = 0; i < 220; i++) {
      const id = `pin-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Pinned ${i}`, 220 - i, {
        pinnedAt: "2026-11-30T11:00:00.000Z",
        pinOrderKey: `a${String(i).padStart(3, "0")}`,
      });
    }
    // 5 future Snoozed threads (soonest wake first).
    const futureBaseMs = Date.now() + 2 * 3_600_000;
    for (let i = 0; i < 5; i++) {
      const id = `snz-${i}`;
      cards[id] = makeCard(id, `Snoozed ${i}`, 300 + i, {
        snoozedUntil: new Date(futureBaseMs + i * 3_600_000).toISOString(),
        snoozedAt: new Date(Date.now() - 60_000).toISOString(),
      });
    }

    const view = renderList({ cards, foldOpen: false, snoozedOpen: true });
    expect(view.container.querySelector('[data-goat2-thread-list]')?.getAttribute("data-goat2-thread-list-virtualized")).toBe("true");
    expect(view.container.querySelector('[data-testid="sidebar-pinned-header"]')?.textContent).toContain("Pinned");

    const mountedCards = view.container.querySelectorAll('[data-testid="sidebar-row-card"]');
    expect(mountedCards.length).toBeGreaterThan(0);
    expect(mountedCards.length).toBeLessThan(80);

    // Mounted pinned rows carry sortable data-thread-item attributes and follow pinOrderKey order.
    const logicalIds = visibleSidebarThreadIds(document);
    expect(logicalIds).toHaveLength(225);
    expect(logicalIds.slice(0, 5)).toEqual(["pin-000", "pin-001", "pin-002", "pin-003", "pin-004"]);
    expect(logicalIds.slice(220, 225)).toEqual(["snz-0", "snz-1", "snz-2", "snz-3", "snz-4"]);
    expect(view.container.querySelector('[data-thread-item*="pin-000"]')).not.toBeNull();
  });

  it("renders folded Snoozed · N bottom row and wake badges when 250 snoozed threads are virtualized", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    const futureBaseMs = Date.now() + 2 * 3_600_000;
    for (let i = 0; i < 250; i++) {
      const id = `snz-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Snoozed ${i}`, i, {
        snoozedUntil: new Date(futureBaseMs + i * 60_000).toISOString(),
        snoozedAt: new Date(Date.now() - 60_000).toISOString(),
      });
    }
    const view = renderList({ cards, foldOpen: false, snoozedOpen: true });
    expect(view.container.querySelector('[data-goat2-thread-list]')?.getAttribute("data-goat2-thread-list-virtualized")).toBe("true");
    const snoozedHeader = view.container.querySelector('[data-testid="sidebar-snoozed-header"]');
    expect(snoozedHeader?.textContent?.trim()).toBe("Snoozed · 250");
    const mountedCards = view.container.querySelectorAll('[data-testid="sidebar-row-card"]');
    expect(mountedCards.length).toBeGreaterThan(0);
    expect(mountedCards.length).toBeLessThan(80);
    // First mounted snoozed row shows a relative wake badge (e.g. "2h").
    const firstSnoozed = view.container.querySelector('[data-sidebar-row*="snz-000"]');
    expect(firstSnoozed?.textContent).toMatch(/\d+[hm]/);
  });

  it("folds snoozed threads into a single bottom row 'Snoozed · N' inside Threads, uses Mark done / Reopen copy, and enables Mark unread", async () => {
    const futureBaseMs = Date.now() + 3_600_000;
    const cards: Record<string, Goat2SidebarCard> = {
      "pri-1": makeCard("pri-1", "Active task", 0, { status: "running" }),
      "set-1": makeCard("set-1", "Done thread", 1, { settledOverride: "settled" }),
      "snz-1": makeCard("snz-1", "Snoozed one", 2, {
        snoozedUntil: new Date(futureBaseMs).toISOString(),
        snoozedAt: new Date(Date.now() - 60_000).toISOString(),
      }),
      "snz-2": makeCard("snz-2", "Snoozed two", 3, {
        snoozedUntil: new Date(futureBaseMs + 60_000).toISOString(),
        snoozedAt: new Date(Date.now() - 60_000).toISOString(),
      }),
    };
    const snoozedToggles: boolean[] = [];
    const markedUnread: string[] = [];
    const view = renderList({
      cards,
      foldOpen: true,
      snoozedOpen: false,
      onSnoozedOpenChange: (open) => snoozedToggles.push(open),
      onMarkUnread: (threadId) => markedUnread.push(threadId),
    });

    // Snoozed · 2 sits at the bottom after Threads and its settled row, and localizes in Korean.
    const settledHeader = view.container.querySelector('[data-testid="sidebar-settled-header"]')!;
    const snoozedHeader = view.container.querySelector('[data-testid="sidebar-snoozed-header"]')!;
    expect(snoozedHeader.textContent?.trim()).toBe("Snoozed · 2");
    act(() => setWebLocaleForTest("ko"));
    expect(snoozedHeader.textContent?.trim()).toBe("다시 알림 · 2");
    act(() => setWebLocaleForTest("en"));
    expect(snoozedHeader.textContent?.trim()).toBe("Snoozed · 2");
    expect(Boolean(settledHeader.compareDocumentPosition(snoozedHeader) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(view.container.querySelector('[data-sidebar-row*="snz-1"]')).toBeNull();

    // Clicking "Snoozed · 2" toggles snoozedOpen and reveals snoozed rows when expanded.
    const toggleBtn = view.container.querySelector<HTMLButtonElement>('[data-testid="sidebar-snoozed-shelf-toggle"]')!;
    act(() => toggleBtn.click());
    expect(snoozedToggles).toEqual([true]);
    view.rerender({ snoozedOpen: true });
    expect(view.container.querySelector('[data-sidebar-row*="snz-1"]')).not.toBeNull();
    expect(view.container.querySelector('[data-sidebar-row*="snz-2"]')).not.toBeNull();

    // Row hover buttons use "Mark done" and "Reopen" copy.
    expect(view.container.querySelector('button[aria-label="Mark done"]')).not.toBeNull();
    expect(view.container.querySelector('button[aria-label="Reopen"]')).not.toBeNull();
    expect(view.container.querySelector('button[aria-label="Settle thread"]')).toBeNull();
    expect(view.container.querySelector('button[aria-label="Un-settle thread"]')).toBeNull();

    // Context menu on an idle row offers live "Mark unread" and calls onMarkUnread.
    const settledRow = view.container.querySelector<HTMLElement>('[data-sidebar-row*="set-1"]')!;
    await act(async () => {
      settledRow.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 20, clientY: 20 }),
      );
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    // Mark unread sits in the row menu's More submenu (owner 2026-12-11).
    await act(async () => openMoreSubmenu());
    const markUnreadBtn = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')).find(
      (btn) => btn.textContent?.includes("Mark unread"),
    );
    expect(markUnreadBtn).toBeDefined();
    expect(markUnreadBtn?.disabled).toBe(false);
    await act(async () => {
      markUnreadBtn!.click();
    });
    expect(markedUnread).toEqual(["set-1"]);
  });

  it("ignores defaultPrevented ArrowDown events and retries active-thread scroll when a late-arriving card enters the list", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    for (let i = 0; i < 250; i++) {
      const id = `t-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Thread ${i}`, i, { status: "running" });
    }
    const view = renderList({ cards, activeThreadId: "late-arrival", foldOpen: true });

    // A defaultPrevented ArrowDown event (e.g. handled by an open child menu trigger) must not move focus.
    const firstRow = view.container.querySelector<HTMLElement>('[data-sidebar-row*="t-000"]');
    expect(firstRow).not.toBeNull();
    act(() => {
      firstRow!.focus();
      const ev = new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true });
      ev.preventDefault();
      firstRow!.dispatchEvent(ev);
    });
    expect(document.activeElement).toBe(firstRow);

    // Late-arriving active card enters the list later and becomes selected in logical order.
    const nextCards = {
      ...cards,
      "late-arrival": makeCard("late-arrival", "Late arrival", -1, { status: "running" }),
    };
    view.rerender({ cards: nextCards, activeThreadId: "late-arrival" });
    expect(visibleSidebarThreadIds(document)[0]).toBe("late-arrival");
    const lateRow = view.container.querySelector<HTMLElement>('[data-sidebar-row*="late-arrival"]');
    expect(lateRow?.getAttribute("aria-current")).toBe("page");
  });

  it("virtualizes 500+ inline search results with bounded DOM option count and working selection", async () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    for (let i = 0; i < 500; i++) {
      const id = `match-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Deploy pipeline ${i}`, i);
    }
    installPalettePort({
      browse: async () => ({ error: { message: "unused" } }),
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => cards as unknown as Record<string, ThreadCard>,
      openThread: () => {},
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      connected: true,
      bots: [],
      searcher: async () => ({ matches: [] }),
    });

    const opened: string[] = [];
    const view = renderList(
      { cards, foldOpen: false, onOpenThread: (id) => opened.push(id) },
      { includeHeader: true },
    );

    const input = view.container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]');
    expect(input).not.toBeNull();
    const valueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      valueSetter?.call(input!, "deploy");
      input!.dispatchEvent(new Event("input", { bubbles: true }));
    });

    // A programmatic query can arrive before focus has preloaded the search view.
    await act(async () => { await vi.dynamicImportSettled(); });
    const searchList = view.container.querySelector("#sidebar-thread-search-results");
    expect(searchList).not.toBeNull();
    expect(searchList!.getAttribute("data-goat2-search-virtualized")).toBe("true");
    const mountedOptions = searchList!.querySelectorAll('[role="option"]');
    expect(mountedOptions.length).toBeGreaterThan(0);
    expect(mountedOptions.length).toBeLessThan(80);

    // ArrowDown + Enter selects the second search result cleanly.
    await act(async () => {
      input!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
      input!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(opened).toEqual(["match-001"]);
  });

  it("mounts SidebarThreadUndoNotice once on the first bottom shelf in non-virtualized mode and executes Undo", async () => {
    const onUndo = vi.fn();
    const baseCards: Record<string, Goat2SidebarCard> = {
      "t-1": makeCard("t-1", "Active thread", 0, { status: "running" }),
      "t-2": makeCard("t-2", "Settled thread", 1),
    };
    const view = renderList({ cards: baseCards, foldOpen: true });

    act(() => {
      pushSidebarUndo({
        kind: "archive",
        summary: "Archived Fix parser",
        onUndo,
        ttlMs: 0,
      });
    });

    // Without Snoozed rows, Threads shelf hosts the single undo notice.
    const notices = view.container.querySelectorAll('[data-sidebar-undo-notice="archive"]');
    expect(notices).toHaveLength(1);
    expect(view.container.querySelector('[data-testid="sidebar-settled-header"] [data-sidebar-undo-notice="archive"]')).not.toBeNull();

    // A Snoozed row sits below Threads (S25 folded row), so the Threads shelf keeps hosting the single notice.
    const snoozedCards: Record<string, Goat2SidebarCard> = {
      ...baseCards,
      "snz-1": makeCard("snz-1", "Snoozed thread", 2, {
        snoozedUntil: new Date(Date.now() + 3_600_000).toISOString(),
        snoozedAt: new Date(Date.now() - 60_000).toISOString(),
      }),
    };
    view.rerender({ cards: snoozedCards });
    expect(view.container.querySelectorAll('[data-sidebar-undo-notice="archive"]')).toHaveLength(1);
    expect(view.container.querySelector('[data-testid="sidebar-settled-header"] [data-sidebar-undo-notice="archive"]')).not.toBeNull();

    const undoBtn = Array.from(view.container.querySelectorAll<HTMLButtonElement>("button")).find(
      (btn) => btn.textContent === "Undo",
    );
    expect(undoBtn).toBeDefined();
    await act(async () => {
      undoBtn!.click();
    });
    expect(onUndo).toHaveBeenCalledTimes(1);
    expect(view.container.querySelector("[data-sidebar-undo-notice]")).toBeNull();
  });

  it("mounts SidebarThreadUndoNotice once in virtualized mode even when shelf headers are scrolled off-screen, and in Projects view", async () => {
    const onUndo = vi.fn();
    const cards: Record<string, Goat2SidebarCard> = {};
    for (let i = 0; i < SIDEBAR_VIRTUALIZE_THRESHOLD + 50; i++) {
      const id = `p-${String(i).padStart(3, "0")}`;
      cards[id] = makeCard(id, `Priority ${i}`, i, { status: "running" });
    }
    const view = renderList({ cards, foldOpen: true });
    expect(view.container.querySelector('[data-goat2-thread-list]')?.getAttribute("data-goat2-thread-list-virtualized")).toBe("true");
    // Shelf header is virtualized off-screen beyond the 250 Priority rows, yet the undo notice still mounts once.
    expect(view.container.querySelector('[data-testid="sidebar-settled-header"]')).toBeNull();

    act(() => {
      pushSidebarUndo({
        kind: "archive",
        summary: "Archived Priority 0",
        onUndo,
        ttlMs: 0,
      });
    });

    const virtualNotices = view.container.querySelectorAll('[data-sidebar-undo-notice="archive"]');
    expect(virtualNotices).toHaveLength(1);
    expect(virtualNotices[0]?.textContent).toContain("Archived Priority 0");

    // Switching to Projects view still keeps exactly one undo notice mounted.
    view.rerender({ sidebarView: "projects" });
    expect(view.container.querySelectorAll('[data-sidebar-undo-notice="archive"]')).toHaveLength(1);

    const undoBtn = Array.from(view.container.querySelectorAll<HTMLButtonElement>("button")).find(
      (btn) => btn.textContent === "Undo",
    );
    await act(async () => {
      undoBtn!.click();
    });
    expect(onUndo).toHaveBeenCalledTimes(1);
    expect(view.container.querySelector("[data-sidebar-undo-notice]")).toBeNull();
  });
});

describe("remote rows (owner remote parity sweep, 2026-12-04)", () => {
  it("a remote row's Mark done never settles the local thread with the same id; it says why", () => {
    const machine = { nodeId: "mbp-hub", name: "jun's MacBook Pro" };
    const local = makeCard("same-id", "Local thread", 0, { settledOverride: "active" });
    const remote = makeCard("same-id", "Remote thread", 1, { settledOverride: "active", machine } as Partial<Goat2SidebarCard>);
    const settled: string[] = [];
    const view = renderList({ cards: { "same-id": local, [threadKey("same-id", machine)]: remote }, foldOpen: true, onSettle: (id) => { settled.push(id); } });
    const rows = [...view.container.querySelectorAll<HTMLElement>("[data-sidebar-row]")];
    const remoteRow = rows.find((row) => row.textContent?.includes("Remote thread"));
    const localRow = rows.find((row) => row.textContent?.includes("Local thread"));
    expect(remoteRow).toBeDefined();
    act(() => remoteRow?.querySelector<HTMLButtonElement>('button[aria-label="Mark done"]')?.click());
    expect(settled).toEqual([]);
    act(() => localRow?.querySelector<HTMLButtonElement>('button[aria-label="Mark done"]')?.click());
    expect(settled).toEqual(["same-id"]);
  });

  it("a remote row's menu runs Pin, Mark done, Archive and Rename on its machine when the host forwards them (owner 2026-12-05)", async () => {
    vi.spyOn(HostClient.prototype, "remoteThreadCommands").mockReturnValue(true);
    const machine = { nodeId: "studio-node", name: "mac-studio" };
    const remote = makeCard("remote-1", "Remote thread", 0, { settledOverride: "active", machine } as Partial<Goat2SidebarCard>);
    const key = threadKey("remote-1", machine);
    const calls: string[] = [];
    const toasts: string[] = [];
    vi.spyOn(toastManager, "add").mockImplementation((toast) => { toasts.push(String((toast as { title?: unknown }).title)); return "t"; });
    const view = renderList({
      cards: { [key]: remote },
      foldOpen: true,
      onPin: (id) => calls.push("pin " + id),
      onSettle: (id) => calls.push("settle " + id),
      onRename: (id, title) => calls.push("rename " + id + " " + title),
      onArchive: (id) => calls.push("archive " + id),
    });
    const row = () => [...view.container.querySelectorAll<HTMLElement>("[data-sidebar-row]")].find((r) => r.textContent?.includes("Remote thread"))!;
    const pick = async (label: string) => {
      await act(async () => {
        row().dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 20, clientY: 20 }));
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      });
      const button = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) => b.textContent?.trim().startsWith(label));
      expect(button, label).toBeDefined();
      // What the person sees: the action is live, without the old "isn't available yet" note.
      expect(button!.disabled || button!.getAttribute("aria-disabled") === "true", label).toBe(false);
      expect(button!.textContent, label).not.toContain("isn't available yet");
      await act(async () => { button!.click(); });
    };
    await pick("Pin thread");
    await pick("Mark done");
    await pick("Archive thread");
    await pick("Rename");
    const input = view.container.querySelector<HTMLInputElement>('input[aria-label="Thread title"]');
    expect(input, "the inline title editor opens on the remote row").not.toBeNull();
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Renamed on studio");
      input!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => { input!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); });
    expect(calls).toEqual(["pin " + key, "settle " + key, "archive " + key, "rename " + key + " Renamed on studio"]);
    expect(toasts.filter((t) => t.includes("isn't available"))).toEqual([]);
  });

  it("a remote row's Fork thread forks it on its machine and opens the fork from there (owner 2026-12-05)", async () => {
    // A host that forwards fork_thread to the thread's machine (host_status remoteSideChatFork).
    class ScriptedTransport {
      state = "open" as const;
      sent: Array<Record<string, unknown>> = [];
      private cbs = new Set<(frame: unknown) => void>();
      send(frame: unknown) { this.sent.push(frame as Record<string, unknown>); }
      onFrame(cb: (frame: unknown) => void) { this.cbs.add(cb); return () => { this.cbs.delete(cb); }; }
      onState() { return () => {}; }
      emit(frame: unknown) { for (const cb of this.cbs) cb(frame); }
      close() {}
    }
    const transport = new ScriptedTransport();
    const client = new HostClient(transport as never, { outbox: memoryStorage(), cache: null, demo: null });
    const machine = { nodeId: "studio-node", name: "mac-studio" };
    const remote = makeCard("remote-1", "Remote thread", 0, { machine, workspace: { branch: "main", worktreePath: null, preparation: null } } as Partial<Goat2SidebarCard>);
    const key = threadKey("remote-1", machine);
    const opened: string[] = [];
    const view = renderList({ cards: { [key]: remote }, foldOpen: true, onOpenThread: (id) => opened.push(id) }, { client });
    const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status");
    expect(statusSub).toBeDefined();
    act(() => transport.emit({ type: "host_status", subId: statusSub!.subId, remoteThreadCommands: true, remoteSideChatFork: true }));
    const row = [...view.container.querySelectorAll<HTMLElement>("[data-sidebar-row]")].find((r) => r.textContent?.includes("Remote thread"))!;
    await act(async () => {
      row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 20, clientY: 20 }));
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    const items = () => [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
    // What the person sees: Fork is live, without "Fork thread on mac-studio isn't available yet".
    expect(document.body.textContent).not.toContain("Fork thread on mac-studio isn't available yet");
    const fork = items().find((b) => b.textContent?.trim().startsWith("Fork thread"));
    expect(fork).toBeDefined();
    expect(fork!.textContent).not.toContain("isn't available");
    expect(fork!.disabled || fork!.getAttribute("aria-disabled") === "true").toBe(false);
    await act(async () => { fork!.click(); await new Promise<void>((resolve) => requestAnimationFrame(() => resolve())); });
    // Fork thread is a submenu in v1 (current / new worktree) when the thread can fork into a worktree.
    const current = items().find((b) => /^Fork( thread)?( in same worktree)?$|^Current/.test(b.textContent?.trim() ?? "") && b !== fork);
    if (current) await act(async () => { current.click(); });
    const sent = transport.sent.find((f) => f.type === "fork_thread") as { reqId: string; threadId: string; machine?: { nodeId: string } } | undefined;
    expect(sent, "fork_thread sent").toBeDefined();
    expect(sent!.threadId).toBe("remote-1");
    expect(sent!.machine?.nodeId).toBe("studio-node");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: sent!.reqId, ok: true, value: { threadId: "fork-9" } });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(opened).toEqual([threadKey("fork-9", machine)]);
    client.close();
  });

  it("a remote row's New chat on <branch> opens the new-thread draft on that machine, project and branch (S3)", async () => {
    const machine = { nodeId: "studio-node", name: "mac-studio" };
    const remote = makeCard("remote-b", "Remote branch thread", 0, { machine, projectId: "proj-r", workspace: { branch: "feature/remote", worktreePath: null, preparation: null } } as Partial<Goat2SidebarCard>);
    const view = renderList({ cards: { [threadKey("remote-b", machine)]: remote }, foldOpen: true });
    const row = [...view.container.querySelectorAll<HTMLElement>("[data-sidebar-row]")].find((r) => r.textContent?.includes("Remote branch thread"))!;
    await act(async () => {
      row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 20, clientY: 20 }));
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    // In the row menu's More submenu, worded "New chat on <branch>" (owner 2026-12-11).
    await act(async () => openMoreSubmenu());
    const item = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) => b.textContent?.trim().startsWith("New chat on feature/remote"));
    expect(item).toBeDefined();
    expect(item!.disabled || item!.getAttribute("aria-disabled") === "true").toBe(false);
    expect(item!.textContent).not.toContain("isn't available");
    await act(async () => { item!.click(); });
    const draft = readNewThreadDraft();
    expect(draft.machine?.nodeId).toBe("studio-node");
    expect(draft.projectId).toBe("proj-r");
    expect(draft.workspace.branch).toBe("feature/remote");
    __resetNewThreadDraftForTests();
  });
});

it("shows the unloaded shelf count, retries the same cursor and keeps less and collapse local", async () => {
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const records = (count: number) => Object.fromEntries(Array.from({ length: count }, (_, index) => {
    const id = "entry-" + index;
    return [id, makeCard(id, "Entry " + index, index, { projectId: "alpha" })];
  }));
  const page = { projectId: "alpha", before: "ten", remaining: 990, totalCount: 1000 };
  const requests: ProjectCardRequest[] = [];
  const first = Promise.withResolvers<never>();
  const pager = new ProjectCardPager(async (request) => {
    requests.push(request);
    if (requests.length === 1) return first.promise;
    return { cards: [], pages: [{ ...page, before: "thirty", remaining: 970 }] };
  }, () => {});
  Object.defineProperty(client, "projectPages", { value: pager });
  pager.replace([page]);
  const { container, rerender } = renderList({ cards: records(10), sidebarView: "activity" }, { client });
  const more = () => container.querySelector<HTMLButtonElement>('[data-sidebar-row="settled:more"]')!;
  const less = () => container.querySelector<HTMLButtonElement>('[data-sidebar-row="settled:less"]')!;
  const rows = () => container.querySelectorAll('[data-sidebar-row*="entry-"]').length;
  expect(container.querySelector('[data-testid="sidebar-settled-header"]')?.textContent).toContain("1000");
  expect(more().textContent).toContain("990 left");
  act(() => more().click());
  expect(more().disabled).toBe(true);
  await act(async () => { first.reject(new Error("temporarily unavailable")); });
  expect(more().textContent).toContain("Retry");
  expect(requests).toHaveLength(1);
  await act(async () => more().click());
  expect(requests).toEqual(Array(2).fill({ kind: "next", before: "ten", projectId: "alpha", sort: "updated_at" }));
  rerender({ cards: records(30), projects: [] });
  expect(rows()).toBe(30);
  expect(more().textContent).toContain("970 left");
  act(() => less().click());
  expect(rows()).toBe(10);
  act(() => more().click());
  expect(rows()).toBe(30);
  rerender({ cards: records(30), foldOpen: false });
  rerender({ cards: records(30), foldOpen: true });
  expect(rows()).toBe(10);
  expect(requests).toHaveLength(2);
});

it("hydrates a deep title hit without changing the open project window or its cursor", async () => {
  vi.useFakeTimers();
  try {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const cards = Object.fromEntries(Array.from({ length: 30 }, (_, i) =>
      ["entry-" + i, makeCard("entry-" + i, "Entry " + i, i, { projectId: "alpha" })]));
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request) => {
      requests.push(request);
      return { cards: [makeCard("deep", "찾기", 999, { projectId: "alpha" }) as ThreadCard], pages: [] };
    }, (received) => {
      for (const card of received) cards[card.id] = card;
    });
    Object.defineProperty(client, "projectPages", { value: pager });
    pager.replace([{ projectId: "alpha", before: "thirty", remaining: 970, totalCount: 1000 }]);
    const view = renderList({ cards: { ...cards }, sidebarView: "projects" }, { client, includeHeader: true });
    const input = view.container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;
    act(() => view.container.querySelector<HTMLButtonElement>("[data-project-show-more]")!.click());
    const type = (query: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    await act(async () => {
      type("찾기");
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS); });
    expect(requests).toEqual([{ kind: "search", query: "찾기" }]);
    view.rerender({ cards: { ...cards }, projects: [] });
    expect(view.container.querySelector('[role="option"]')?.textContent).toContain("찾기");
    act(() => type(""));
    expect(view.container.querySelectorAll("[data-project-group] [data-sidebar-row]")).toHaveLength(30);
    expect(view.container.querySelector("[data-project-show-more]")?.textContent).toContain("970 left");
    expect(pager.getSnapshot()[0]).toMatchObject({ before: "thirty", remaining: 970 });
    expect(requests).toHaveLength(1);
  } finally {
    vi.useRealTimers();
  }
});

it("continues a short title query without growing the project window", async () => {
  vi.useFakeTimers();
  try {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const load = vi.fn<ConstructorParameters<typeof ProjectCardPager>[0]>()
      .mockResolvedValueOnce({ cards: [], pages: [{ projectId: null, before: "xy20", remaining: 1, totalCount: 21 }] })
      .mockResolvedValueOnce({ cards: [], pages: [] });
    const pager = new ProjectCardPager(load, () => {});
    Object.defineProperty(client, "projectPages", { value: pager });
    pager.replace([{ projectId: "alpha", before: "ten", remaining: 990, totalCount: 1000 }]);
    const view = renderList({ cards: { xy: makeCard("xy", "xy", 1, { projectId: "alpha" }) }, sidebarView: "projects" }, { client, includeHeader: true });
    const input = view.container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "xy");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS); });
    const more = Array.from(view.container.querySelectorAll("button")).find(b => b.textContent === "Show 1 more");
    expect(more).toBeTruthy();
    await act(async () => more!.click());
    expect(load).toHaveBeenLastCalledWith({ kind: "search", query: "xy", before: "xy20" });
    expect(view.container.textContent).not.toContain("Show 1 more");
    expect(pager.getSnapshot()[0]?.before).toBe("ten");
  } finally {
    vi.useRealTimers();
  }
});

it("counts the launched threads the host holds back and pages them with a children read", async () => {
  resetLaunchGroupSession();
  resetLaunchGroupShowMore();
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const cards: Record<string, Goat2SidebarCard> = { launcher: makeCard("launcher", "Launcher", 0) };
  const launchedBy = { kind: "launch", threadId: "launcher", environmentId: null, environmentLabel: null, threadTitle: "Launcher", via: "thread_launch" };
  for (let i = 0; i < 10; i++) cards["launched-" + i] = makeCard("launched-" + i, "Launched " + i, i + 1, { launchedBy } as Partial<Goat2SidebarCard>);
  const requests: ProjectCardRequest[] = [];
  const pager = new ProjectCardPager(async (request) => (requests.push(request), { cards: [], pages: [{ projectId: null, parentThreadId: "launcher", before: "c2", remaining: 1309, totalCount: 1344 }] }), () => {});
  Object.defineProperty(client, "projectPages", { value: pager });
  pager.replace([{ projectId: null, parentThreadId: "launcher", before: "c1", remaining: 1334, totalCount: 1344 }]);
  const { container } = renderList({ cards, sidebarView: "activity" }, { client });
  const toggle = container.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
  expect(toggle.textContent).toContain("1344");
  // Earlier cases may leave this launcher open in the persisted sidebar state.
  if (toggle.getAttribute("aria-expanded") !== "true") act(() => toggle.click());
  const more = container.querySelector<HTMLButtonElement>('[data-launch-more="goat2-local:launcher"]')!;
  expect(more.textContent).toContain("50");
  await act(async () => more.click());
  expect(requests).toEqual([{ kind: "children", parentThreadId: "launcher", before: "c1" }]);
  expect(pager.launchPage("launcher")?.remaining).toBe(1309);
});

it("reads titles from the host when only launched threads are held back", async () => {
  vi.useFakeTimers();
  try {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const load = vi.fn<ConstructorParameters<typeof ProjectCardPager>[0]>().mockResolvedValue({ cards: [], pages: [] });
    const pager = new ProjectCardPager(load, () => {});
    Object.defineProperty(client, "projectPages", { value: pager });
    pager.replace([{ projectId: null, parentThreadId: "launcher", before: "c1", remaining: 1334, totalCount: 1344 }]);
    const view = renderList({ cards: { xy: makeCard("xy", "xy", 1, { projectId: "alpha" }) }, sidebarView: "projects" }, { client, includeHeader: true });
    const input = view.container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;
    await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "xy"); input.dispatchEvent(new Event("input", { bubbles: true })); });
    await act(async () => { await vi.advanceTimersByTimeAsync(DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS); });
    expect(load).toHaveBeenCalledWith({ kind: "search", query: "xy" });
  } finally {
    vi.useRealTimers();
  }
});
