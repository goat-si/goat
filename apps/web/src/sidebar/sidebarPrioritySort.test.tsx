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
import { makeCard as projectCard } from "./testing/projectViewFixtures.ts";
import { setSidebarRowLayout } from "./sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, title: string, overrides: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  const base = projectCard(id);
  return {
    ...base,
    title,
    botId: null,
    projectId: null,
    engine: { ...base.engine, cwd: "/Users/dev/goat2" },
    updatedAt: at("10:00"),
    ...overrides,
  };
}

const at = (time: string) => `2026-12-03T${time}:00.000Z`;
const prompt = (created: string, latest = created) => ({
  createdAt: at(created), latestUserMessageAt: at(latest),
});

function launchOf(parent: Goat2SidebarCard, environmentId: string | null = null) {
  return { kind: "launch", threadId: parent.id, environmentId, threadTitle: parent.title, via: "thread_launch" };
}

function localCards(...cards: Goat2SidebarCard[]): Record<string, Goat2SidebarCard> {
  return Object.fromEntries(cards.map((card) => [card.id, card]));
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
  let currentProps: ThreadSidebarListProps = {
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
    ...initialProps,
  };

  const draw = (props: ThreadSidebarListProps) => {
    const listEl = createElement(ThreadSidebarList, props);
    const wrapped = onProfile
      ? createElement(Profiler, { id: "sidebar", onRender: (id, phase, actual) => onProfile(id, phase, actual) }, listEl)
      : listEl;
    const provider = createElement(HostProvider, {
      value: { client: hostClient, now: () => new Date(), desktop: false, build: null },
      children: wrapped,
    });
    act(() => root.render(createElement(V1I18n, null, provider)));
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

  it("keeps Priority order stable on streaming updatedAt when createdAt/latestUserMessageAt are unchanged (GOAT 1 parity)", () => {
    const needsYou = makeCard("t-needs", "Needs approval", {
      status: "needs_you",
      needsYou: { kind: "approval", summary: "Run command" },
      ...prompt("09:00"),
      updatedAt: at("09:05"),
    });
    const runningNewerPrompt = makeCard("t-run-new", "Running newer prompt", {
      status: "running",
      ...prompt("10:00", "10:10"),
      updatedAt: at("10:11"),
    });
    const runningOlderPrompt = makeCard("t-run-old", "Running older prompt", {
      status: "running",
      ...prompt("08:00", "08:05"),
      // Streamed much later than runningNewerPrompt, but prompted earlier!
      updatedAt: at("11:59"),
    });
    const unreadDone = makeCard("t-unread", "Unread finished", {
      status: "idle",
      unread: true,
      latestAnswerExcerpt: "Done",
      ...prompt("11:00"),
      updatedAt: at("11:01"),
    });
    const pinnedCard = makeCard("t-pin", "Pinned idle", {
      status: "idle",
      pinnedAt: at("07:00"),
      pinOrderKey: "a",
      createdAt: at("07:00"),
      updatedAt: at("07:00"),
    });

    const { container } = mountSidebar({
      cards: localCards(runningOlderPrompt, unreadDone, pinnedCard, runningNewerPrompt, needsYou),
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
      ...prompt("09:00"),
    });

    const launchedBy = launchOf(parent);
    function child(id: string, title: string, time: string, updated: string, patch: Partial<Goat2SidebarCard>) {
      return makeCard(id, title, { launchedBy, ...prompt(time), updatedAt: at(updated), ...patch });
    }

    const { container } = mountSidebar({
      cards: localCards(
        parent,
        child("c-done", "Child done", "11:30", "11:35", { status: "idle", latestAnswerExcerpt: "Finished cleanly" }),
        // Only an unread failure gets the red dot (failed-marks.md).
        child("c-failed", "Child failed", "10:00", "10:05", { status: "failed", unread: true }),
        // Newer updatedAt must not jump ahead of a newer prompt.
        child("c-run-old", "Child running older prompt", "09:10", "11:59", { status: "running" }),
        child("c-run-new", "Child running newer prompt", "10:20", "10:21", { status: "running" }),
        child("c-needs", "Child needs you", "08:00", "08:01", {
          status: "needs_you", needsYou: { kind: "question", summary: "Pick one" },
        }),
      ),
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
    const worktree = (root: string, worktreePath: string, branch: string) => ({
      mode: "worktree", managed: true, root, worktreePath, branch, preparation: "ready",
    });
    const localTopWt = makeCard("t-local-top-wt", "Local top worktree", {
      status: "running",
      workspace: worktree("/Users/dev/goat2", "/Users/dev/.goat2/worktrees/goat2/local-top", "feat/local-top"),
    });
    const localUnmanagedOmittedMode = makeCard("t-local-unmanaged", "Local unmanaged worktree", {
      status: "running",
      workspace: {
        managed: false, root: "/Users/dev/goat2", worktreePath: "/Users/dev/wt-manual",
        branch: "feat/manual", preparation: "ready",
      },
    });
    const remoteTopWt = makeCard("t-remote-top-wt", "Remote top worktree", {
      status: "running",
      machine: { nodeId: "peer-cc-01", name: "cc-01" },
      workspace: worktree(
        "/home/ubuntu/Developer/goat2", "/home/ubuntu/.goat2/worktrees/goat2/remote-top", "feat/remote-top",
      ),
    });
    const remoteChildWt = makeCard("t-remote-child-wt", "Remote child worktree", {
      status: "running",
      machine: { nodeId: "peer-studio", name: "mac-studio" },
      workspace: worktree(
        "/Users/jun/Developer/goat2", "/Users/jun/.goat2/worktrees/goat2/remote-child", "feat/remote-child",
      ),
      launchedBy: launchOf(launcher, "origin-mac"),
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
      ...localCards(launcher, localTopWt, localUnmanagedOmittedMode),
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
      ...prompt("10:00"),
    });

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
        launchedBy: launchOf(cards[parentId]!),
      });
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
      });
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
