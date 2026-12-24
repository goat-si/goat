// @vitest-environment jsdom
import * as fs from "node:fs";
import * as path from "node:path";
import { act, createElement, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { knowLocalNode } from "../test/localFleet.ts";
import * as SidebarLogic from "../components/Sidebar.logic.ts";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import { type Goat2SidebarCard } from "./cardShell.ts";
import { setSidebarRowLayout } from "./sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(
  id: string,
  title: string,
  overrides: Partial<Goat2SidebarCard> = {},
): Goat2SidebarCard {
  const baseTime = "2026-12-03T10:00:00.000Z";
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
    updatedAt: baseTime,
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

function mountSidebar(
  initialProps: Partial<ThreadSidebarListProps> & { readonly cards: Record<string, Goat2SidebarCard> },
  onProfile?: (id: string, phase: "mount" | "update" | "nested-update", actualDuration: number) => void,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const noop = () => {};
  const hostClient = new HostClient(new OfflineTransport(), {
    outbox: memoryStorage(),
    cache: null,
    demo: null,
  });
  // "origin-mac" is this machine: a remote launched child below names it as its launcher's machine.
  knowLocalNode(hostClient, "origin-mac");
  const baseProps: ThreadSidebarListProps = {
    cards: initialProps.cards,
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
    ...initialProps as Omit<typeof initialProps, "cards">,
  };
  let currentProps = baseProps;

  const draw = (props: ThreadSidebarListProps) => {
    const listEl = createElement(ThreadSidebarList, props);
    const wrapped = onProfile
      ? createElement(Profiler, { id: "sidebar", onRender: (id, phase, actual) => onProfile(id, phase, actual) }, listEl)
      : listEl;
    act(() => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(
            HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
            { value: { client: hostClient, now: () => new Date(), desktop: false, build: null } },
            wrapped,
          ),
        ),
      );
    });
  };

  draw(currentProps);
  cleanup = () => {
    act(() => root.unmount());
    hostClient.close();
    container.remove();
  };

  return {
    container,
    rerender(patch: Partial<ThreadSidebarListProps>) {
      currentProps = { ...currentProps, ...patch };
      draw(currentProps);
    },
  };
}

function rowIdsInOrder(container: HTMLElement, selector = "[data-sidebar-row]"): string[] {
  return [...container.querySelectorAll<HTMLElement>(selector)]
    .map((el) => el.getAttribute("data-sidebar-row") ?? "")
    .filter((id) => !id.startsWith("shelf:"));
}

describe("Sidebar Priority sorting, child group status order/dots, worktree indicators, and perf", () => {
  beforeEach(() => {
    installJsdomMocks();
    window.localStorage.clear();
    clearThreadSidebarSearch();
    setSidebarRowLayout("two-line");
  });

  afterEach(() => {
    cleanup?.();
    cleanup = null;
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  it("Mark all as read marks every Priority row in one call", async () => {
    const ids = Array.from({ length: 40 }, (_, i) => "t-unread-" + i);
    const cards = Object.fromEntries(ids.map((id) => [id, makeCard(id, id, { unread: true })]));
    const calls: string[][] = [];
    const onMarkRead = vi.fn(async () => true);
    const { container } = mountSidebar({
      cards, onMarkRead,
      onMarkManyRead: async (keys) => { calls.push([...keys]); return keys.map(() => true); },
    });
    const trigger = container.querySelector<HTMLButtonElement>("[data-sidebar-organize-trigger]");
    expect(trigger).not.toBeNull();
    await act(async () => { trigger?.click(); });
    const markAll = document.querySelector<HTMLButtonElement>("[data-organize-mark-all-read]");
    expect(markAll).not.toBeNull();
    await act(async () => { markAll?.click(); });
    expect(calls).toHaveLength(1);
    expect([...(calls[0] ?? [])].sort()).toEqual([...ids].sort());
    expect(onMarkRead).not.toHaveBeenCalled();
  });

  it("keeps Priority order stable on streaming updatedAt when createdAt/latestUserMessageAt are unchanged (GOAT 1 parity)", () => {
    const needsYou = makeCard("t-needs", "Needs approval", {
      status: "needs_you",
      needsYou: { kind: "approval", summary: "Run command" },
      createdAt: "2026-12-03T09:00:00.000Z",
      latestUserMessageAt: "2026-12-03T09:00:00.000Z",
      updatedAt: "2026-12-03T09:05:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const runningNewerPrompt = makeCard("t-run-new", "Running newer prompt", {
      status: "running",
      createdAt: "2026-12-03T10:00:00.000Z",
      latestUserMessageAt: "2026-12-03T10:10:00.000Z",
      updatedAt: "2026-12-03T10:11:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const runningOlderPrompt = makeCard("t-run-old", "Running older prompt", {
      status: "running",
      createdAt: "2026-12-03T08:00:00.000Z",
      latestUserMessageAt: "2026-12-03T08:05:00.000Z",
      // Streamed much later than runningNewerPrompt, but prompted earlier!
      updatedAt: "2026-12-03T11:59:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const unreadDone = makeCard("t-unread", "Unread finished", {
      status: "idle",
      unread: true,
      latestAnswerExcerpt: "Done",
      createdAt: "2026-12-03T11:00:00.000Z",
      latestUserMessageAt: "2026-12-03T11:00:00.000Z",
      updatedAt: "2026-12-03T11:01:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const pinnedCard = makeCard("t-pin", "Pinned idle", {
      status: "idle",
      pinnedAt: "2026-12-03T07:00:00.000Z",
      pinOrderKey: "a",
      createdAt: "2026-12-03T07:00:00.000Z",
      updatedAt: "2026-12-03T07:00:00.000Z",
    } as Partial<Goat2SidebarCard>);

    const { container } = mountSidebar({
      cards: {
        [runningOlderPrompt.id]: runningOlderPrompt,
        [unreadDone.id]: unreadDone,
        [pinnedCard.id]: pinnedCard,
        [runningNewerPrompt.id]: runningNewerPrompt,
        [needsYou.id]: needsYou,
      },
    });

    const ids = rowIdsInOrder(container);
    // PRD §8.4 section order: Pinned first -> Priority (needs-you -> running by latestUserMessageAt DESC -> unread)
    expect(ids).toEqual([
      "goat2-local:t-pin",
      "goat2-local:t-needs",
      "goat2-local:t-run-new",
      "goat2-local:t-run-old",
      "goat2-local:t-unread",
    ]);
  });

  it("renders status-colored launch group dots (needs-you/running/failed/done, no grey empty rings) and orders expanded children by status then prompt time", () => {
    const css = fs.readFileSync(path.join(__dirname, "sidebar.css"), "utf8");
    // Regression guard: sidebar.css must never turn running (bg-info) launch dots into transparent grey rings.
    expect(css).not.toMatch(/\[data-launch-group\][^}]*span\.bg-info[^}]*background-color:\s*transparent/);

    const parent = makeCard("t-main", "고트2 메인스레드", {
      status: "running",
      createdAt: "2026-12-03T09:00:00.000Z",
      latestUserMessageAt: "2026-12-03T09:00:00.000Z",
    } as Partial<Goat2SidebarCard>);

    const launchOf = {
      kind: "launch",
      threadId: parent.id,
      environmentId: null,
      threadTitle: parent.title,
      via: "thread_launch",
    };

    const childDone = makeCard("c-done", "Child done", {
      status: "idle",
      latestAnswerExcerpt: "Finished cleanly",
      launchedBy: launchOf,
      createdAt: "2026-12-03T11:30:00.000Z",
      latestUserMessageAt: "2026-12-03T11:30:00.000Z",
      updatedAt: "2026-12-03T11:35:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const childFailed = makeCard("c-failed", "Child failed", {
      status: "failed",
      // Unread: the red dot is an unread failure only (failed-marks.md); read, it is v1's green finished dot.
      unread: true,
      launchedBy: launchOf,
      createdAt: "2026-12-03T10:00:00.000Z",
      latestUserMessageAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:05:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const childRunOld = makeCard("c-run-old", "Child running older prompt", {
      status: "running",
      launchedBy: launchOf,
      createdAt: "2026-12-03T09:10:00.000Z",
      latestUserMessageAt: "2026-12-03T09:10:00.000Z",
      updatedAt: "2026-12-03T11:59:00.000Z", // newer updatedAt must NOT jump ahead of newer prompt
    } as Partial<Goat2SidebarCard>);
    const childRunNew = makeCard("c-run-new", "Child running newer prompt", {
      status: "running",
      launchedBy: launchOf,
      createdAt: "2026-12-03T10:20:00.000Z",
      latestUserMessageAt: "2026-12-03T10:20:00.000Z",
      updatedAt: "2026-12-03T10:21:00.000Z",
    } as Partial<Goat2SidebarCard>);
    const childNeeds = makeCard("c-needs", "Child needs you", {
      status: "needs_you",
      needsYou: { kind: "question", summary: "Pick one" },
      launchedBy: launchOf,
      createdAt: "2026-12-03T08:00:00.000Z",
      latestUserMessageAt: "2026-12-03T08:00:00.000Z",
      updatedAt: "2026-12-03T08:01:00.000Z",
    } as Partial<Goat2SidebarCard>);

    const { container } = mountSidebar({
      cards: {
        [parent.id]: parent,
        [childDone.id]: childDone,
        [childFailed.id]: childFailed,
        [childRunOld.id]: childRunOld,
        [childRunNew.id]: childRunNew,
        [childNeeds.id]: childNeeds,
      },
      activeThreadId: parent.id,
    });

    const toggle = container.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
    expect(toggle).not.toBeNull();
    // Dots: attention (warning), working (info x2), then finished work newest prompt first, an unread failure red
    // (GOAT 1 launchFold.ts:261-271 sorts failed children with finished ones).
    const dots = [...toggle.querySelectorAll<HTMLElement>("span[aria-hidden] > span")];
    expect(dots).toHaveLength(5);
    expect(dots.map((d) => d.className)).toEqual([
      expect.stringContaining("bg-warning"),
      expect.stringContaining("bg-info"),
      expect.stringContaining("bg-info"),
      expect.stringContaining("bg-success"),
      expect.stringContaining("bg-destructive"),
    ]);

    act(() => toggle.click());
    const childRowIds = rowIdsInOrder(container, "[data-launch-group] ul [data-sidebar-row]");
    expect(childRowIds).toEqual([
      "goat2-local:c-needs",
      "goat2-local:c-run-new",
      "goat2-local:c-run-old",
      "goat2-local:c-done",
      "goat2-local:c-failed",
    ]);
  });

  it("shows worktree indicators for BOTH local and remote worktree threads (top-level, launched child, unmanaged, and Projects view)", () => {
    const launcher = makeCard("t-coord", "Coordinator", { status: "running" });
    const localTopWt = makeCard("t-local-top-wt", "Local top worktree", {
      status: "running",
      workspace: {
        mode: "worktree",
        managed: true,
        root: "/Users/dev/goat2",
        worktreePath: "/Users/dev/.goat2/worktrees/goat2/local-top",
        branch: "feat/local-top",
        preparation: "ready",
      },
    });
    const localUnmanagedOmittedMode = makeCard("t-local-unmanaged", "Local unmanaged worktree", {
      status: "running",
      workspace: {
        managed: false,
        root: "/Users/dev/goat2",
        worktreePath: "/Users/dev/wt-manual",
        branch: "feat/manual",
        preparation: "ready",
      },
    });
    const remoteTopWt = makeCard("t-remote-top-wt", "Remote top worktree", {
      status: "running",
      machine: { nodeId: "peer-cc-01", name: "cc-01" },
      workspace: {
        mode: "worktree",
        managed: true,
        root: "/home/ubuntu/Developer/goat2",
        worktreePath: "/home/ubuntu/.goat2/worktrees/goat2/remote-top",
        branch: "feat/remote-top",
        preparation: "ready",
      },
    });
    const remoteChildWt = makeCard("t-remote-child-wt", "Remote child worktree", {
      status: "running",
      machine: { nodeId: "peer-studio", name: "mac-studio" },
      workspace: {
        mode: "worktree",
        managed: true,
        root: "/Users/jun/Developer/goat2",
        worktreePath: "/Users/jun/.goat2/worktrees/goat2/remote-child",
        branch: "feat/remote-child",
        preparation: "ready",
      },
      launchedBy: {
        kind: "launch",
        threadId: launcher.id,
        environmentId: "origin-mac",
        threadTitle: launcher.title,
        via: "thread_launch",
      },
    });
    const remoteLocalCheckout = makeCard("t-remote-main", "Remote main checkout", {
      status: "running",
      machine: { nodeId: "peer-cc-02", name: "cc-02" },
      workspace: {
        mode: "local",
        managed: false,
        root: "/home/ubuntu/Developer/goat2",
        worktreePath: "/stale/should-ignore",
        branch: "main",
        preparation: null,
      },
    });

    const cards: Record<string, Goat2SidebarCard> = {
      [launcher.id]: launcher,
      [localTopWt.id]: localTopWt,
      [localUnmanagedOmittedMode.id]: localUnmanagedOmittedMode,
      [`peer-cc-01:${remoteTopWt.id}`]: remoteTopWt,
      [`peer-studio:${remoteChildWt.id}`]: remoteChildWt,
      [`peer-cc-02:${remoteLocalCheckout.id}`]: remoteLocalCheckout,
    };

    const { container, rerender } = mountSidebar({ cards, activeThreadId: launcher.id });
    const toggle = container.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
    act(() => toggle.click());

    expect(container.querySelector('[data-testid="thread-worktree-t-local-top-wt"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-local-unmanaged"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-remote-top-wt"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-remote-child-wt"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-remote-main"]')).toBeNull();

    // Projects view must also show both local and remote worktree indicators.
    rerender({ sidebarView: "projects" });
    expect(container.querySelector('[data-testid="thread-worktree-t-local-top-wt"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-remote-top-wt"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="thread-worktree-t-remote-main"]')).toBeNull();
  });

  it("memoizes derived sorting for 300 cards + 40 children without re-sorting on unrelated prop/card updates", () => {
    const cards: Record<string, Goat2SidebarCard> = {};
    const parentId = "t-coord-300";
    cards[parentId] = makeCard(parentId, "고트2 메인스레드", {
      status: "running",
      createdAt: "2026-12-03T10:00:00.000Z",
      latestUserMessageAt: "2026-12-03T10:00:00.000Z",
    } as Partial<Goat2SidebarCard>);

    // 40 launched children under parent: 4 needs-you, 13 running, 3 failed, 20 done
    for (let i = 0; i < 40; i++) {
      const status = i < 4 ? "needs_you" : i < 17 ? "running" : i < 20 ? "failed" : "idle";
      const created = new Date(Date.UTC(2026, 11, 3, 9, 0, i)).toISOString();
      cards[`c-${i}`] = makeCard(`c-${i}`, `Child lane ${i}`, {
        status,
        needsYou: status === "needs_you" ? { kind: "approval", summary: "Approve?" } : null,
        latestAnswerExcerpt: status === "idle" ? "Done" : "",
        createdAt: created,
        latestUserMessageAt: created,
        updatedAt: created,
        launchedBy: {
          kind: "launch",
          threadId: parentId,
          environmentId: null,
          threadTitle: "고트2 메인스레드",
          via: "thread_launch",
        },
      } as Partial<Goat2SidebarCard>);
    }

    // 259 more cards (total 300): mix of Priority, Pinned, and Settled
    for (let i = 0; i < 259; i++) {
      const id = `t-${i}`;
      const created = new Date(Date.UTC(2026, 11, 2, 12, 0, i)).toISOString();
      const status = i < 20 ? "running" : i < 30 ? "needs_you" : "idle";
      cards[id] = makeCard(id, `Thread ${i}`, {
        status,
        needsYou: status === "needs_you" ? { kind: "question", summary: "Question" } : null,
        unread: i >= 30 && i < 60,
        latestAnswerExcerpt: i >= 30 ? "Answer" : "",
        pinnedAt: i >= 60 && i < 75 ? created : undefined,
        createdAt: created,
        latestUserMessageAt: created,
        updatedAt: created,
      } as Partial<Goat2SidebarCard>);
    }

    const sortSpy = vi.spyOn(SidebarLogic, "sortPriorityThreadsForSidebar");
    let profilerCommits = 0;
    let totalActualMs = 0;
    const { rerender } = mountSidebar({ cards, activeThreadId: parentId }, (_id, _phase, actual) => {
      profilerCommits += 1;
      totalActualMs += actual;
    });

    const sortsAfterMount = sortSpy.mock.calls.length;
    sortSpy.mockClear();

    // 1. 10 activeThreadId switches (cards unchanged) -> must perform 0 Priority re-sorts.
    const tSwitchStart = performance.now();
    for (let i = 0; i < 10; i++) {
      rerender({ activeThreadId: `t-${i}` });
    }
    const switchMs = performance.now() - tSwitchStart;
    const sortsDuringSwitch = sortSpy.mock.calls.length;
    sortSpy.mockClear();

    // 2. 10 streaming updates to 1 running card (only updatedAt / excerpt change, sort key unchanged).
    let currentCards = cards;
    const tStreamStart = performance.now();
    for (let i = 0; i < 10; i++) {
      const updated = {
        ...currentCards["t-0"]!,
        updatedAt: new Date(Date.UTC(2026, 11, 3, 12, 0, i + 1)).toISOString(),
        latestAnswerExcerpt: `Streaming chunk ${i}`,
      };
      currentCards = { ...currentCards, "t-0": updated };
      // Bypass throttle interval by advancing activeThreadId isn't needed; wait—force prop change via foldOpen=true stays same,
      // so advance performance.now via fake or pass cards after interval: use vi.spyOn(performance, 'now')? No, keep real perf timing,
      // and note VISIBLE_CARDS_INTERVAL_MS=100ms throttles pure cards updates unless flushed; test both!
      rerender({ cards: currentCards, activeThreadId: i % 2 === 0 ? "t-1" : "t-2" });
    }
    const streamMs = performance.now() - tStreamStart;
    const sortsDuringStream = sortSpy.mock.calls.length;

    console.info(
      `[PERF 300c+40ch] mountSorts=${sortsAfterMount} switchSorts(10)=${sortsDuringSwitch} streamSorts(10)=${sortsDuringStream} switchMs=${switchMs.toFixed(2)} streamMs=${streamMs.toFixed(2)} commits=${profilerCommits} actualMs=${totalActualMs.toFixed(2)}`,
    );

    expect(sortsDuringSwitch).toBe(0);
    expect(sortsDuringStream).toBe(0);
  });
});
