// @vitest-environment jsdom
import { act, createElement, Fragment, useLayoutEffect, type ComponentProps, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: vi.fn(),
        scrollToIndex: vi.fn(),
        scrollToOffset: vi.fn(),
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return createElement(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        createElement(
          Fragment,
          { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) },
          props.renderItem({ item, index }) as ReactNode,
        ),
      ),
      typeof props.ListFooterComponent === "function"
        ? createElement(props.ListFooterComponent as React.ComponentType)
        : (props.ListFooterComponent as ReactNode) ?? null,
    );
  },
}));

import { V1I18n, V1ThreadComposerBannerStack, V1ThreadTimeline } from "../surfaces.ts";
import { V1SideChatSurface, ThreadSidebarList } from "../surfaces.threads.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, LogLine, ThreadCard, TurnItem } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { knowLocalNode } from "../test/localFleet.ts";
import { ThreadMode } from "./ThreadMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class TimelineTestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => this.frameCbs.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => this.stateCbs.delete(cb);
  }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
}

const makeProvider = (id: string, label: string, modelId: string, modelLabel: string) => ({
  instanceId: id,
  label,
  driver: id,
  kind: "builtin",
  enabled: true,
  models: [{ id: modelId, label: modelLabel, supportsReasoning: true, defaultReasoningEffort: "high" }],
  status: { instanceId: id, driver: id, label, state: "ready", auth: { status: "authenticated" }, quota: null, checkedAt: "2026-12-01T00:00:00Z", models: [] },
});

const PROVIDERS = [
  makeProvider("claudeAgent", "Claude Agent", "claude-opus-4-6", "Claude Opus 4.6"),
  makeProvider("codex", "Codex", "gpt-5", "GPT-5"),
] as unknown as ServerProviderEntry[];

const NOW_ISO = "2026-12-01T10:05:00.000Z";

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title: `Thread ${id}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    archivedAt: null,
    followUpMode: "steer",
    updatedAt: "2026-12-01T10:00:00.000Z",
    epoch: "e1",
    appliedSeq: 0,
    cardSeq: 1,
    ...patch,
  };
}

let mountedCleanups: Array<() => void> = [];
const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origRangeRect = Range.prototype.getBoundingClientRect;
const origDOMRect = globalThis.DOMRect;
const origGetAnimations = Element.prototype.getAnimations;
const origFonts = (document as unknown as { fonts?: unknown }).fonts;

beforeEach(() => {
  window.localStorage.clear();
  Element.prototype.getAnimations = () => [];
  Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener: vi.fn(), removeEventListener: vi.fn(), ready: Promise.resolve() } });
  globalThis.DOMRect ??= class {
    x: number; y: number; width: number; height: number;
    constructor(x = 0, y = 0, width = 0, height = 0) { this.x = x; this.y = y; this.width = width; this.height = height; }
    get top() { return this.y; }
    get left() { return this.x; }
    get right() { return this.x + this.width; }
    get bottom() { return this.y + this.height; }
    toJSON() { return {}; }
  } as unknown as typeof DOMRect;
  Range.prototype.getBoundingClientRect ??= (() => new DOMRect(0, 0, 0, 0)) as unknown as Range["getBoundingClientRect"];
  window.matchMedia = vi.fn((media: string) => ({
    matches: false,
    media,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  vi.useRealTimers();
  for (const fn of mountedCleanups.splice(0)) fn();
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  Range.prototype.getBoundingClientRect = origRangeRect;
  globalThis.DOMRect = origDOMRect;
  Element.prototype.getAnimations = origGetAnimations;
  Object.defineProperty(document, "fonts", { configurable: true, value: origFonts });
});

function createClient() {
  const transport = new TimelineTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  return { transport, client };
}

function mountWithHost(client: HostClient, node: ReactNode, nowIso = NOW_ISO) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  let root: Root | null = createRoot(host);
  const renderNode = (next: ReactNode) => {
    act(() => {
      root?.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(nowIso), desktop: false, build: null },
          children: createElement(ProvidersProvider, { port: hostProviderPort(client), children: next }),
        }),
      );
    });
  };
  renderNode(node);
  mountedCleanups.push(() => {
    act(() => { root?.unmount(); root = null; });
    host.remove();
  });
  return { host, rerender: renderNode };
}

function seedCards(transport: TimelineTestTransport, cards: ReadonlyArray<ThreadCard>) {
  const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
  if (!cardsSub) throw new Error("expected subscribe_cards frame");
  act(() => {
    transport.emit({ type: "cards_reset", subId: cardsSub.subId, reason: "epoch_changed", epoch: "e1" });
    for (const card of cards) transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: cards.length } });
  });
}

function seedThreadView(transport: TimelineTestTransport, threadId: string, lines: ReadonlyArray<LogLine>) {
  const sub = transport.sent
    .filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.threadId === threadId)
    .at(-1);
  if (!sub) return;
  act(() => {
    for (const l of lines) transport.emit({ type: "thread_event", subId: sub.subId, threadId, line: l });
    transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId, cursor: { epoch: "e1", seq: lines.at(-1)?.seq ?? 0 } });
  });
}

const makeUi = (threadId: string) =>
  ({
    ...DEFAULT_UI,
    mode: "threads" as const,
    threadId,
    nativeAgent: null,
    sidebarOpen: true,
    sidebarWidth: 280,
    threadsFoldOpen: false,
    snoozedShelfOpen: false,
    activityActive: false,
    readPositions: {},
    firstSeenAnswers: {},
    hostReadState: false,
  }) as unknown as Parameters<typeof ThreadMode>[0]["ui"];

const findBtn = (root: ParentNode | null, text: string) =>
  [...(root?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.includes(text));

describe("Fix 4: Unfinished todo_list scoping across settled turns", () => {
  it("renders settled unfinished todo_list on every provider until a newer session or a provider switch in V1ThreadComposerBannerStack", () => {
    const t = "2026-12-01T10:00:00Z";
    const unfinishedTodo: TurnItem = makeItem("t-todo", "r1", "todo-1", t, {
      type: "todo_list",
      planId: "p-1",
      steps: [
        { id: "1", text: "Step A", status: "completed" },
        { id: "2", text: "Step B", status: "running" },
      ],
    });
    const claudeCard = makeCard("t-claude", {
      engine: { providerInstanceId: "claudeAgent", modelSelection: { instanceId: "claudeAgent", model: "claude-opus-4-6" }, runtimeMode: "full-access", cwd: "/repo" },
      engineRef: { driver: "claudeAgent", id: "sess-1" },
    });
    const codexCard = makeCard("t-codex", {
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
      engineRef: { driver: "codex", id: "codex-1" },
    });
    const settledRun = (driver: "claudeAgent" | "codex", sessionId: string): LogLine[] => [
      makeLine(1, t, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: { driver, id: sessionId } }),
      makeLine(2, t, { type: "item.completed", runId: "r1", engineLocator: null, item: unfinishedTodo }),
      makeLine(3, t, { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];
    const followUpRun = (driver: "claudeAgent" | "codex", sessionId: string): LogLine[] => [
      makeLine(4, t, { type: "run.started", runId: "r2", inputIds: [], generation: 1, engineRef: { driver, id: sessionId } }),
      makeLine(5, t, { type: "run.finished", runId: "r2", outcome: "completed" }),
    ];
    const baseLines = settledRun("claudeAgent", "sess-1");
    const codexLines = settledRun("codex", "codex-1");

    const { client } = createClient();
    const noopAsync = async () => {};
    const bannerOf = (card: ThreadCard, lines: ReadonlyArray<LogLine>, isRunning: boolean, runningItems: Record<string, TurnItem>, driver: string) =>
      createElement(V1I18n, {
        children: createElement(V1ThreadComposerBannerStack, {
          threadId: card.id,
          card,
          cards: { [card.id]: card },
          lines,
          runningItems,
          agents: [],
          isRunning,
          fenced: false,
          parentAwaitingUser: false,
          hasBlockingTopDrawer: false,
          composerHasContent: false,
          providerDriver: driver,
          activeRunId: isRunning ? "r1" : null,
          providers: PROVIDERS,
          stoppingBackgroundWork: false,
          currentCheckoutBranch: null,
          restoringBranch: false,
          onOpenThread: vi.fn(),
          onStopBackgroundWork: noopAsync,
          onSendGoalCommand: noopAsync,
          onRestoreBranch: vi.fn(),
        }),
      });

    // 1. Settled claudeAgent, no newer run/switch -> shows Step B
    const { host, rerender } = mountWithHost(client, bannerOf(claudeCard, baseLines, false, {}, "claudeAgent"));
    expect(host.textContent).toContain("Step B");

    // 2. Settled codex -> also shows Step B
    rerender(bannerOf(codexCard, codexLines, false, {}, "codex"));
    expect(host.textContent).toContain("Step B");

    // 3. Active codex run -> shown
    rerender(bannerOf(codexCard, codexLines.slice(0, 2), true, { "todo-1": unfinishedTodo }, "codex"));
    expect(host.textContent).toContain("Step B");

    // 4. Provider switched after r1 -> hidden
    rerender(bannerOf(codexCard, [...baseLines, makeLine(4, t, { type: "thread.changed", modelSelection: { instanceId: "codex", model: "gpt-5" } })], false, {}, "codex"));
    expect(host.textContent ?? "").not.toContain("Step B");

    // 5. Newer Claude session r2 -> hidden
    rerender(bannerOf({ ...claudeCard, engineRef: { driver: "claudeAgent", id: "sess-2" } }, [...baseLines, ...followUpRun("claudeAgent", "sess-2")], false, {}, "claudeAgent"));
    expect(host.textContent ?? "").not.toContain("Step B");

    // 6. Newer codex session r2 -> hidden
    rerender(bannerOf(codexCard, codexLines, false, {}, "codex"));
    expect(host.textContent).toContain("Step B");
    rerender(bannerOf({ ...codexCard, engineRef: { driver: "codex", id: "codex-2" } }, [...codexLines, ...followUpRun("codex", "codex-2")], false, {}, "codex"));
    expect(host.textContent ?? "").not.toContain("Step B");
  });
});

describe("Fix 5: Sidebar Goal/Woke, SideChat Goal paused, Header launchedBy, Timeline compaction/runs/awaitingRequestId & ThreadStatusLine", () => {
  it("renders Sidebar Goal / Woke & SideChat Goal paused", () => {
    const activeGoalCard = Object.assign(makeCard("goal-active", { status: "running", activeRunId: "r-goal" }), { goal: { objective: "Keep shipping", status: "active" } }) as ThreadCard;
    const pausedGoalParent = Object.assign(makeCard("goal-paused-parent"), { goal: { objective: "Paused obj", status: "paused" } }) as ThreadCard;
    const wokeCard = makeCard("woke-1", { lastSnoozeWakeAt: "2026-12-01T10:02:00.000Z", updatedAt: "2026-12-01T10:02:00.000Z" });

    const { client } = createClient();
    const noop = () => {};
    const { host: sbHost } = mountWithHost(
      client,
      createElement(V1I18n, {
        children: createElement(ThreadSidebarList, {
          cards: { [activeGoalCard.id]: activeGoalCard, [wokeCard.id]: wokeCard },
          activeThreadId: null,
          providers: PROVIDERS,
          projects: [],
          sidebarView: "projects",
          foldOpen: false,
          onFoldOpenChange: noop,
          snoozedOpen: false,
          onSnoozedOpenChange: noop,
          onOpenThread: noop,
          onPin: noop,
          onUnpin: noop,
          onReorderPinned: () => Promise.resolve(true),
          onRename: noop,
          onSettle: noop,
          onUnsettle: noop,
          onSnooze: noop,
          onUnsnooze: noop,
          onSetAutoSettle: noop,
          onArchive: noop,
          onRegenerateTitle: noop,
          onDelete: noop,
          onAddProject: noop,
          onError: noop,
          onMarkThreadsRead: () => Promise.resolve(new Set<string>()),
        }),
      }),
    );
    expect(sbHost.textContent).toContain("Goal");
    expect(sbHost.textContent).toContain("Woke");

    const sideCard = makeCard("side-1", { sideChatOf: pausedGoalParent.id });
    const { host: sideHost } = mountWithHost(
      client,
      createElement(V1I18n, {
        children: createElement(V1SideChatSurface, {
          threadId: sideCard.id,
          parent: pausedGoalParent,
          cards: { [pausedGoalParent.id]: pausedGoalParent, [sideCard.id]: sideCard },
          renderThread: (_id, empty) => createElement("div", null, empty),
        }),
      }),
    );
    expect(sideHost.textContent).toContain("Goal paused");
  });

  it("renders ThreadHeaderBreadcrumb launchedBy fallback and Timeline ThreadStatusLine (snoozed, settled, woke)", async () => {
    const { transport, client } = createClient();
    const launcher = makeCard("launcher-parent", { title: "Coordinator Thread" });
    const snoozedChild = makeCard("t-snoozed", {
      title: "Snoozed Task",
      launchedBy: { kind: "launch", threadId: "launcher-parent", threadTitle: "Coordinator Thread", environmentId: null, environmentLabel: null },
      snoozedUntil: "2026-12-01T10:30:00.000Z",
      snoozedAt: "2026-12-01T10:00:00.000Z",
    });

    const { host: tmHost } = mountWithHost(
      client,
      createElement(ThreadMode, { ui: makeUi(snoozedChild.id), setUi: vi.fn(), rail: null, lights: null, stamp: null, toggleSidebar: vi.fn() }),
    );
    seedCards(transport, [launcher, snoozedChild]);
    seedThreadView(transport, snoozedChild.id, []);

    expect(tmHost.textContent).toContain("Coordinator Thread");
    const statusLine = tmHost.querySelector('[data-chat-thread-status-line="true"]');
    expect(statusLine?.textContent).toContain("Snoozed,");
    expect(statusLine?.textContent).toContain("left");
    const wakeBtn = findBtn(statusLine, "Wake now");
    expect(wakeBtn).toBeDefined();
    act(() => wakeBtn?.click());
    expect(transport.sent.some((f) => f.type === "unsnooze_thread" && f.threadId === "t-snoozed")).toBe(true);

    const settledCard = makeCard("t-settled", { settledOverride: "settled", settledAt: "2026-12-01T10:01:00.000Z", updatedAt: "2026-12-01T10:01:00.000Z" });
    const compactingCard = makeCard("t-compact", { status: "running", activeRunId: "r-compact", activeRunStartedAt: "2026-12-01T10:02:00.000Z", appliedSeq: 2, updatedAt: "2026-12-01T10:02:00.000Z" });
    seedCards(transport, [launcher, snoozedChild, settledCard, compactingCard]);

    const timelineNode = (props: Record<string, unknown> & { threadId: string }) =>
      createElement(V1I18n, {
        children: createElement(
          "div",
          { style: { display: "flex", height: "600px", width: "800px", flexDirection: "column" } },
          createElement(V1ThreadTimeline, {
            lines: [],
            streaming: {},
            streamKinds: {},
            running: {},
            onOpenThread: vi.fn(),
            pending: [],
            starting: false,
            ...props,
          } as unknown as ComponentProps<typeof V1ThreadTimeline>),
        ),
      });

    const { host: settledHost, rerender: rerenderTimeline } = mountWithHost(client, timelineNode({ threadId: settledCard.id }));
    const settledLine = settledHost.querySelector('[data-chat-thread-status-line="true"]');
    expect(settledLine?.textContent).toContain("Settled");
    const unsettleBtn = findBtn(settledLine, "Un-settle");
    expect(unsettleBtn).toBeDefined();
    act(() => unsettleBtn?.click());
    expect(transport.sent.some((f) => f.type === "unsettle_thread" && f.threadId === "t-settled")).toBe(true);

    const compactingLines: LogLine[] = [
      makeLine(1, "2026-12-01T10:01:59Z", { type: "input.accepted", inputId: "in-cmp", text: "Compact now", mode: "followup", from: { kind: "user" }, clientRequestId: "cr-cmp" }),
      makeLine(2, "2026-12-01T10:02:00Z", { type: "run.started", runId: "r-compact", inputIds: ["in-cmp"], generation: 1, engineRef: null }),
    ];
    const { host: compactHost, rerender: rerenderCompact } = mountWithHost(
      client,
      timelineNode({ threadId: compactingCard.id, lines: compactingLines, isCompacting: true, awaitingUser: null, awaitingRequestId: null }),
    );
    expect(compactHost.textContent).toMatch(/Compacting/i);

    const readPoliteLive = () =>
      [...compactHost.querySelectorAll('[aria-live="polite"]')].map((node) => node.textContent ?? "").join(" ").trim();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    for (const awaitingRequestId of ["req-1", "req-2"]) {
      rerenderCompact(
        timelineNode({ threadId: compactingCard.id, lines: compactingLines, isCompacting: false, awaitingUser: "approval", awaitingRequestId }),
      );
      await act(async () => { await vi.advanceTimersByTimeAsync(60); });
      expect(readPoliteLive().toLowerCase()).toContain("approval");
    }
    vi.useRealTimers();

    const wokeCard = makeCard("t-woke", { lastSnoozeWakeAt: "2026-12-01T10:02:00.000Z", updatedAt: "2026-12-01T10:02:00.000Z" });
    seedCards(transport, [snoozedChild, wokeCard]);
    rerenderTimeline(timelineNode({ threadId: wokeCard.id }));
    const wokeLine = settledHost.querySelector('[data-chat-thread-status-line="true"]');
    expect(wokeLine?.textContent).toContain("Woke from snooze");
    const dismissBtn = findBtn(wokeLine, "Dismiss");
    expect(dismissBtn).toBeDefined();
    act(() => dismissBtn?.click());
    expect(settledHost.querySelector('[data-chat-thread-status-line="true"]')).toBeNull();
  });
});

describe("ThreadMode opens a store key a surface already resolved as it is (P2 #4697 fix-forward)", () => {
  it("opens the local launcher from a remote thread this machine launched, never the remote same-id key", () => {
    const { transport, client } = createClient();
    knowLocalNode(client, "this-mac");
    const peer = { nodeId: "peer-studio", name: "Studio" };
    const launcher = makeCard("launcher-shared", { title: "Local Coordinator" });
    const remote = makeCard("t-remote-launched", {
      title: "Remote lane",
      machine: peer,
      launchedBy: { kind: "launch", threadId: "launcher-shared", threadTitle: "Local Coordinator", environmentId: "this-mac", environmentLabel: null },
    });
    const setUi = vi.fn();
    const { host } = mountWithHost(
      client,
      createElement(ThreadMode, { ui: makeUi(threadKey(remote.id, peer)), setUi, rail: null, lights: null, stamp: null, toggleSidebar: vi.fn() }),
    );
    seedCards(transport, [launcher, remote]);
    const crumb = [...host.querySelectorAll("button")].find((button) => button.textContent === "Local Coordinator");
    expect(crumb).toBeDefined();
    setUi.mockClear();
    act(() => crumb?.click());
    expect(setUi).toHaveBeenCalledWith({ threadId: "launcher-shared", nativeAgent: null });
  });
});
