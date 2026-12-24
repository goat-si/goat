// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project as WireProject, ThreadCard } from "@goat2/contracts-rs";
import { project__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";
import { closeThreadFind } from "../components/chat/threadFindStore.ts";
import { resetLaunchGroupSession } from "../components/sidebar/useLaunchGroups.ts";
import { V1I18n } from "../i18n.tsx";
import { clearPalettePortStateForTests } from "../palette/palettePort.ts";
import {
  clearThreadSidebarScope,
  clearThreadSidebarSearch,
  hydrateThreadSidebarScopeFromStorage,
  readPersistedSidebarScopeKeys,
  setThreadSidebarScopeKeys,
  SIDEBAR_PROJECT_SCOPE_STORAGE_KEY,
  ThreadSidebarHeader,
} from "./ThreadSidebarHeader.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import { environmentProjectsOf, sidebarProjectGroupsOf } from "./sidebarProjects.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function makeSidebarCard(id: string, title: string): ThreadCard {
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
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: "2026-11-30T12:00:00.000Z",
    appliedSeq: 1,
  } as unknown as ThreadCard;
}

beforeEach(() => {
  window.localStorage.clear();
  resetLaunchGroupSession();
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
  closeThreadFind();
  clearPalettePortStateForTests();
  resetLaunchGroupSession();
  window.localStorage.clear();
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("U-26: sidebar project scope persistence and approval-first launch unfold", () => {
  const makeProject = (id: string, title: string, workspaceRoot: string): WireProject => ({
    ...(project__example as unknown as WireProject),
    id,
    title,
    workspaceRoot,
  });

  const renderSidebar = (
    root: ReturnType<typeof createRoot>,
    hostClient: HostClient,
    options: {
      readonly projects: ReadonlyArray<WireProject>;
      readonly cards: Record<string, ThreadCard>;
      readonly activeThreadId?: string | null;
      readonly foldOpen?: boolean;
      readonly onOpenThread?: (id: string) => void;
    },
  ) => {
    const noop = () => {};
    const onOpenThread = options.onOpenThread ?? noop;
    act(() => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>, {
            value: {
              client: hostClient,
              now: () => new Date("2026-11-30T12:10:00.000Z"),
              desktop: false,
              build: null,
            },
            children: createElement(
              "div",
              null,
              createElement(ThreadSidebarHeader, {
                projects: options.projects,
                onNewThread: noop,
                onOpenThread,
              }),
              createElement(ThreadSidebarList, {
                cards: options.cards,
                activeThreadId: options.activeThreadId ?? null,
                providers: null,
                projects: options.projects,
                foldOpen: options.foldOpen ?? true,
                onFoldOpenChange: noop,
                snoozedOpen: false,
                onSnoozedOpenChange: noop,
                onOpenThread,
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
              }),
            ),
          }),
        ),
      );
    });
  };

  it("persists chosen project scope to localStorage, survives empty initial projects, restores after reload, and clears storage on reset", async () => {
    const projA = makeProject("proj-alpha", "Alpha Repo", "/Users/dev/alpha");
    const projB = makeProject("proj-beta", "Beta Repo", "/Users/dev/beta");
    const cardA: ThreadCard = { ...makeSidebarCard("t-alpha", "Alpha settled task"), projectId: projA.id };
    const cardB: ThreadCard = { ...makeSidebarCard("t-beta", "Beta settled task"), projectId: projB.id };
    const cards: Record<string, ThreadCard> = { [cardA.id]: cardA, [cardB.id]: cardB };

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const hostClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    renderSidebar(root, hostClient, { projects: [projA, projB], cards });
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).toContain("Beta settled task");

    // Pick Alpha Repo from the project scope menu -> persists to localStorage and filters out Beta.
    const filterBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project"]')!;
    await act(async () => {
      filterBtn.click();
      await new Promise((r) => setTimeout(r, 15));
    });
    const alphaOption = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].find((el) =>
      el.textContent?.includes("Alpha Repo"),
    );
    expect(alphaOption).toBeDefined();
    await act(async () => {
      alphaOption!.click();
      await new Promise((r) => setTimeout(r, 15));
    });

    const persistedRaw = window.localStorage.getItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY);
    expect(persistedRaw).not.toBeNull();
    const persistedKeys = JSON.parse(persistedRaw!) as string[];
    expect(persistedKeys.length).toBe(1);
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).not.toContain("Beta settled task");

    // Simulate reload: clear memory store (without clearing localStorage), rehydrate from storage,
    // mount first with projects=[] (must NOT wipe persisted scope), then supply projects.
    window.localStorage.setItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY, JSON.stringify(persistedKeys));
    act(() => {
      hydrateThreadSidebarScopeFromStorage();
    });
    renderSidebar(root, hostClient, { projects: [], cards });
    expect(window.localStorage.getItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY)).toBe(JSON.stringify(persistedKeys));

    // Once projects arrive, persisted scope immediately filters out Beta settled task.
    renderSidebar(root, hostClient, { projects: [projA, projB], cards });
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).not.toContain("Beta settled task");

    // Clearing scope removes the localStorage key and restores all projects.
    act(() => {
      clearThreadSidebarScope();
    });
    expect(window.localStorage.getItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY)).toBeNull();
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).toContain("Beta settled task");
  });

  it("handles corrupt or non-array localStorage scope payloads gracefully and deduplicates valid keys", () => {
    window.localStorage.setItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY, "{not valid json");
    expect(readPersistedSidebarScopeKeys()).toEqual([]);
    expect(hydrateThreadSidebarScopeFromStorage()).toEqual([]);

    window.localStorage.setItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY, JSON.stringify({ key: "bad-shape" }));
    expect(readPersistedSidebarScopeKeys()).toEqual([]);

    window.localStorage.setItem(
      SIDEBAR_PROJECT_SCOPE_STORAGE_KEY,
      JSON.stringify(["proj-1", "", "   ", 42, "proj-1", "proj-2"]),
    );
    expect(readPersistedSidebarScopeKeys()).toEqual(["proj-1", "proj-2"]);

    setThreadSidebarScopeKeys(["proj-a", "proj-a", ""]);
    expect(JSON.parse(window.localStorage.getItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY)!)).toEqual(["proj-a"]);
  });

  it("syncs persisted scope changes across windows via the window storage event", () => {
    const projA = makeProject("proj-alpha", "Alpha Repo", "/Users/dev/alpha");
    const projB = makeProject("proj-beta", "Beta Repo", "/Users/dev/beta");
    const cardA: ThreadCard = { ...makeSidebarCard("t-alpha", "Alpha settled task"), projectId: projA.id };
    const cardB: ThreadCard = { ...makeSidebarCard("t-beta", "Beta settled task"), projectId: projB.id };
    const cards: Record<string, ThreadCard> = { [cardA.id]: cardA, [cardB.id]: cardB };

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const hostClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    renderSidebar(root, hostClient, { projects: [projA, projB], cards });
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).toContain("Beta settled task");

    // Another window writes Alpha's scope key and fires a storage event.
    const alphaGroup = sidebarProjectGroupsOf(environmentProjectsOf([projA, projB])).find(
      (group) => group.displayName === "Alpha Repo",
    );
    expect(alphaGroup).toBeDefined();
    window.localStorage.setItem(
      SIDEBAR_PROJECT_SCOPE_STORAGE_KEY,
      JSON.stringify([alphaGroup!.projectKey]),
    );
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: SIDEBAR_PROJECT_SCOPE_STORAGE_KEY }));
    });
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).not.toContain("Beta settled task");

    // Another window clears storage (key: null) -> restores both projects.
    window.localStorage.removeItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: null }));
    });
    expect(container.textContent).toContain("Alpha settled task");
    expect(container.textContent).toContain("Beta settled task");
  });

  it("renders all 7 needs_you launched children immediately when expanded without capping at 5, while keeping +3 more for finished children", async () => {
    const parent: ThreadCard = makeSidebarCard("p-launch", "Coordinator");
    const launchedBy = {
      kind: "launch" as const,
      threadId: parent.id,
      environmentId: null,
      environmentLabel: null,
      threadTitle: parent.title,
      via: "thread_launch" as const,
    };
    const cards: Record<string, ThreadCard> = { [parent.id]: parent };
    for (let i = 1; i <= 7; i++) {
      cards[`w-need-${i}`] = {
        ...makeSidebarCard(`w-need-${i}`, `Approval worker ${i}`),
        kind: "user",
        parent: null,
        launchedBy,
        status: "needs_you",
        needsYou: { kind: "approval", summary: `Approve step ${i}` },
        updatedAt: `2026-11-30T12:0${i}:00.000Z`,
      };
    }
    for (let i = 1; i <= 3; i++) {
      cards[`w-done-${i}`] = {
        ...makeSidebarCard(`w-done-${i}`, `Finished worker ${i}`),
        kind: "user",
        parent: null,
        launchedBy,
        status: "idle",
        needsYou: null,
        updatedAt: `2026-11-30T11:0${i}:00.000Z`,
      };
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const hostClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    renderSidebar(root, hostClient, { projects: [], cards });
    const groupToggle = container.querySelector<HTMLButtonElement>('button[aria-label^="Launched threads:"]')!;
    expect(groupToggle).not.toBeNull();
    expect(groupToggle.getAttribute("aria-expanded")).toBe("false");
    expect(groupToggle.textContent).toContain("10 threads");
    expect(groupToggle.textContent).toContain("7 need you");
    // Collapsed: no child rows mounted.
    expect(container.textContent).not.toContain("Approval worker 1");

    // Expand group: all 7 needs_you children are visible immediately, and +3 more hides only the 3 finished workers.
    await act(async () => {
      groupToggle.click();
    });
    expect(groupToggle.getAttribute("aria-expanded")).toBe("true");
    for (let i = 1; i <= 7; i++) {
      expect(container.textContent).toContain(`Approval worker ${i}`);
    }
    expect(container.textContent).not.toContain("Finished worker 1");
    expect(container.textContent).toContain("+3 more");
  });
});
