// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, Project as WireProject, ThreadCard } from "@goat2/contracts-rs";
import { App } from "../../../../App.tsx";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { OfflineTransport, type ConnectionState, type Transport } from "../../../../host/transport.ts";
import { ThreadMode } from "../../../../threads/ThreadMode.tsx";
import { DEFAULT_UI, UiStore } from "../../../../ui-state/uiState.ts";
import { dismissContextMenu } from "../../../contextMenuFallback.ts";
import { setGoat2Navigator, type NavigateOptions } from "../../npm/tanstack-react-router";
import { V1I18n } from "../i18n.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class FakeTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private projects: WireProject[];

  constructor(projects: WireProject[]) {
    this.projects = projects;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_projects") {
      this.emit({
        type: "projects",
        subId: frame.subId,
        projects: this.projects,
      } as HostFrame);
    } else if (frame.type === "subscribe_bots") {
      this.emit({
        type: "bots_caught_up",
        subId: frame.subId,
      } as HostFrame);
    }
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

  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }

  close(): void { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
  open(): void { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
}

function makeProject(id: string, title: string, workspaceRoot: string): WireProject {
  return {
    id,
    title,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-11-30T08:00:00.000Z",
    updatedAt: "2026-11-30T08:00:00.000Z",
    deletedAt: null,
    archivedAt: null,
  } as unknown as WireProject;
}

function makeCard(id: string, title: string, projectId: string | null, cwd: string): ThreadCard {
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd,
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt: "2026-11-30T12:00:00.000Z",
    pinnedAt: "2026-11-30T11:00:00.000Z",
    pinOrderKey: "a0",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
  } as ThreadCard;
}

let cleanup: (() => void) | null = null;
const navigated: NavigateOptions[] = [];

beforeEach(() => {
  navigated.length = 0;
  setGoat2Navigator((opts) => navigated.push(opts));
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
  dismissContextMenu(false);
  cleanup?.();
  cleanup = null;
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function openContextMenuOnRow(container: HTMLElement, threadId: string): Promise<HTMLButtonElement> {
  const row = container.querySelector<HTMLElement>(
    `[data-sidebar-row*="${threadId}"] [role="button"], [data-sidebar-row*="${threadId}"]`,
  );
  expect(row, `sidebar row for ${threadId}`).not.toBeNull();
  await act(async () => {
    row!.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }),
    );
    // contextMenuFallback arms pointer clicks on the next animation frame.
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  });
  const menuBtn = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')).find(
    (btn) => btn.textContent?.includes("Project settings"),
  );
  expect(menuBtn, "Project settings menu item").toBeDefined();
  return menuBtn!;
}

describe("W8-5b: sidebar thread menu 'project-settings' wired to live Settings › Projects", () => {
  it("shows a worktree thread delivered after a disconnected start", async () => {
    localStorage.clear();
    Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener() {}, removeEventListener() {} } });
    const transport = new FakeTransport([makeProject("proj-alpha", "Alpha Workspace", "/repo")]);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const ui = new UiStore({ mode: "threads", threadId: null, sidebarOpen: true }, null);
    await act(async () => {
      root.render(createElement(HostProvider, {
        value: { client, now: () => new Date("2026-11-30T12:10:00.000Z"), desktop: false, build: null },
        children: createElement(App, { ui, scene: null }),
      }));
    });
    cleanup = () => { act(() => root.unmount()); client.close(); container.remove(); };
    const start = client.startThread({ type: "start_thread", kind: "user", cwd: "/repo", workspaceStrategy: { type: "worktree", baseRef: "HEAD" } });
    await act(async () => { transport.close(); });
    expect(await start).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    await act(async () => { transport.open(); });
    const subscription = transport.sent.findLast((f) => f.type === "subscribe_cards");
    if (!subscription || subscription.type !== "subscribe_cards") throw new Error("no card subscription");
    const card = { ...makeCard("late-worktree", "Late worktree", "proj-alpha", "/repo"), workspace: { mode: "worktree", root: "/repo", worktreePath: "/repo/worktrees/late", branch: "late", preparation: "ready" } } as ThreadCard;
    await act(async () => {
      transport.emit({ type: "card_changed", subId: subscription.subId, card });
      transport.emit({ type: "cards_caught_up", subId: subscription.subId, cursor: { epoch: "e1", cardSeq: 1 } });
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    expect(client.getSnapshot().state.cards["late-worktree"]).toBeDefined();
    await vi.waitFor(() => expect(container.querySelector('[data-sidebar-row*="late-worktree"]')?.textContent).toContain("Late worktree"));
  });

  it("opens Settings › Projects in App with the thread's projectId focused when picking 'Project settings'", async () => {
    const projects = [
      makeProject("proj-alpha", "Alpha Workspace", "/Users/dev/alpha"),
      makeProject("proj-beta", "Beta Service", "/Users/dev/beta"),
    ];
    const transport = new FakeTransport(projects);
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    expect(cardsSub).toBeDefined();
    const betaCard = makeCard("t-beta", "Fix beta auth", "proj-beta", "/Users/dev/beta");
    transport.emit({ type: "card_changed", subId: (cardsSub as { subId: string }).subId, card: betaCard });
    transport.emit({
      type: "cards_caught_up",
      subId: (cardsSub as { subId: string }).subId,
      cursor: { epoch: "e1", seq: 1 },
    });

    const uiStore = new UiStore(
      { mode: "threads", threadId: betaCard.id, sidebarOpen: true },
      null,
    );
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: {
            client,
            now: () => new Date("2026-11-30T12:10:00.000Z"),
            desktop: false,
            build: null,
          },
          children: createElement(App, { ui: uiStore, scene: null }),
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
    };

    const menuBtn = await openContextMenuOnRow(container, betaCard.id);
    expect(menuBtn.disabled).toBe(false);
    expect(menuBtn.textContent).not.toContain("Comes with a later update");

    await act(async () => {
      menuBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(uiStore.get()).toMatchObject({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: { projectId: "proj-beta" },
    });

    // Settings routes load lazily since the renderer bundle split; wait for the page to mount.
    await vi.waitFor(() => {
      expect(container.querySelector('[data-settings-page="projects"]')).not.toBeNull();
    });
    const projectsPage = container.querySelector('[data-settings-page="projects"]');
    const projectSelect = projectsPage!.querySelector<HTMLSelectElement>('select[aria-label="Project"]');
    expect(projectSelect?.value).toBe("proj-beta");
    expect(projectsPage!.querySelector('section[aria-label="Beta Service settings"]')).not.toBeNull();
  });

  it("handles ungrouped threads (projectId: null) gracefully in ThreadMode and dismisses overlay sidebar", async () => {
    const projects = [makeProject("proj-alpha", "Alpha Workspace", "/Users/dev/alpha")];
    const transport = new FakeTransport(projects);
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards") as { subId: string };
    const ungroupedCard = makeCard("t-ungrouped", "Quick scratch note", null, "/tmp/scratch");
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: ungroupedCard });
    transport.emit({
      type: "cards_caught_up",
      subId: cardsSub.subId,
      cursor: { epoch: "e1", seq: 1 },
    });

    const setUi = vi.fn();
    const onDismissOverlay = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: {
            client,
            now: () => new Date("2026-11-30T12:10:00.000Z"),
            desktop: false,
            build: null,
          },
          children: createElement(ThreadMode, {
            ui: { ...DEFAULT_UI, mode: "threads", threadId: ungroupedCard.id, sidebarOpen: true },
            setUi,
            rail: null,
            lights: null,
            stamp: null,
            toggleSidebar: () => {},
            sidebarOpen: true,
            sidebarOverlay: true,
            onDismissOverlay,
          }),
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
    };

    const menuBtn = await openContextMenuOnRow(container, ungroupedCard.id);
    expect(menuBtn.disabled).toBe(false);

    await act(async () => {
      menuBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(setUi).toHaveBeenCalledWith({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: {},
    });
    expect(onDismissOverlay).toHaveBeenCalledOnce();
  });

  it("falls back to the v1 router navigator when ThreadSidebarList has no explicit onOpenProjectSettings prop", async () => {
    const betaCard = makeCard("t-standalone", "Standalone thread", "proj-beta", "/Users/dev/beta");
    const hostClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const noop = () => {};
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(HostProvider, {
            value: {
              client: hostClient,
              now: () => new Date("2026-11-30T12:10:00.000Z"),
              desktop: false,
              build: null,
            },
            children: createElement(ThreadSidebarList, {
              cards: { [betaCard.id]: betaCard },
              activeThreadId: betaCard.id,
              providers: null,
              projects: [],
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
            }),
          }),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      hostClient.close();
      container.remove();
    };

    const menuBtn = await openContextMenuOnRow(container, betaCard.id);
    expect(menuBtn.disabled).toBe(false);

    await act(async () => {
      menuBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(navigated).toEqual([
      { to: "/settings/projects", search: { projectId: "proj-beta" } },
    ]);
  });
});
