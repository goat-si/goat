// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
import type { ClientFrame, HostFrame, Project as WireProject, ThreadCard } from "@goat2/contracts-rs";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport, type ConnectionState, type Transport } from "../host/transport.ts";
import { ThreadMode } from "../threads/ThreadMode.tsx";
import { DEFAULT_UI, UiStore } from "../ui-state/uiState.ts";
import { dismissContextMenu } from "../contextMenuFallback.ts";
import { setGoat2Navigator, type NavigateOptions } from "../npm-shims/tanstack-react-router";
import { V1I18n } from "../i18n.tsx";
import { makeCard as projectCard } from "./testing/projectViewFixtures.ts";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function projectTransport(projects: WireProject[]) {
  const sent: ClientFrame[] = [];
  const frames = new Set<(f: HostFrame) => void>();
  const states = new Set<(s: ConnectionState) => void>();
  function emit(frame: HostFrame) {
    for (const cb of frames) cb(frame);
  }
  const transport: Transport = {
    state: "open",
    send(frame) {
      sent.push(frame);
      if (frame.type === "subscribe_projects") {
        emit({ type: "projects", subId: frame.subId, projects } as unknown as HostFrame);
      } else if ((frame as { type: string }).type === "subscribe_bots") {
        emit({ type: "bots_caught_up", subId: (frame as { subId: string }).subId } as unknown as HostFrame);
      }
    },
    onFrame(cb) {
      frames.add(cb);
      return () => { frames.delete(cb); };
    },
    onState(cb) {
      states.add(cb);
      return () => { states.delete(cb); };
    },
    close() {},
  };
  return { transport, sent, emit };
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
  const base = projectCard(id);
  return {
    ...base,
    botId: null,
    title,
    projectId,
    engine: { ...base.engine, cwd },
    engineRef: null,
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup",
    updatedAt: "2026-11-30T12:00:00.000Z",
    pinnedAt: "2026-11-30T11:00:00.000Z",
    pinOrderKey: "a0",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
  } as unknown as ThreadCard;
}

let cleanup: (() => void) | null = null;
const navigated: NavigateOptions[] = [];

// The bots and threads screens are route chunks (app/workspaceRoutes.tsx); main.tsx loads them before the first render.
// Settings is two more chunks (app/workspacePrewarm.ts loads SettingsRouteContent, which loads each page); fetch both up
// front so the Projects & Git wait below measures the render, not a cold transform on a loaded CI runner.
beforeAll(() =>
  Promise.all([
    preloadWorkspaceRoutes(),
    import("../settings/SettingsRouteContent.tsx"),
    import("../settings/ProjectsGitSettingsPage.tsx"),
  ]),
);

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

async function openProjectSettings(container: HTMLElement, threadId: string, { checkCopy = false } = {}) {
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
  // Project settings sits in the row menu's More submenu (owner 2026-12-11).
  const items = () => [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
  const more = items().find((btn) => btn.textContent?.trim() === "More");
  expect(more, "More submenu").toBeDefined();
  await act(async () => more!.click());
  const menuBtn = items().find((btn) => btn.textContent?.includes("Project settings"));
  expect(menuBtn, "Project settings menu item").toBeDefined();
  expect(menuBtn!.disabled).toBe(false);
  if (checkCopy) expect(menuBtn!.textContent).not.toContain("Comes with a later update");
  await act(async () => {
    menuBtn!.click();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function createClient(transport: Transport) {
  return new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
}

function projectClient(projects: WireProject[], card: ThreadCard) {
  const { transport, sent, emit } = projectTransport(projects);
  const client = createClient(transport);
  const cardsSub = sent.find((f) => f.type === "subscribe_cards");
  expect(cardsSub).toBeDefined();
  const subId = cardsSub!.subId;
  emit({ type: "card_changed", subId, card });
  emit({
    type: "cards_caught_up",
    subId,
    cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "cards_caught_up" }>["cursor"],
  });
  return client;
}

function mount(client: HostClient, children: ReactNode, { i18n = false } = {}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const provider = createElement(HostProvider, {
    value: { client, now: () => new Date("2026-11-30T12:10:00.000Z"), desktop: false, build: null },
    children,
  });
  act(() => root.render(i18n ? createElement(V1I18n, null, provider) : provider));
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  return container;
}

describe("W8-5b: sidebar thread menu 'project-settings' wired to live Settings › Projects", () => {
  it("opens Settings › Projects in App with the thread's projectId focused when picking 'Project settings'", async () => {
    const projects = [
      makeProject("proj-alpha", "Alpha Workspace", "/Users/dev/alpha"),
      makeProject("proj-beta", "Beta Service", "/Users/dev/beta"),
    ];
    const betaCard = makeCard("t-beta", "Fix beta auth", "proj-beta", "/Users/dev/beta");
    const client = projectClient(projects, betaCard);
    const uiStore = new UiStore(
      { mode: "threads", threadId: betaCard.id, sidebarOpen: true },
      null,
    );
    const container = mount(client, createElement(App, { ui: uiStore, scene: null }));

    await openProjectSettings(container, betaCard.id, { checkCopy: true });

    expect(uiStore.get()).toMatchObject({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: { projectId: "proj-beta" },
    });

    // Settings routes load lazily since the renderer bundle split; wait for the Projects & Git drill-down to mount.
    await vi.waitFor(() => {
      expect(container.querySelector('[data-settings-page="projects-git"]')).not.toBeNull();
    });
    const projectsPage = container.querySelector('[data-settings-page="projects-git"]');
    expect(projectsPage!.querySelector('section[aria-label="Beta Service settings"]')).not.toBeNull();
    expect(projectsPage!.querySelector('[data-settings-subpage-back="projects-git"]')).not.toBeNull();
  });

  it("handles ungrouped threads (projectId: null) gracefully in ThreadMode and dismisses overlay sidebar", async () => {
    const projects = [makeProject("proj-alpha", "Alpha Workspace", "/Users/dev/alpha")];
    const ungroupedCard = makeCard("t-ungrouped", "Quick scratch note", null, "/tmp/scratch");
    const client = projectClient(projects, ungroupedCard);
    const setUi = vi.fn();
    const onDismissOverlay = vi.fn();
    const container = mount(client, createElement(ThreadMode, {
      ui: { ...DEFAULT_UI, mode: "threads", threadId: ungroupedCard.id, sidebarOpen: true },
      setUi,
      rail: null,
      lights: null,
      stamp: null,
      toggleSidebar: () => {},
      sidebarOpen: true,
      sidebarOverlay: true,
      onDismissOverlay,
    }));

    await openProjectSettings(container, ungroupedCard.id);

    expect(setUi).toHaveBeenCalledWith({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: {},
    });
    expect(onDismissOverlay).toHaveBeenCalledOnce();
  });

  it("falls back to the v1 router navigator when ThreadSidebarList has no explicit onOpenProjectSettings prop", async () => {
    const betaCard = makeCard("t-standalone", "Standalone thread", "proj-beta", "/Users/dev/beta");
    const hostClient = createClient(new OfflineTransport());
    const noop = () => {};
    const list = createElement(ThreadSidebarList, {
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
      onMarkThreadsRead: async () => new Set<string>(),
    });
    const container = mount(hostClient, list, { i18n: true });

    await openProjectSettings(container, betaCard.id);

    expect(navigated).toEqual([
      { to: "/settings/projects", search: { projectId: "proj-beta" } },
    ]);
  });
});
