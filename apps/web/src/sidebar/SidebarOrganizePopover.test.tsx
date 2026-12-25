// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectCardRequest, Project as WireProject } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { blankCard } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { __resetClientSettingsForTests, getClientSettings, updateClientSettings } from "../hooks/useSettings.ts";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarScope, clearThreadSidebarSearch, setThreadSidebarScopeKeys, ThreadSidebarHeader } from "./ThreadSidebarHeader.tsx";
import { environmentProjectsOf, sidebarProjectGroupsOf } from "./sidebarProjects.ts";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import {
  DeferredSidebarArchivedView,
  DeferredSidebarFlatView,
  DeferredSidebarStatusView,
} from "./deferredGroupedViews.ts";
import { SidebarOrganizePanel } from "./deferredOrganizePanel.ts";
import {
  __resetSidebarOrganizeStateForTests,
  SIDEBAR_GROUP_MODE_STORAGE_KEY,
} from "./sidebarOrganizeState.ts";
import { useSidebarActivityToggle } from "../components/sidebar/SidebarViewToggles.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeAll(async () => {
  await Promise.all([
    DeferredSidebarArchivedView.preload(),
    DeferredSidebarStatusView.preload(),
    DeferredSidebarFlatView.preload(),
    SidebarOrganizePanel.preload(),
  ]);
});

let cleanup: (() => void) | null = null;

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  const base = blankCard(id, "user", `Thread ${id}`, "2026-12-01T10:00:00.000Z", {
    botId: null,
    parent: null,
    model: "gpt-6",
    cwd: "/work/alpha",
  });
  return {
    ...base,
    projectId: "proj-alpha",
    createdAt: "2026-12-01T09:00:00.000Z",
    updatedAt: "2026-12-01T10:00:00.000Z",
    ...patch,
  };
}

function makeProject(id: string, title: string, workspaceRoot: string): WireProject {
  return {
    id,
    title,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
    archivedAt: null,
    deletedAt: null,
  } as unknown as WireProject;
}

beforeEach(() => {
  window.localStorage.clear();
  __resetClientSettingsForTests();
  __resetSidebarOrganizeStateForTests();
  setWebLocaleForTest("en");
  setGoat2Navigator(() => {});
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.scrollIntoView !== "function") {
    Element.prototype.scrollIntoView = () => {};
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  clearThreadSidebarSearch();
  clearThreadSidebarScope();
  __resetSidebarOrganizeStateForTests();
  __resetClientSettingsForTests();
  window.localStorage.clear();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

class StubTransport implements Transport {
  state: ConnectionState = "closed";
  readonly sent: ClientFrame[] = [];
  /** A host that pages archived threads (archived_pages/1): what it has, and whether its next read fails. */
  archive: { cards: ThreadCard[]; fail: boolean } | null = null;
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (this.archive && frame.type === "subscribe_cards" && frame.projectPage?.kind === "archived") {
      const { subId, projectPage: request } = frame;
      queueMicrotask(() => this.answerArchived(subId, request));
      return;
    }
    if ("reqId" in frame && frame.reqId) {
      this.emit({ type: "command_result", reqId: frame.reqId, ok: true });
    }
  }

  /** Pages as crates/goat2-host-ws project_pages_archived.rs does: filtered on the host, newest first, with a cursor. */
  private answerArchived(subId: string, request: Extract<ProjectCardRequest, { kind: "archived" }>): void {
    const archive = this.archive;
    if (!archive || archive.fail) {
      this.emit({ type: "error", subId, code: "bad_frame", message: "busy" });
      return;
    }
    const scopes = request.scopes?.map((scope) => (scope.nodeId ?? "") + ":" + scope.projectId);
    const rows = archive.cards
      .filter((card) => card.title.toLowerCase().includes((request.query ?? "").toLowerCase()))
      .filter((card) => !scopes || scopes.includes((card.machine?.nodeId ?? "") + ":" + card.projectId))
      .toSorted((a, b) => (b.archivedAt ?? "").localeCompare(a.archivedAt ?? ""));
    const start = Number(request.before ?? 0);
    const end = Math.min(rows.length, start + (request.limit ?? 50));
    for (const card of rows.slice(start, end)) this.emit({ type: "card_changed", subId, card });
    this.emit({ type: "card_page", subId, pages: [{
      projectId: null, archived: true, totalCount: rows.length, remaining: rows.length - end, before: end < rows.length ? String(end) : null,
    }] });
  }

  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }

  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }

  open(): void {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }

  close(): void {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }

  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
}

async function mountSidebar(input: {
  readonly cards: ReadonlyArray<ThreadCard>;
  readonly projects?: ReadonlyArray<WireProject>;
  readonly onOpenThread?: (id: string) => void;
  /** Archived threads of a host that leaves them to pages. */
  readonly archive?: ReadonlyArray<ThreadCard>;
}) {
  const transport = new StubTransport();
  if (input.archive) transport.archive = { cards: [...input.archive], fail: false };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  if (input.archive) {
    const status = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (status?.type !== "subscribe_host_status") throw new Error("Expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: status.subId, archivedPages: true } as unknown as HostFrame);
  }
  const cardsSub = transport.sent.findLast((f) => f.type === "subscribe_cards");
  if (!cardsSub || cardsSub.type !== "subscribe_cards") {
    throw new Error("Expected subscribe_cards frame before seeding cards");
  }
  for (const card of input.cards) {
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
  }
  if (input.archive) {
    const count = input.archive.length;
    transport.emit({ type: "card_page", subId: cardsSub.subId, pages: [{ projectId: null, before: null, totalCount: count, remaining: count, archived: true }] });
  }
  transport.emit({
    type: "cards_caught_up",
    subId: cardsSub.subId,
    cursor: { epoch: "e1", cardSeq: input.cards.length },
  });
  await vi.waitFor(() => {
    expect(Object.keys(client.getSnapshot().state.cards).length).toBe(input.cards.length);
  });

  const activeCards: Record<string, ThreadCard> = {};
  for (const card of input.cards) {
    if (card.archivedAt === null) activeCards[card.id] = card;
  }

  const projects = input.projects ?? [makeProject("proj-alpha", "Alpha Repo", "/work/alpha")];
  const onOpenThread = input.onOpenThread ?? vi.fn();

  let toggleFn: (() => Promise<void>) | null = null;
  function ConnectedSidebar() {
    const toggle = useSidebarActivityToggle();
    toggleFn = toggle.toggleActivity;
    return createElement(
      "div",
      null,
      createElement(ThreadSidebarHeader, {
        projects,
        onNewThread: () => {},
        onOpenThread,
        activityActive: toggle.activityActive,
        onToggleActivity: () => {
          void toggle.toggleActivity();
        },
      } as unknown as import("react").ComponentProps<typeof ThreadSidebarHeader>),
      createElement(ThreadSidebarList, {
        cards: activeCards,
        activeThreadId: null,
        foldOpen: true,
        onFoldOpenChange: () => {},
        snoozedOpen: false,
        onSnoozedOpenChange: () => {},
        onOpenThread,
        onPin: () => {},
        onUnpin: () => {},
        onReorderPinned: async () => true,
        onRename: () => {},
        onSettle: () => {},
        onUnsettle: () => {},
        onSnooze: () => {},
        onUnsnooze: () => {},
        onSetAutoSettle: () => {},
        onArchive: () => {},
        onRegenerateTitle: () => {},
        onDelete: () => {},
        onError: () => {},
        onMarkThreadsRead: async () => new Set<string>(),
        providers: [],
        projects,
      }),
    );
  }

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
          {
            value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T16:00:00Z") },
          },
          createElement(ConnectedSidebar),
        ),
      ),
    );
  });

  cleanup = () => {
    act(() => root.unmount());
    transport.close();
    host.remove();
  };

  return { host, client, transport, cardsSubId: cardsSub.subId, onOpenThread, triggerShortcut: async () => { await toggleFn?.(); } };
}

async function openOrganizePopover(host: HTMLElement) {
  const trigger = host.querySelector<HTMLButtonElement>("[data-sidebar-organize-trigger]");
  expect(trigger).not.toBeNull();
  await act(async () => {
    trigger!.click();
    await Promise.resolve();
  });
  expect(document.body.querySelector("[data-sidebar-organize-popover]")).not.toBeNull();
}

describe("SidebarOrganizePopover + grouped views + pinned isolation", () => {
  it("switches Group By across GOAT, Project, Status, None, keeps pinned running/needs-you threads isolated, and preserves Opt+Cmd+U", async () => {
    const cards = [
      makeCard("pin-running", {
        title: "Pinned Running",
        status: "running",
        pinnedAt: "2026-12-01T08:00:00.000Z",
        pinOrderKey: "a0",
        updatedAt: "2026-12-01T15:00:00.000Z",
      }),
      makeCard("needs-1", {
        title: "Needs Approval",
        status: "needs_you",
        needsYou: { kind: "approval", summary: "Run tests" },
        updatedAt: "2026-12-01T14:00:00.000Z",
      }),
      makeCard("run-1", {
        title: "Running Task",
        status: "running",
        updatedAt: "2026-12-01T13:00:00.000Z",
      }),
      makeCard("idle-1", {
        title: "Idle Thread",
        status: "idle",
        updatedAt: "2026-12-01T12:00:00.000Z",
      }),
    ];

    const { host, triggerShortcut } = await mountSidebar({ cards });

    // Default is GOAT (activity) with no indicator dot.
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();

    // Open Organize popover -> Group By -> Project
    await openOrganizePopover(host);
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="project"]')?.click();
      await Promise.resolve();
    });

    expect(host.querySelector('[data-sidebar-view="projects"]')).not.toBeNull();
    expect(host.querySelector("[data-sidebar-organize-indicator]")).not.toBeNull();
    expect(getClientSettings().projectsSidebarEnabled).toBe(true);

    // Pinned Running MUST be in Pinned and NEVER inside the Alpha Repo project folder (even when collapsed).
    const alphaGroup = host.querySelector('[data-project-group]');
    expect(alphaGroup?.textContent).not.toContain("Pinned Running");
    expect(host.querySelector('[data-testid="sidebar-pinned-header"]')).not.toBeNull();
    expect(host.textContent).toContain("Pinned Running");

    // Sort By in Project mode shows BOTH Projects and Threads sections.
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="sort-by"]')?.click();
      await Promise.resolve();
    });
    expect(document.body.querySelector('[data-organize-project-sort="updated_at"]')).not.toBeNull();
    expect(document.body.querySelector('[data-organize-project-sort="created_at"]')).not.toBeNull();
    expect(document.body.querySelector('[data-organize-project-sort="manual"]')).not.toBeNull();
    expect(document.body.querySelector('[data-organize-thread-sort="updated_at"]')).not.toBeNull();
    expect(document.body.querySelector('[data-organize-thread-sort="created_at"]')).not.toBeNull();

    // Select Manual order for Projects and Created for Threads.
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-project-sort="manual"]')?.click();
      document.body.querySelector<HTMLButtonElement>('[data-organize-thread-sort="created_at"]')?.click();
      await Promise.resolve();
    });
    expect(getClientSettings().sidebarProjectSortOrder).toBe("manual");
    expect(getClientSettings().sidebarThreadSortOrder).toBe("created_at");

    // Switch Group By -> Status
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="status"]')?.click();
      await Promise.resolve();
    });

    expect(window.localStorage.getItem(SIDEBAR_GROUP_MODE_STORAGE_KEY)).toBe("status");
    expect(host.querySelector('[data-sidebar-view="status"]')).not.toBeNull();
    expect(host.querySelector('[data-status-group="needs-you"]')?.textContent).toContain("Needs Approval");
    expect(host.querySelector('[data-status-group="running"]')?.textContent).toContain("Running Task");
    expect(host.querySelector('[data-status-group="running"]')?.textContent).not.toContain("Pinned Running");
    expect(host.querySelector('[data-status-group="idle"]')?.textContent).toContain("Idle Thread");

    // Sort By in Status mode shows Threads section only (no Projects sort options).
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="sort-by"]')?.click();
      await Promise.resolve();
    });
    expect(document.body.querySelector('[data-organize-project-sort="manual"]')).toBeNull();
    expect(document.body.querySelector('[data-organize-thread-sort="updated_at"]')).not.toBeNull();

    // Switch Group By -> None (Flat)
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="none"]')?.click();
      await Promise.resolve();
    });
    expect(window.localStorage.getItem(SIDEBAR_GROUP_MODE_STORAGE_KEY)).toBe("none");
    expect(host.querySelector('[data-sidebar-view="none"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="sidebar-pinned-header"]')).not.toBeNull();

    // Opt+Cmd+U clears extra group mode and returns to GOAT Activity view, then toggles to Project.
    await act(async () => {
      await triggerShortcut();
    });
    expect(window.localStorage.getItem(SIDEBAR_GROUP_MODE_STORAGE_KEY)).toBeNull();
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();

    await act(async () => {
      await triggerShortcut();
    });
    expect(host.querySelector('[data-sidebar-view="projects"]')).not.toBeNull();
  });

  it("wires Archived Only inline (hiding Pinned, opening, and unarchiving real archived cards) and Advanced controls + Reset", async () => {
    const onOpenThread = vi.fn();
    const cards = [
      makeCard("active-pin", {
        title: "Active Pinned",
        pinnedAt: "2026-12-01T08:00:00.000Z",
        pinOrderKey: "a0",
      }),
      makeCard("arch-1", {
        title: "Old Archived Thread",
        archivedAt: "2026-11-30T10:00:00.000Z",
        updatedAt: "2026-11-30T10:00:00.000Z",
      }),
    ];

    const { host, client } = await mountSidebar({ cards, onOpenThread });
    const cmdSpy = vi.spyOn(client, "command");

    await openOrganizePopover(host);

    // Toggle Archived Only ON
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>("[data-organize-archived-toggle]")?.click();
      await Promise.resolve();
    });

    expect(host.querySelector('[data-sidebar-view="archived"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="sidebar-pinned-header"]')).toBeNull();
    expect(host.querySelector("[data-sidebar-organize-indicator]")).not.toBeNull();
    expect(host.querySelector('[data-archived-row="arch-1"]')?.textContent).toContain("Old Archived Thread");

    // Click archived thread opens it
    act(() => {
      host.querySelector<HTMLButtonElement>('[data-archived-open="arch-1"]')?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("arch-1");

    // Click unarchive dispatches real archive_thread { archived: false }
    await act(async () => {
      host.querySelector<HTMLButtonElement>('[data-archived-unarchive="arch-1"]')?.click();
      await Promise.resolve();
    });
    expect(cmdSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "archive_thread", threadId: "arch-1", archived: false }),
    );

    // Re-open popover -> Expand Advanced drawer -> Project grouping + Rows per project stepper + Reset
    expect(getClientSettings().sidebarThreadPreviewCount).toBe(10);
    // An existing six-row preference still steps to seven after the default changes.
    await act(async () => { await updateClientSettings({ sidebarThreadPreviewCount: 6 }); });
    if (!document.body.querySelector("[data-sidebar-organize-popover]")) {
      await openOrganizePopover(host);
    }
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="advanced"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-project-grouping="separate"]')?.click();
      document.body.querySelector<HTMLButtonElement>("[data-organize-preview-inc]")?.click();
      await Promise.resolve();
    });
    expect(getClientSettings().sidebarProjectGroupingMode).toBe("separate");
    expect(getClientSettings().sidebarThreadPreviewCount).toBe(7);

    // Update sorts to non-default, then click Reset to GOAT default
    await act(async () => {
      await updateClientSettings({
        projectsSidebarEnabled: true,
        sidebarThreadSortOrder: "created_at",
        sidebarProjectSortOrder: "manual",
      });
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>("[data-organize-reset]")?.click();
      await Promise.resolve();
    });

    expect(getClientSettings().projectsSidebarEnabled).toBe(false);
    expect(getClientSettings().sidebarThreadSortOrder).toBe("updated_at");
    expect(getClientSettings().sidebarProjectSortOrder).toBe("updated_at");
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();
  });

  it("exits Archived Only cleanly when Opt+Cmd+U (sidebar.toggleActivity) is triggered", async () => {
    const cards = [
      makeCard("active-1", { title: "Active Thread" }),
      makeCard("arch-1", { title: "Archived Thread", archivedAt: "2026-11-30T10:00:00.000Z" }),
    ];
    const { host, triggerShortcut } = await mountSidebar({ cards });

    await openOrganizePopover(host);
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>("[data-organize-archived-toggle]")?.click();
      await Promise.resolve();
    });
    expect(host.querySelector('[data-sidebar-view="archived"]')).not.toBeNull();
    // Enabling Archived Only in GOAT mode must NOT falsely flip Group By display to Project.
    expect(document.body.querySelector('[data-organize-section="group-by"]')?.textContent).toContain("GOAT");
    expect(document.body.querySelector('[data-organize-section="group-by"]')?.textContent).not.toContain("Project");

    await act(async () => {
      await triggerShortcut();
    });
    expect(host.querySelector('[data-sidebar-view="archived"]')).toBeNull();
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();
  });

  it("windows Status, None, and Archived Only views with Show more paging (>100 threads) and skips re-sorting Archived Only on non-archived updates", async () => {
    const activeBatch = Array.from({ length: 120 }, (_, i) =>
      makeCard(`idle-${String(i).padStart(3, "0")}`, {
        title: `Idle ${i}`,
        status: "idle",
        updatedAt: new Date(Date.parse("2026-12-01T10:00:00.000Z") + i * 1000).toISOString(),
      }),
    );
    const archivedBatch = Array.from({ length: 110 }, (_, i) =>
      makeCard(`arch-${String(i).padStart(3, "0")}`, {
        title: `Archived ${i}`,
        archivedAt: new Date(Date.parse("2026-11-30T10:00:00.000Z") + i * 1000).toISOString(),
        updatedAt: new Date(Date.parse("2026-11-30T10:00:00.000Z") + i * 1000).toISOString(),
      }),
    );

    const { host, transport, cardsSubId } = await mountSidebar({ cards: [...activeBatch, ...archivedBatch] });

    // 1. Status view windows idle section to 50 rows initially and pages via Show more.
    await openOrganizePopover(host);
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="status"]')?.click();
      await Promise.resolve();
    });
    expect(host.querySelector('[data-sidebar-view="status"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-status-group="idle"] [data-sidebar-row]:not([data-sidebar-row="status:idle:more"])').length).toBe(50);
    const statusMore = host.querySelector<HTMLButtonElement>('[data-sidebar-row="status:idle:more"]');
    expect(statusMore).not.toBeNull();
    act(() => statusMore?.click());
    expect(host.querySelectorAll('[data-status-group="idle"] [data-sidebar-row]:not([data-sidebar-row="status:idle:more"])').length).toBe(100);

    // 2. None (Flat) view windows to 50 rows initially and pages via Show more.
    if (!document.body.querySelector("[data-sidebar-organize-popover]")) {
      await openOrganizePopover(host);
    }
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="none"]')?.click();
      await Promise.resolve();
    });
    expect(host.querySelector('[data-sidebar-view="none"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-sidebar-view="none"] [data-sidebar-row]:not([data-sidebar-row="flat:more"])').length).toBe(50);
    const flatMore = host.querySelector<HTMLButtonElement>('[data-sidebar-row="flat:more"]');
    expect(flatMore).not.toBeNull();
    act(() => flatMore?.click());
    expect(host.querySelectorAll('[data-sidebar-view="none"] [data-sidebar-row]:not([data-sidebar-row="flat:more"])').length).toBe(100);

    // 3. Archived Only windows 110 archived threads to 50 initially, pages via Show more,
    //    and skips re-sorting when non-archived active threads stream updates.
    if (!document.body.querySelector("[data-sidebar-organize-popover]")) {
      await openOrganizePopover(host);
    }
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>("[data-organize-archived-toggle]")?.click();
      await Promise.resolve();
    });
    expect(host.querySelector('[data-sidebar-view="archived"]')).not.toBeNull();
    expect(host.querySelectorAll("[data-archived-row]").length).toBe(50);
    const archivedMore = host.querySelector<HTMLButtonElement>('[data-sidebar-row="archived:more"]');
    expect(archivedMore).not.toBeNull();
    act(() => archivedMore?.click());
    expect(host.querySelectorAll("[data-archived-row]").length).toBe(100);

    const toSortedSpy = vi.spyOn(Array.prototype, "toSorted");
    act(() => {
      transport.emit({
        type: "card_changed",
        subId: cardsSubId,
        card: makeCard("idle-000", {
          title: "Idle 0 streaming update",
          status: "running",
          updatedAt: "2026-12-01T15:59:00.000Z",
        }),
      });
    });
    expect(toSortedSpy).not.toHaveBeenCalled();
  }, 15_000);
});

describe("Archived Only on a host that pages archived threads", () => {
  const ARCHIVE = Array.from({ length: 120 }, (_, i) =>
    makeCard("arch-" + String(i).padStart(3, "0"), {
      title: i % 40 === 0 ? "Release notes " + i : "Archived " + i,
      projectId: i < 5 ? "proj-beta" : "proj-alpha",
      archivedAt: new Date(Date.parse("2026-11-30T10:00:00.000Z") + i * 1000).toISOString(),
      cardSeq: 10 + i,
    }));
  const flush = async () => { await act(async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); }); };
  const reads = (transport: StubTransport) => transport.sent.flatMap((f) =>
    f.type === "subscribe_cards" && f.projectPage?.kind === "archived" ? [f.projectPage] : []);
  const rows = (host: HTMLElement) => [...host.querySelectorAll("[data-archived-row]")].map((row) => row.getAttribute("data-archived-row"));
  const count = (host: HTMLElement) => host.querySelector('[data-sidebar-view="archived"] .tabular-nums')?.textContent;
  const more = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('[data-sidebar-row="archived:more"]');
  const openArchived = async (host: HTMLElement) => {
    await openOrganizePopover(host);
    await act(async () => { document.body.querySelector<HTMLButtonElement>("[data-organize-archived-toggle]")?.click(); });
    await flush();
  };
  /** The live card feed after the person's command, as the host sends it, until the list shows it. */
  const live = async (host: HTMLElement, transport: StubTransport, subId: string, card: ThreadCard, expected: string[]) => {
    act(() => transport.emit({ type: "card_changed", subId, card }));
    await vi.waitFor(async () => {
      await flush();
      expect(rows(host)).toEqual(expected);
    });
  };

  it("downloads no archived thread until the view opens, then pages with Show more", async () => {
    const { host, client, transport } = await mountSidebar({ cards: [makeCard("live-1")], archive: ARCHIVE });
    expect(Object.keys(client.getSnapshot().state.cards)).toEqual(["live-1"]);
    expect(reads(transport)).toEqual([]);

    await openArchived(host);
    expect(reads(transport)).toEqual([{ kind: "archived", limit: 50, sort: "archived_at" }]);
    expect(rows(host)).toHaveLength(50);
    expect(rows(host)[0]).toBe("arch-119");
    expect(count(host)).toBe("120");
    await act(async () => more(host)?.click());
    await flush();
    expect(rows(host)).toHaveLength(100);
    expect(more(host)?.textContent).toContain("20");
    await act(async () => more(host)?.click());
    await flush();
    expect(rows(host)).toHaveLength(120);
    expect(more(host)).toBeNull();
    expect(new Set(rows(host)).size).toBe(120);
    expect(reads(transport)).toHaveLength(3);
  });

  it("keeps Show more when every thread it read was unarchived", async () => {
    const { host, transport, cardsSubId } = await mountSidebar({ cards: [makeCard("live-1")], archive: ARCHIVE });
    await openArchived(host);
    act(() => {
      for (const [i, card] of ARCHIVE.slice(70).entries()) {
        transport.emit({ type: "card_changed", subId: cardsSubId, card: { ...card, archivedAt: null, cardSeq: 900_000 + i } });
      }
    });
    await vi.waitFor(async () => {
      await flush();
      expect(rows(host)).toEqual([]);
    });
    expect(host.querySelector("[data-archived-empty]")).toBeNull();
    expect(more(host)?.disabled).toBe(false);
  });

  it("offers a retry when a page fails, and keeps the rows it has", async () => {
    const { host, transport } = await mountSidebar({ cards: [makeCard("live-1")], archive: ARCHIVE });
    if (transport.archive) transport.archive.fail = true;
    await openArchived(host);
    expect(host.querySelector("[data-archived-empty]")).toBeNull();
    expect(more(host)?.textContent).toContain("Retry");
    if (transport.archive) transport.archive.fail = false;
    await act(async () => more(host)?.click());
    await flush();
    expect(rows(host)).toHaveLength(50);
    if (transport.archive) transport.archive.fail = true;
    await act(async () => more(host)?.click());
    await flush();
    expect(rows(host)).toHaveLength(50);
    expect(more(host)?.textContent).toContain("Retry");
  });

  it("moves a thread out when it is unarchived and in when it is archived", async () => {
    const { host, client, transport, cardsSubId } = await mountSidebar({ cards: [makeCard("live-1")], archive: ARCHIVE.slice(0, 3) });
    await openArchived(host);
    expect(rows(host)).toEqual(["arch-002", "arch-001", "arch-000"]);
    await act(async () => { host.querySelector<HTMLButtonElement>('[data-archived-unarchive="arch-001"]')?.click(); });
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "archive_thread", threadId: "arch-001", archived: false }));
    await live(host, transport, cardsSubId, { ...ARCHIVE[1]!, archivedAt: null, cardSeq: 900_000 }, ["arch-002", "arch-000"]);
    expect(count(host)).toBe("2");
    expect(client.getSnapshot().state.cards["arch-001"]?.archivedAt).toBeNull();
    await live(host, transport, cardsSubId, makeCard("live-1", { archivedAt: "2026-12-02T00:00:00.000Z", cardSeq: 900_001 }), ["live-1", "arch-002", "arch-000"]);
    expect(count(host)).toBe("3");
  });

  it("reads the list again after a reconnect without keeping threads the host no longer has", async () => {
    const { host, transport } = await mountSidebar({ cards: [makeCard("live-1")], archive: ARCHIVE.slice(0, 3) });
    await openArchived(host);
    await act(async () => { transport.close(); });
    expect(rows(host)).toHaveLength(3);
    transport.archive = { cards: ARCHIVE.slice(0, 2), fail: false };
    await act(async () => { transport.open(); });
    const again = transport.sent.findLast((f) => f.type === "subscribe_cards");
    if (again?.type !== "subscribe_cards") throw new Error("Expected a new cards subscription");
    expect(again).toMatchObject({ after: null, projectPage: { kind: "initial", archivedPages: true } });
    await act(async () => {
      transport.emit({ type: "card_changed", subId: again.subId, card: makeCard("live-1") });
      transport.emit({ type: "card_page", subId: again.subId, pages: [{ projectId: null, before: null, totalCount: 2, remaining: 2, archived: true }] });
      transport.emit({ type: "cards_caught_up", subId: again.subId, cursor: { epoch: "e1", cardSeq: 9 } });
    });
    await flush();
    expect(rows(host)).toEqual(["arch-001", "arch-000"]);
  });

  it("searches archived titles on the host, and Enter opens the first match", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const onOpenThread = vi.fn();
      const { host, transport } = await mountSidebar({ cards: [makeCard("live-1", { title: "Release live" })], archive: ARCHIVE, onOpenThread });
      await openArchived(host);
      const input = host.querySelector<HTMLInputElement>("input");
      if (!input) throw new Error("Expected the sidebar search field");
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "release");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => { vi.advanceTimersByTime(1000); });
      await flush();
      expect(reads(transport).at(-1)).toEqual({ kind: "archived", limit: 50, query: "release", sort: "archived_at" });
      expect(rows(host)).toEqual(["arch-080", "arch-040", "arch-000"]);
      expect(host.querySelector('[data-sidebar-view="archived"]')).not.toBeNull();
      await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
      expect(onOpenThread).toHaveBeenCalledWith("arch-080");
    } finally {
      vi.useRealTimers();
    }
  });

  it("gives the search field back to the live list when the view closes", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const onOpenThread = vi.fn();
      const { host } = await mountSidebar({ cards: [makeCard("live-1", { title: "Release live" })], archive: ARCHIVE, onOpenThread });
      await openArchived(host);
      const input = host.querySelector<HTMLInputElement>("input");
      if (!input) throw new Error("Expected the sidebar search field");
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "release");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => { vi.advanceTimersByTime(1000); });
      await flush();
      expect(rows(host)).toHaveLength(3);
      await act(async () => { host.querySelector<HTMLButtonElement>("[data-archived-exit]")?.click(); });
      await flush();
      await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
      expect(onOpenThread).toHaveBeenCalledWith("live-1");
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks only for the projects in scope", async () => {
    const projects = [makeProject("proj-alpha", "Alpha Repo", "/work/alpha"), makeProject("proj-beta", "Beta Repo", "/work/beta")];
    const { host, transport } = await mountSidebar({ cards: [makeCard("live-1")], archive: ARCHIVE, projects });
    await openArchived(host);
    const group = sidebarProjectGroupsOf(environmentProjectsOf(projects)).find((g) => g.displayName === "Beta Repo");
    if (!group) throw new Error("Expected the Beta project");
    await act(async () => { setThreadSidebarScopeKeys([group.projectKey]); });
    await flush();
    expect(reads(transport).at(-1)).toMatchObject({ scopes: [{ projectId: "proj-beta" }] });
    expect(rows(host)).toHaveLength(5);
    expect(count(host)).toBe("5");
  });
});
