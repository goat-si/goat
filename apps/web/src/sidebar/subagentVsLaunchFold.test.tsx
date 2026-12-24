// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { resolveThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { projectAgents } from "../agents/project.ts";
import { emptyState, type HostState } from "../host/store.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { buildSidebarSubagentIndex } from "../components/Sidebar.logic.ts";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { foldLaunchedThreadsByFamily } from "./launchFoldFamilies.ts";
import { setSidebarRowLayout } from "./sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(
  id: string,
  title: string,
  index: number,
  overrides: Partial<Goat2SidebarCard> = {},
): Goat2SidebarCard {
  const updatedAt = new Date(Date.UTC(2026, 11, 1, 12, 0, 0) - index * 1000).toISOString();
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

function installJsdomMocks() {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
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
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.getAnimations = () => [];
  Element.prototype.scrollIntoView = () => {};
}

function renderSidebar(props: Partial<ThreadSidebarListProps> & { readonly cards: Record<string, Goat2SidebarCard> }) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const noop = () => {};
  const hostClient = new HostClient(new OfflineTransport(), {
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
    onMarkThreadsRead: async () => new Set<string>(),
    providers: null,
    ...props,
  };
  act(() => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
          { value: { client: hostClient, now: () => new Date(), desktop: false, build: null } },
          createElement(ThreadSidebarList, mergedProps),
        ),
      ),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    hostClient.close();
    container.remove();
    cleanup = null;
  };
  return { container };
}

beforeEach(() => {
  localStorage.clear();
  setSidebarRowLayout("auto");
  installJsdomMocks();
  clearThreadSidebarSearch();
});

afterEach(() => {
  cleanup?.();
  clearThreadSidebarSearch();
  vi.restoreAllMocks();
});

describe("GOAT 1 1:1 subagent vs thread.launch sidebar folding", () => {
  it("limits visual indentation to four levels without dropping a deep active route", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    for (let i = 0; i <= 6; i++) {
      cards["deep-" + i] = makeCard("deep-" + i, "Nested " + i, i, {
        status: "running", organizedParentThreadId: i === 0 ? null : "deep-" + (i - 1),
      });
    }
    const { container } = renderSidebar({ cards, activeThreadId: "deep-6" });
    const groups = container.querySelectorAll("[data-launch-group] > ul");
    expect(groups).toHaveLength(6);
    expect([...groups].filter((group) => group.classList.contains("pl-3"))).toHaveLength(4);
    expect(container.querySelector('[data-sidebar-row="goat2-local:deep-6"]')).toBeTruthy();
  });

  it("folds twelve launched threads across machines, excludes six tasks, and switches layouts", () => {
    const owner = makeCard("bulk-owner", "Bulk owner", 0, { status: "running" });
    const cards: Record<string, Goat2SidebarCard> = { [owner.id]: owner };
    for (let i = 0; i < 12; i++) {
      const id = `launch-${i}`;
      cards[id] = makeCard(id, `Launch ${i}`, i + 1, {
        machine: i % 2 ? { nodeId: "peer-b", name: "Remote" } : undefined,
        status: i === 11 ? "needs_you" : i < 4 ? "running" : "idle",
        needsYou: i === 11 ? { kind: "approval", summary: "Approve" } : null,
        launchedBy: { kind: "launch", threadId: owner.id, environmentId: "goat2-local", via: "thread_launch" },
      });
    }
    for (let i = 0; i < 6; i++) {
      const id = `task-${i}`;
      cards[id] = makeCard(id, `Task ${i}`, i + 20, { parent: { threadId: owner.id }, status: "running" });
    }
    const { container } = renderSidebar({ cards, activeThreadId: owner.id });
    const summary = container.querySelector<HTMLButtonElement>('[data-launch-group] > button')!;
    expect(container.querySelectorAll('[data-launch-group]')).toHaveLength(1);
    expect(summary.textContent).toContain("12 threads");
    expect(summary.querySelectorAll('[aria-hidden] span').length).toBeGreaterThan(0);
    expect(container.querySelectorAll('[data-sidebar-row] [aria-label^="Expand children"]')).toHaveLength(0);
    act(() => summary.click());
    expect(container.querySelectorAll('[data-launch-group] [data-sidebar-row]').length).toBeGreaterThanOrEqual(5);
    expect(container.textContent).toContain("Launch 11");
    expect(container.textContent).not.toContain("Task 0");
    const more = [...container.querySelectorAll<HTMLButtonElement>('button')].find((button) => /\+\d+ more/.test(button.textContent ?? ""))!;
    expect(more).toBeDefined();
    act(() => more.click());
    expect(container.querySelectorAll('[data-launch-group] [data-sidebar-row]')).toHaveLength(12);
    for (const [layout, testId] of [["one-line", "sidebar-row-slim"], ["two-line", "sidebar-row-card"], ["auto", "sidebar-row-card"]] as const) {
      act(() => setSidebarRowLayout(layout));
      expect(container.querySelector('[data-sidebar-row$=":bulk-owner"]')?.getAttribute("data-testid")).toBe(testId);
      expect(container.querySelector('[data-sidebar-row$=":launch-0"]')?.getAttribute("data-testid")).toBe(testId);
    }
  });

  it("keeps 5 task.create subagents out of ThreadSidebarList rows and launch folds while preserving subagent attention and right-panel projectAgents", () => {
    const owner = makeCard("t-owner", "Assistant Identity", 0, {
      status: "idle",
      latestAnswerExcerpt: "Coordinating work.",
      children: { total: 5, running: 2 } as never,
    });
    const cards: Record<string, Goat2SidebarCard> = { [owner.id]: owner };
    for (let i = 1; i <= 5; i++) {
      const subId = `t-sub-${i}`;
      cards[subId] = makeCard(subId, `Worker subagent ${i}`, i, {
        kind: "worker",
        parent: { threadId: owner.id },
        status: i === 1 ? "needs_you" : i <= 2 ? "running" : "idle",
        needsYou: i === 1 ? { kind: "approval", summary: "Run cargo test?" } : null,
        latestAnswerExcerpt: i > 2 ? "Finished check." : "",
      });
    }

    // 1. Verify shell projection & buildSidebarSubagentIndex + foldLaunchedThreadsByFamily directly.
    const ownerShell = cardShell(owner, cards)!;
    const subagentShells = [1, 2, 3, 4, 5].map((i) => cardShell(cards[`t-sub-${i}`]!, cards)!);
    for (const shell of subagentShells) {
      expect(shell.lineage.parentThreadId).toBe(owner.id);
      expect(shell.lineage.relationshipToParent).toBe("subagent");
      expect(shell.source.launchedBy).toBeUndefined();
    }
    const allShells = [ownerShell, ...subagentShells];
    const { attentionByOwnerKey } = buildSidebarSubagentIndex(allShells);
    const ownerKey = `${ownerShell.environmentId}:${owner.id}`;
    expect(attentionByOwnerKey.get(ownerKey)).toBe("approval");

    const fold = foldLaunchedThreadsByFamily({
      visible: [ownerShell],
      all: allShells,
      now: "2026-12-01T12:05:00.000Z",
      delegatedAttentionByKey: attentionByOwnerKey,
      unseen: (t: EnvironmentThreadShell) => resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2,
    });
    expect(fold.roots.map((t) => t.id)).toEqual([owner.id]);
    expect(fold.folded).toHaveLength(0);
    expect(fold.childrenByParentKey.size).toBe(0);

    // 2. Verify ThreadSidebarList DOM: zero subagent rows, zero "5 threads" launch-group toggle.
    const { container } = renderSidebar({ cards, activeThreadId: owner.id });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-sidebar-row]:not([data-sidebar-row^="shelf:"])')];
    expect(rows.map((el) => el.getAttribute("data-sidebar-row"))).toEqual([ownerKey]);
    expect(container.textContent).toContain("Assistant Identity");
    expect(container.textContent).not.toContain("Worker subagent");
    expect(container.textContent).not.toContain("5 threads");

    // 3. Verify right-panel Agents projection still sees all 5 task.create subagents.
    const state: HostState = {
      ...emptyState(),
      cardsCaughtUp: true,
      cards: cards as unknown as Record<string, ThreadCard>,
      threads: {
        [owner.id]: {
          lines: [],
          streaming: {},
          streamKinds: {},
          running: {},
          caughtUp: true,
          hasOlder: false,
          cursor: { epoch: "e1", seq: 1 },
          replayRule: 0,
          checkpointFold: null,
          toolOutputs: {},
        } as never,
      },
    };
    const projection = projectAgents({
      state,
      parentThreadId: owner.id,
      recoveredNative: { epoch: "e1", entries: new Map(), complete: true, truncatedCount: 0 },
    });
    expect(projection.entries).toHaveLength(5);
    expect(projection.entries.map((e) => e.childThreadId).sort()).toEqual([
      "t-sub-1",
      "t-sub-2",
      "t-sub-3",
      "t-sub-4",
      "t-sub-5",
    ]);
  });

  it("folds 2 thread.launch child threads under their launcher in ThreadSidebarList without leaking loose top-level rows", () => {
    const launcher = makeCard("t-launcher", "Assistant Identity", 0, {
      status: "idle",
      latestAnswerExcerpt: "Launched two probes.",
    });
    const probeA = makeCard("t-probe-a", "Probe A: inherited launch check", 1, {
      kind: "user",
      parent: null,
      status: "idle",
      latestAnswerExcerpt: "Probe A passed.",
      launchedBy: {
        kind: "launch",
        threadId: launcher.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: launcher.title,
        via: "thread_launch",
      },
    });
    const probeB = makeCard("t-probe-b", "Probe B: follow-up launch check", 2, {
      kind: "user",
      parent: null,
      status: "running",
      latestAnswerExcerpt: "",
      launchedBy: {
        kind: "launch",
        threadId: launcher.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: launcher.title,
        via: "thread_launch",
      },
    });
    const cards: Record<string, Goat2SidebarCard> = {
      [launcher.id]: launcher,
      [probeA.id]: probeA,
      [probeB.id]: probeB,
    };

    // 1. Verify foldLaunchedThreadsByFamily folds both probes under launcher.
    const shells = [launcher, probeA, probeB].map((c) => cardShell(c, cards)!);
    const fold = foldLaunchedThreadsByFamily({
      visible: shells,
      all: shells,
      now: "2026-12-01T12:05:00.000Z",
      unseen: (t: EnvironmentThreadShell) => resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2,
    });
    const launcherKey = `${shells[0]!.environmentId}:${launcher.id}`;
    expect(fold.roots.map((t) => t.id)).toEqual([launcher.id]);
    expect(fold.folded.map((t) => t.id).sort()).toEqual([probeA.id, probeB.id]);
    expect(fold.childrenByParentKey.get(launcherKey)?.map((t) => t.id).sort()).toEqual([probeA.id, probeB.id]);

    // 2. Verify ThreadSidebarList renders only the launcher top-level row plus a collapsed "2 threads" launch fold.
    const { container } = renderSidebar({ cards, activeThreadId: launcher.id });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-sidebar-row]:not([data-sidebar-row^="shelf:"])')];
    expect(rows.map((el) => el.getAttribute("data-sidebar-row"))).toEqual([launcherKey]);
    expect(container.textContent).toContain("Assistant Identity");
    expect(container.textContent).toContain("2 threads");
    expect(container.textContent).not.toContain("Probe A: inherited launch check");
    expect(container.textContent).not.toContain("Probe B: follow-up launch check");

    // Expanding the launch group reveals both folded child threads.
    const toggle = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("2 threads"),
    );
    expect(toggle).toBeDefined();
    act(() => toggle!.click());
    expect(container.textContent).toContain("Probe A: inherited launch check");
    expect(container.textContent).toContain("Probe B: follow-up launch check");
  });

  it("folds a thread.launch child launched by a subagent under the subagent's owning top-level row", () => {
    const owner = makeCard("t-owner", "Top-level Coordinator", 0, {
      status: "idle",
      latestAnswerExcerpt: "Delegated to worker.",
    });
    const subagent = makeCard("t-sub", "Delegated Worker", 1, {
      kind: "worker",
      parent: { threadId: owner.id },
      status: "running",
    });
    const launchedBySub = makeCard("t-launched-by-sub", "Child launched by subagent", 2, {
      kind: "user",
      parent: null,
      status: "running",
      launchedBy: {
        kind: "launch",
        threadId: subagent.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: subagent.title,
        via: "thread_launch",
      },
    });
    const cards: Record<string, Goat2SidebarCard> = {
      [owner.id]: owner,
      [subagent.id]: subagent,
      [launchedBySub.id]: launchedBySub,
    };

    const ownerShell = cardShell(owner, cards)!;
    const subagentShell = cardShell(subagent, cards)!;
    const launchedShell = cardShell(launchedBySub, cards)!;
    const ownerKey = `${ownerShell.environmentId}:${owner.id}`;

    // Subagent is in `all` (subagentShells) but not `visible` (shells).
    const fold = foldLaunchedThreadsByFamily({
      visible: [ownerShell, launchedShell],
      all: [ownerShell, launchedShell, subagentShell],
      now: "2026-12-01T12:05:00.000Z",
      unseen: (t: EnvironmentThreadShell) => resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2,
    });
    expect(fold.roots.map((t) => t.id)).toEqual([owner.id]);
    expect(fold.folded.map((t) => t.id)).toEqual([launchedBySub.id]);
    expect(fold.childrenByParentKey.get(ownerKey)?.map((t) => t.id)).toEqual([launchedBySub.id]);

    // Verify rendered ThreadSidebarList folds it under Top-level Coordinator as "1 thread".
    const { container } = renderSidebar({ cards, activeThreadId: owner.id });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-sidebar-row]:not([data-sidebar-row^="shelf:"])')];
    expect(rows.map((el) => el.getAttribute("data-sidebar-row"))).toEqual([ownerKey]);
    expect(container.textContent).toContain("Top-level Coordinator");
    expect(container.textContent).toContain("1 thread");
    expect(container.textContent).not.toContain("Delegated Worker");
    expect(container.textContent).not.toContain("Child launched by subagent");
  });

  it("folds remote thread.launch child under its local launcher in SidebarLaunchGroup, shows remote machine label, and highlights when active", () => {
    const localLauncher = makeCard("t-local", "Local Coordinator", 0, {
      status: "idle",
      latestAnswerExcerpt: "Launched on Mac Studio.",
    });
    const remoteLaunched = makeCard("t-remote-probe", "Remote Studio Probe", 1, {
      kind: "user",
      parent: null,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      status: "running",
      latestAnswerExcerpt: "",
      launchedBy: {
        kind: "launch",
        threadId: localLauncher.id,
        environmentId: "node-a",
        environmentLabel: "Laptop",
        threadTitle: localLauncher.title,
        via: "thread_launch",
      },
    });
    const localSubagent = makeCard("t-local-sub", "Local Task Subagent", 2, {
      kind: "worker",
      parent: { threadId: localLauncher.id },
      status: "running",
      launchedBy: {
        kind: "launch",
        threadId: localLauncher.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: localLauncher.title,
        via: "delegate_task",
      },
    });
    const cards: Record<string, Goat2SidebarCard> = {
      [localLauncher.id]: localLauncher,
      [remoteLaunched.id]: remoteLaunched,
      [localSubagent.id]: localSubagent,
    };

    const localShell = cardShell(localLauncher, cards)!;
    const remoteShell = cardShell(remoteLaunched, cards)!;
    const subagentShell = cardShell(localSubagent, cards)!;
    expect(remoteShell.environmentId).toBe("peer-b");
    expect(subagentShell.lineage.relationshipToParent).toBe("subagent");
    expect(subagentShell.source.launchedBy).toBeUndefined();

    const localKey = `${localShell.environmentId}:${localLauncher.id}`;
    const remoteKey = `${remoteShell.environmentId}:${remoteLaunched.id}`;

    // Verify fold places ONLY remoteLaunched under localLauncher (never localSubagent).
    const fold = foldLaunchedThreadsByFamily({
      visible: [localShell, remoteShell],
      all: [localShell, remoteShell, subagentShell],
      now: "2026-12-01T12:05:00.000Z",
      unseen: (t: EnvironmentThreadShell) =>
        resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2,
    });
    expect(fold.roots.map((t) => t.id)).toEqual([localLauncher.id]);
    expect(fold.folded.map((t) => t.id)).toEqual([remoteLaunched.id]);
    expect(fold.childrenByParentKey.get(localKey)?.map((t) => t.id)).toEqual([remoteLaunched.id]);

    // Selecting the remote child auto-reveals its SidebarLaunchGroup and marks the remote row active.
    const { container } = renderSidebar({ cards, activeThreadId: remoteLaunched.id });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-sidebar-row]:not([data-sidebar-row^="shelf:"])')];
    expect(rows.map((el) => el.getAttribute("data-sidebar-row"))).toEqual([localKey, remoteKey]);
    expect(container.textContent).toContain("Local Coordinator");
    expect(container.textContent).toContain("Remote Studio Probe");
    expect(container.querySelector('[title="Mac Studio"]')).not.toBeNull();
    expect(container.textContent).not.toContain("Local Task Subagent");
    const activeRemoteRow = container.querySelector<HTMLElement>(`[data-sidebar-row="${remoteKey}"]`);
    expect(activeRemoteRow?.getAttribute("aria-current")).toBe("page");
    const localLauncherRow = container.querySelector<HTMLElement>(`[data-sidebar-row="${localKey}"]`);
    expect(localLauncherRow?.getAttribute("aria-current")).toBeNull();
  });

  it("folds remote peer-c thread.launch child under its remote peer-b launcher in ThreadSidebarList", () => {
    const remoteB = makeCard("t-peer-b", "Studio Orchestrator", 0, {
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      status: "idle",
      latestAnswerExcerpt: "Launched on Mini.",
    });
    const remoteC = makeCard("t-peer-c", "Mini Worker Thread", 1, {
      machine: { nodeId: "peer-c", name: "Mac Mini" },
      status: "running",
      launchedBy: {
        kind: "launch",
        threadId: remoteB.id,
        environmentId: "peer-b",
        environmentLabel: "Mac Studio",
        threadTitle: remoteB.title,
        via: "thread_launch",
      },
    });
    const cards: Record<string, Goat2SidebarCard> = {
      [remoteB.id]: remoteB,
      [remoteC.id]: remoteC,
    };

    const { container } = renderSidebar({ cards, activeThreadId: remoteB.id });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-sidebar-row]:not([data-sidebar-row^="shelf:"])')];
    expect(rows.map((el) => el.getAttribute("data-sidebar-row"))).toEqual([`peer-b:${remoteB.id}`]);
    expect(container.textContent).toContain("Studio Orchestrator");
    expect(container.querySelector('[title="Mac Studio"]')).not.toBeNull();
    expect(container.textContent).toContain("1 thread");
    expect(container.textContent).not.toContain("Mini Worker Thread");

    const toggle = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("1 thread"),
    );
    expect(toggle).toBeDefined();
    act(() => toggle!.click());
    expect(container.textContent).toContain("Mini Worker Thread");
    expect(container.querySelector('[title="Mac Mini"]')).not.toBeNull();
  });

  it("renders a worktree marker for a local managed worktree child and distinct globe hues for two remote children", () => {
    const launcher = makeCard("t-coord", "Coordinator", 0, { status: "running" });
    const localWorktreeChild = makeCard("t-local-wt", "Wave 0a local worktree", 1, {
      status: "running",
      workspace: {
        mode: "worktree",
        managed: true,
        root: "/Users/dev/goat2",
        worktreePath: "/Users/dev/.goat2/worktrees/goat2/goat2_hot_w0a-abc",
        branch: "goat2_hot_w0a",
        preparation: null,
      },
      launchedBy: {
        kind: "launch",
        threadId: launcher.id,
        environmentId: null,
        threadTitle: launcher.title,
        via: "thread_launch",
      },
    });
    const remoteChildA = makeCard("t-cc-01", "Lane on cc-01", 2, {
      machine: { nodeId: "peer-cc-01", name: "cc-01" },
      status: "running",
      workspace: {
        mode: "local",
        managed: false,
        root: "/home/ubuntu/Developer/goat2",
        worktreePath: null,
        branch: "goat2_hot_1a_skills",
        preparation: null,
      },
      launchedBy: {
        kind: "launch",
        threadId: launcher.id,
        environmentId: "origin-mac",
        threadTitle: launcher.title,
        via: "thread_launch",
      },
    });
    const remoteChildB = makeCard("t-cc-02", "Lane on cc-02", 3, {
      machine: { nodeId: "peer-cc-02", name: "cc-02" },
      status: "running",
      workspace: {
        mode: "local",
        managed: false,
        root: "/home/ubuntu/Developer/goat2",
        worktreePath: null,
        branch: "goat2_hot_1a_speech",
        preparation: null,
      },
      launchedBy: {
        kind: "launch",
        threadId: launcher.id,
        environmentId: "origin-mac",
        threadTitle: launcher.title,
        via: "thread_launch",
      },
    });
    const cards: Record<string, Goat2SidebarCard> = {
      [launcher.id]: launcher,
      [localWorktreeChild.id]: localWorktreeChild,
      [remoteChildA.id]: remoteChildA,
      [remoteChildB.id]: remoteChildB,
    };

    const { container } = renderSidebar({ cards, activeThreadId: launcher.id });
    const summary = container.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
    act(() => summary.click());

    // Exactly one worktree indicator: on the local managed worktree child, not on the main-checkout remote children.
    const worktreeIndicators = container.querySelectorAll('[data-testid^="thread-worktree-"]');
    expect(worktreeIndicators).toHaveLength(1);
    expect(container.querySelector('[data-testid="thread-worktree-t-local-wt"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-cc-01"]')).toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-cc-02"]')).toBeNull();

    // The two remote machine globes have non-empty, distinct hue classes (not grey).
    const hueOfRemoteRow = (rowSelector: string): string => {
      const row = container.querySelector<HTMLElement>(rowSelector)!;
      expect(row).not.toBeNull();
      const svgs = [...row.querySelectorAll("svg")];
      const globe = svgs.find((svg) => /\btext-(orange|emerald|violet|pink|amber|teal|lime|rose)-\d+\b/.test(svg.getAttribute("class") ?? ""));
      const match = globe?.getAttribute("class")?.match(/\btext-(orange|emerald|violet|pink|amber|teal|lime|rose)-\d+\b/);
      return match?.[0] ?? "";
    };
    const hueA = hueOfRemoteRow('[data-sidebar-row="peer-cc-01:t-cc-01"]');
    const hueB = hueOfRemoteRow('[data-sidebar-row="peer-cc-02:t-cc-02"]');
    expect(hueA).not.toBe("");
    expect(hueB).not.toBe("");
    expect(hueA).not.toBe(hueB);
  });
});

it("shows a persistence cue on the live thread row and distinguishes confirmed pauses", () => {
  const basic = makeCard("basic", "Basic", 0);
  const engine = { ...basic.engine, modelSelection: { ...basic.engine.modelSelection, options: [{ id: "persistenceMode", value: true }] } };
  const active = makeCard("active", "Active", 1, { engine, activeRunId: "a", status: "running" });
  const paused = makeCard("paused", "Paused", 2, { engine, persistencePausedRunId: "b" });
  const { container } = renderSidebar({ cards: { basic, active, paused } });
  for (const [id, state] of [["basic", null], ["active", "on"], ["paused", "paused"]] as const) {
    const row = container.querySelector(`[data-sidebar-row="goat2-local:${id}"]`);
    expect(row, id).not.toBeNull();
    expect(row?.querySelector("[data-persistence-indicator]")?.getAttribute("data-persistence-indicator") ?? null).toBe(state);
  }
});

it.each(["launcher", "child"])("hides only the assigned %s in Projects, keeping its launch relative reachable", async (member) => {
  const { DeferredTopSectionList } = await import("../orchestration/lazy.ts");
  await DeferredTopSectionList.preload();
  const launcher = makeCard("launcher", "Start review", 0);
  const child = makeCard("child", "Review code", 1, {
    launchedBy: { kind: "launch", threadId: launcher.id, environmentId: null, via: "thread_launch" },
  });
  localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({
    sections: [{ id: "one", title: "Review", collapsed: false, members: [member] }], hideInProjects: true,
  }));
  const { container } = renderSidebar({ cards: { launcher, child }, sidebarView: "projects" });
  expect(container.querySelector("[data-top-member]")?.getAttribute("data-top-member")).toBe(member);
  expect(container.querySelector("[data-launch-group]")).toBeNull();
  const other = member === "launcher" ? "child" : "launcher";
  expect(container.querySelector("[data-sidebar-row]")?.getAttribute("data-sidebar-row")).toBe("goat2-local:" + other);
});

it("keeps a snoozed child on the shelf when a hidden launcher releases it", async () => {
  const { DeferredTopSectionList } = await import("../orchestration/lazy.ts");
  await DeferredTopSectionList.preload();
  const launcher = makeCard("launcher", "Start review", 0);
  const child = makeCard("child", "Review code", 1, {
    launchedBy: { kind: "launch", threadId: launcher.id, environmentId: null, via: "thread_launch" },
    snoozedUntil: "2099-12-01T10:00:00Z",
  });
  const other = makeCard("other", "Later", 2, { snoozedUntil: "2099-12-01T11:00:00Z" });
  localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({
    sections: [{ id: "one", title: "Review", collapsed: false, members: ["launcher"] }], hideInProjects: true,
  }));
  const { container } = renderSidebar({ cards: { launcher, child, other }, sidebarView: "projects", snoozedOpen: true });
  const rows = container.querySelectorAll("[data-projects-snoozed] [data-sidebar-row]");
  expect([...rows].map(row => row.getAttribute("data-sidebar-row"))).toEqual(["goat2-local:child", "goat2-local:other"]);
});

it("counts only visible display children after a top section hides a sibling in Projects", async () => {
  const { DeferredTopSectionList } = await import("../orchestration/lazy.ts");
  await DeferredTopSectionList.preload();
  const owner = makeCard("owner", "Review", 0);
  const shown = makeCard("shown", "Review tests", 1, { organizedParentThreadId: owner.id });
  const hidden = makeCard("hidden", "Review docs", 2, { organizedParentThreadId: owner.id });
  localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({
    sections: [{ id: "one", title: "Docs", collapsed: false, members: ["hidden"] }], hideInProjects: true,
  }));
  const { container } = renderSidebar({ cards: { owner, shown, hidden }, sidebarView: "projects" });
  const summary = container.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
  expect(summary.textContent).toBe("1 thread");
  act(() => summary.click());
  expect(container.querySelectorAll("[data-launch-group] [data-sidebar-row]")).toHaveLength(1);
  expect(container.querySelector("[data-launch-more]")).toBeNull();
});
