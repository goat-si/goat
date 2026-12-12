// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
import type { Project } from "@goat2/contracts-rs";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";

class StubTransport implements Transport {
  state: ConnectionState = "closed";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();
  private readonly projects: ReadonlyArray<Project>;

  constructor(projects: ReadonlyArray<Project>) {
    this.projects = projects;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_projects") {
      this.emit({ type: "projects", subId: frame.subId, projects: [...this.projects] });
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

  open(): void {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }

  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }

  close(): void {
    for (const cb of this.stateCbs) cb("closed");
  }
}

function makeProject(id: string, title: string, workspaceRoot: string): Project {
  return {
    id,
    title,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
    archivedAt: null,
    deletedAt: null,
  };
}

function makeCard(
  id: string,
  title: string,
  projectId: string,
  cwd: string,
  needsYou: ThreadCard["needsYou"] = null,
): ThreadCard {
  return {
    id,
    kind: "user",
    title,
    projectId,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd,
    },
    engineRef: null,
    status: needsYou ? "needs_you" : "idle",
    needsYou,
    ...(needsYou ? { openAsks: 1 } : {}),
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T01:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
  } as ThreadCard;
}

function seedCards(transport: StubTransport, cards: ReadonlyArray<ThreadCard>) {
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!cardsSub || cardsSub.type !== "subscribe_cards") {
    throw new Error("Expected subscribe_cards frame before seeding cards");
  }
  for (const card of cards) {
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
  }
  transport.emit({
    type: "cards_caught_up",
    subId: cardsSub.subId,
    cursor: { epoch: "e1", cardSeq: cards.length },
  });
}

let cleanup: (() => void) | null = null;

// The bots and threads screens are route chunks (app/workspaceRoutes.tsx); main.tsx loads them before the first render.
beforeAll(() => preloadWorkspaceRoutes());

beforeEach(() => {
  // jsdom has no FontFaceSet; v1's BranchToolbar (mounted by the lazy-loaded thread canvas)
  // listens for document.fonts "loadingdone".
  if (!("fonts" in document)) {
    Object.defineProperty(document, "fonts", {
      configurable: true,
      value: { addEventListener() {}, removeEventListener() {}, ready: Promise.resolve() },
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  window.localStorage.clear();
  if (typeof window.ResizeObserver === "undefined") {
    Object.defineProperty(window, "ResizeObserver", {
      configurable: true,
      value: class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    });
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: (query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("App shell parity: Rail Threads icon + Bell Activity/Projects toggle", () => {
  it("renders Mobile Threads icon on leftmost rail, switches cleanly to Threads, and toggles Activity <-> Projects on Bell without opening Inbox", async () => {
    const projects = [
      makeProject("proj-alpha", "Alpha Repo", "/Users/jun/Developer/alpha"),
      makeProject("proj-beta", "Beta Repo", "/Users/jun/Developer/beta"),
    ];
    const transport = new StubTransport(projects);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    seedCards(transport, [
      makeCard("t-alpha-1", "Alpha feature work", "proj-alpha", "/Users/jun/Developer/alpha", {
        id: "req-alpha",
        kind: "approval",
        summary: "Approve command",
      } as unknown as ThreadCard["needsYou"]),
      makeCard("t-beta-1", "Beta bug fix", "proj-beta", "/Users/jun/Developer/beta"),
    ]);

    const store = new UiStore({ mode: "bots", sidebarOpen: true }, null);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T02:00:00Z") },
          children: createElement(App, { ui: store, scene: null }),
        }),
      );
      await Promise.resolve();
    });

    // 1. In Bots mode, top-left Bell MUST NOT render (Bell is strictly Threads-only)
    expect(host.querySelector("[data-thread-sidebar-bell]")).toBeNull();

    // Leftmost rail "Threads" button is a semantic <button type="button"> with transparent inactive fill
    const threadsBtn = host.querySelector<HTMLButtonElement>("[data-rail-threads]");
    expect(threadsBtn).not.toBeNull();
    expect(threadsBtn?.tagName).toBe("BUTTON");
    expect(threadsBtn?.getAttribute("type")).toBe("button");
    expect(threadsBtn?.getAttribute("role")).toBeNull();
    expect(threadsBtn?.getAttribute("aria-label")).toBe("Threads");
    expect(threadsBtn?.getAttribute("aria-current")).toBeNull();
    expect(threadsBtn?.style.backgroundColor).toBe("");
    expect(threadsBtn?.querySelector("svg")?.getAttribute("data-icon")).toBe("threads-align-left");
    expect(threadsBtn?.innerHTML).not.toContain("M15 21v-8");

    // Opt+Cmd+U outside Threads mode must NOT flip Activity/Projects state
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "u", code: "KeyU", metaKey: true, altKey: true, bubbles: true }));
      await Promise.resolve();
    });

    // Switch to Threads mode via the rail Threads button
    await act(async () => {
      threadsBtn?.click();
      await Promise.resolve();
    });
    expect(store.get().mode).toBe("threads");
    const activeThreadsBtn = host.querySelector<HTMLButtonElement>("[data-rail-threads]");
    expect(activeThreadsBtn?.getAttribute("aria-current")).toBe("page");
    expect(activeThreadsBtn?.getAttribute("data-active")).toBe("true");
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();

    // 2. Topbar Bell is retired; the Organize trigger (MUX-2: in the Priority header, or the view's header row when the
    // view has none) opens the popover (starts in GOAT Activity view). It moves between those rows, so it is queried
    // again after a view change.
    expect(host.querySelector("[data-thread-sidebar-bell]")).toBeNull();
    const organizeTrigger = () => host.querySelector<HTMLButtonElement>("[data-sidebar-organize-trigger]");
    const organizeBtn = organizeTrigger();
    expect(organizeBtn).not.toBeNull();
    expect(organizeBtn?.getAttribute("aria-label")).toBe("Organize sidebar");
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();

    // Opening Organize popover and selecting Group By -> Project switches to Projects view without opening Inbox
    await act(async () => {
      organizeBtn?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="project"]')?.click();
      await Promise.resolve();
    });
    expect(store.get().mode).toBe("threads");
    expect(host.querySelector("[data-sidebar-organize-indicator]")).not.toBeNull();
    const projectsList = host.querySelector('[data-sidebar-view="projects"]');
    expect(projectsList).not.toBeNull();
    expect(projectsList?.textContent).toContain("Alpha Repo");
    expect(projectsList?.textContent).toContain("Beta Repo");
    expect(projectsList?.textContent).toContain("Alpha feature work");
    expect(projectsList?.textContent).toContain("Beta bug fix");

    // Collapsing Alpha Repo (needs_you thread) KEEPS active/waiting work surfaced
    const alphaToggle = [...(projectsList?.querySelectorAll<HTMLButtonElement>("[data-project-group-toggle]") ?? [])]
      .find((el) => el.textContent?.includes("Alpha Repo"));
    expect(alphaToggle).toBeDefined();
    expect(alphaToggle?.getAttribute("aria-expanded")).toBe("true");
    await act(async () => {
      alphaToggle?.click();
    });
    expect(alphaToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(projectsList?.textContent).toContain("Alpha feature work");

    // Collapsing Beta Repo (idle thread) hides its idle thread; expanding brings it back
    const betaToggle = [...(projectsList?.querySelectorAll<HTMLButtonElement>("[data-project-group-toggle]") ?? [])]
      .find((el) => el.textContent?.includes("Beta Repo"));
    expect(betaToggle).toBeDefined();
    expect(betaToggle?.getAttribute("aria-expanded")).toBe("true");
    await act(async () => {
      betaToggle?.click();
    });
    expect(betaToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(projectsList?.textContent).not.toContain("Beta bug fix");
    await act(async () => {
      betaToggle?.click();
    });
    expect(betaToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(projectsList?.textContent).toContain("Beta bug fix");

    // Re-open Organize popover and select GOAT to return to Activity view
    await act(async () => {
      organizeTrigger()?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="goat"]')?.click();
      await Promise.resolve();
    });
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();
    await act(async () => {
      organizeTrigger()?.click();
      await Promise.resolve();
    });

    // 3. Non-Threads modes (Inbox, Fleet, Settings) must NOT render the top-left Bell
    const railInboxBtn = host.querySelector<HTMLElement>('[data-rail-inbox] [role="button"]');
    expect(railInboxBtn).not.toBeNull();
    await act(async () => {
      railInboxBtn?.click();
      await Promise.resolve();
    });
    expect(store.get().mode).toBe("inbox");
    expect(host.querySelector("[data-thread-sidebar-bell]")).toBeNull();

    await act(async () => {
      store.set({ mode: "fleet" });
      await Promise.resolve();
    });
    expect(host.querySelector("[data-thread-sidebar-bell]")).toBeNull();

    await act(async () => {
      store.set({ mode: "settings", settingsPath: "/settings/general" });
      await Promise.resolve();
    });
    expect(host.querySelector("[data-thread-sidebar-bell]")).toBeNull();
  });
});
